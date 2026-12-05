//! Unix domain sockets: `UnixStream` and `UnixListener`, plus the socket
//! file's lifecycle and the peer-UID check.

use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// sockaddr_un.sun_path is 104 bytes on macOS and 108 on Linux.
const MAX_PATH: usize = 104;

fn check_length(path: &Path) -> io::Result<()> {
    if path.as_os_str().len() >= MAX_PATH {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("socket path too long: {}", path.display())));
    }
    Ok(())
}

pub struct Stream(UnixStream);

impl From<UnixStream> for Stream {
    fn from(stream: UnixStream) -> Self {
        Stream(stream)
    }
}

impl Stream {
    pub fn connect(path: &Path) -> io::Result<Stream> {
        check_length(path)?;
        UnixStream::connect(path).map(Stream)
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_read_timeout(timeout)
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_write_timeout(timeout)
    }

    pub fn try_clone(&self) -> io::Result<Stream> {
        self.0.try_clone().map(Stream)
    }

    pub fn shutdown(&self) -> io::Result<()> {
        self.0.shutdown(std::net::Shutdown::Both)
    }

    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        (&self.0).read(buf)
    }

    pub fn write(&self, buf: &[u8]) -> io::Result<usize> {
        (&self.0).write(buf)
    }

    pub fn write_all_within(&self, data: &[u8], budget: Duration) -> bool {
        // Monotonic, and a total budget rather than per call: a peer that
        // reads a byte at a time must not hold the writer forever.
        let deadline = Instant::now() + budget;
        let fd = self.0.as_raw_fd();
        let mut offset = 0;
        while offset < data.len() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() || self.0.set_write_timeout(Some(remaining)).is_err() {
                return false;
            }
            let rest = &data[offset..];
            // SAFETY: `rest` is a live slice and `fd` stays open while `self` does.
            let written = unsafe { libc::send(fd, rest.as_ptr().cast(), rest.len(), SEND_FLAGS) };
            if written > 0 {
                offset += written as usize;
                continue;
            }
            if written == 0 {
                return false;
            }
            match io::Error::last_os_error().kind() {
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => continue,
                _ => return false,
            }
        }
        true
    }

    /// `UnixSocket.peerIsSameUser`.
    pub fn peer_is_same_user(&self) -> bool {
        // SAFETY: getuid has no preconditions.
        let me = unsafe { libc::getuid() };
        peer_uid(&self.0) == Some(me)
    }
}

/// Writing to a closed peer must return EPIPE, not raise SIGPIPE. Apple
/// platforms lack `MSG_NOSIGNAL` and get `SO_NOSIGPIPE` per socket instead.
#[cfg(not(target_vendor = "apple"))]
const SEND_FLAGS: libc::c_int = libc::MSG_NOSIGNAL;
#[cfg(target_vendor = "apple")]
const SEND_FLAGS: libc::c_int = 0;

pub struct Listener {
    listener: UnixListener,
    path: PathBuf,
    /// Inode of the socket file this listener bound; `remove_endpoint`
    /// leaves a file another server has since bound at the same path alone.
    inode: Mutex<Option<u64>>,
    stopped: AtomicBool,
    wake: UnixStream,
    wake_reader: UnixStream,
}

impl Listener {
    pub fn bind(path: &Path) -> io::Result<Listener> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        check_length(path)?;
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let inode = std::fs::metadata(path).ok().map(|m| m.ino());
        let (wake, wake_reader) = UnixStream::pair()?;
        Ok(Listener {
            listener,
            path: path.to_path_buf(),
            inode: Mutex::new(inode),
            stopped: AtomicBool::new(false),
            wake,
            wake_reader,
        })
    }

    pub fn accept(&self) -> io::Result<Option<Stream>> {
        loop {
            if self.stopped.load(Ordering::SeqCst) {
                return Ok(None);
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    // BSD accept inherits O_NONBLOCK from the listener; reads here block.
                    stream.set_nonblocking(false)?;
                    disable_sigpipe(&stream);
                    return Ok(Some(Stream(stream)));
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => self.wait()?,
                Err(e) => return Err(e),
            }
        }
    }

    /// Blocks until a client is pending or [`Listener::stop`] wakes us.
    fn wait(&self) -> io::Result<()> {
        let mut fds = [
            libc::pollfd { fd: self.listener.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: self.wake_reader.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: `fds` is a live array of two pollfd entries.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        Ok(())
    }

    pub fn stop(&self) {
        if !self.stopped.swap(true, Ordering::SeqCst) {
            let _ = (&self.wake).write_all(&[1]);
        }
    }

    pub fn remove_endpoint(&self) {
        use std::os::unix::fs::MetadataExt;

        let inode = self.inode.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
        if let Some(inode) = inode {
            if std::fs::symlink_metadata(&self.path).map(|m| m.ino()).ok() == Some(inode) {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn peer_uid(stream: &UnixStream) -> Option<libc::uid_t> {
    // SAFETY: zeroed ucred is valid; getsockopt writes at most `len` bytes.
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    (result == 0).then_some(cred.uid)
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn peer_uid(stream: &UnixStream) -> Option<libc::uid_t> {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: both out-pointers are valid for writes.
    let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    (result == 0).then_some(uid)
}

#[cfg(target_vendor = "apple")]
fn disable_sigpipe(stream: &UnixStream) {
    let one: libc::c_int = 1;
    // SAFETY: `one` outlives the call and its size is passed.
    unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_NOSIGPIPE,
            (&one as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
}

#[cfg(not(target_vendor = "apple"))]
fn disable_sigpipe(_stream: &UnixStream) {}
