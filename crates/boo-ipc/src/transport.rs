//! The byte stream under Boo's control socket, the same on every platform.
//!
//! - Unix: a Unix domain socket at the socket path (`~/.boo/boo.sock`).
//! - Windows: a named pipe, `\\.\pipe\boo-<stem>-<hash>`, derived from the
//!   socket path by [`pipe_name`], so the app, `boo` and `boo-mcp` meet at
//!   the same pipe for the same path (`BOO_SOCK` included).
//!
//! [`Listener`] is the server end: it hands out one [`Stream`] per client
//! until [`Listener::stop`]. [`connect`] is the client end. A [`Stream`] is
//! `Read + Write`, also through `&Stream`, so one thread can block in a read
//! while another writes; [`Stream::shutdown`] wakes a blocked read.

use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

#[cfg(unix)]
#[path = "transport/unix.rs"]
mod imp;
#[cfg(windows)]
#[path = "transport/windows.rs"]
mod imp;
#[cfg(not(any(unix, windows)))]
#[path = "transport/unsupported.rs"]
mod imp;

/// The named pipe that stands in for the socket at `path` on Windows.
///
/// A path that already names a pipe (`\\.\pipe\x` or `//./pipe/x`) is used
/// as is. Any other path maps to `\\.\pipe\boo-<stem>-<hash>`: `<stem>` is
/// the file name without extension, for readability, and `<hash>` is the
/// 64-bit FNV-1a of the path after normalizing what Windows treats as the
/// same path: `/` and `\` are equal, case is ignored, trailing separators
/// are dropped, and an MSYS path such as `/c/Users` is `c:\Users`.
/// Available on every platform so the mapping is testable anywhere.
pub fn pipe_name(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let slashed = raw.replace('/', "\\");
    if let Some(name) =
        slashed.get(9..).filter(|name| !name.is_empty() && slashed[..9].eq_ignore_ascii_case("\\\\.\\pipe\\"))
    {
        return format!("\\\\.\\pipe\\{name}");
    }
    let mut normalized = slashed.to_ascii_lowercase();
    while normalized.len() > 1 && normalized.ends_with('\\') {
        normalized.pop();
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'\\' && bytes[1].is_ascii_alphabetic() && bytes[2] == b'\\' {
        normalized = format!("{}:{}", bytes[1] as char, &normalized[2..]);
    }
    let hash = normalized
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3));
    // From the normalized text, not `Path::file_stem`: `\` must separate on
    // every host so the name is the same wherever it is computed.
    let file = normalized.rsplit('\\').next().unwrap_or_default();
    let file = match file.rfind('.') {
        Some(dot) if dot > 0 => &file[..dot],
        _ => file,
    };
    let stem: String =
        file.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).take(32).collect();
    let stem = if stem.is_empty() { "sock".to_string() } else { stem };
    format!("\\\\.\\pipe\\boo-{stem}-{hash:016x}")
}

/// Opens a connection to the server at `path` (on Windows: at
/// [`pipe_name`]`(path)`). Fails with `InvalidInput` for a path a Unix
/// socket cannot hold, and with the OS error when nothing listens.
pub fn connect(path: &Path) -> io::Result<Stream> {
    imp::Stream::connect(path).map(Stream)
}

/// One connection, client or server side.
pub struct Stream(imp::Stream);

impl Stream {
    /// Bounds each later read; `None` blocks without limit.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_read_timeout(timeout)
    }

    /// Bounds each later write; `None` blocks without limit.
    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_write_timeout(timeout)
    }

    /// A second handle to the same connection, e.g. for a reader thread.
    pub fn try_clone(&self) -> io::Result<Stream> {
        self.0.try_clone().map(Stream)
    }

    /// Ends the connection in both directions. A read blocked on another
    /// handle of this connection returns at once.
    pub fn shutdown(&self) -> io::Result<()> {
        self.0.shutdown()
    }

    /// Writes all of `data` within `budget` in total, never raising
    /// SIGPIPE. False when the peer is gone or too slow.
    pub(crate) fn write_all_within(&self, data: &[u8], budget: Duration) -> bool {
        self.0.write_all_within(data, budget)
    }

    /// Whether the peer process runs as this process's user.
    pub(crate) fn peer_is_same_user(&self) -> bool {
        self.0.peer_is_same_user()
    }
}

#[cfg(unix)]
impl From<std::os::unix::net::UnixStream> for Stream {
    fn from(stream: std::os::unix::net::UnixStream) -> Self {
        Stream(imp::Stream::from(stream))
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Read for &Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Write for &Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The server end: accepts clients until stopped. `Sync`, so one thread
/// can block in [`Listener::accept`] while another calls [`Listener::stop`].
pub struct Listener(imp::Listener);

impl Listener {
    /// Starts listening at `path`.
    ///
    /// Unix: replaces whatever file is at `path` (a stale socket) and makes
    /// the socket mode 0600. Windows: creates the pipe with a DACL for this
    /// user only and refuses remote clients; fails with `AddrInUse` while
    /// another process serves the same pipe (pipes cannot be taken over).
    pub fn bind(path: &Path) -> io::Result<Listener> {
        imp::Listener::bind(path).map(Listener)
    }

    /// Blocks until a client connects; `None` once [`Listener::stop`] ran.
    /// The stream blocks on reads and writes until given timeouts.
    pub fn accept(&self) -> io::Result<Option<Stream>> {
        Ok(self.0.accept()?.map(Stream))
    }

    /// Wakes a blocked [`Listener::accept`] and makes later ones return
    /// `None`. Idempotent.
    pub fn stop(&self) {
        self.0.stop()
    }

    /// Unix: removes the socket file while it is still the one this
    /// listener bound. Windows: nothing; the pipe goes with its handles.
    pub fn remove_endpoint(&self) {
        self.0.remove_endpoint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::path::PathBuf;
    use std::sync::Arc;

    #[test]
    fn pipe_name_is_stable_and_normalized() {
        let name = pipe_name(Path::new("C:\\Users\\Me\\.boo\\boo.sock"));
        assert!(name.starts_with("\\\\.\\pipe\\boo-boo-"), "{name}");
        assert_eq!(name.len(), "\\\\.\\pipe\\boo-boo-".len() + 16);
        for same in ["c:/users/me/.boo/boo.sock", "C:\\USERS\\ME\\.boo\\boo.sock\\", "/c/Users/Me/.boo/boo.sock"] {
            assert_eq!(pipe_name(Path::new(same)), name, "{same}");
        }
        assert_ne!(pipe_name(Path::new("C:\\Users\\Me\\.boo\\boo-dev.sock")), name);
        assert!(pipe_name(Path::new("C:\\Users\\Me\\.boo\\boo-dev.sock")).starts_with("\\\\.\\pipe\\boo-boo-dev-"));
        assert_ne!(pipe_name(Path::new("C:\\Users\\Other\\.boo\\boo.sock")), name);
    }

    #[test]
    fn pipe_name_keeps_explicit_pipes() {
        assert_eq!(pipe_name(Path::new("\\\\.\\pipe\\my-boo")), "\\\\.\\pipe\\my-boo");
        assert_eq!(pipe_name(Path::new("//./pipe/my-boo")), "\\\\.\\pipe\\my-boo");
        assert_eq!(pipe_name(Path::new("\\\\.\\PIPE\\x")), "\\\\.\\pipe\\x");
    }

    fn endpoint(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("boo-tr-{tag}-{}.sock", std::process::id()))
    }

    /// Echoes each line, upper-cased, on its own thread per client.
    fn echo_server(listener: Arc<Listener>) -> std::thread::JoinHandle<usize> {
        std::thread::spawn(move || {
            let mut served = 0;
            let mut threads = Vec::new();
            while let Ok(Some(stream)) = listener.accept() {
                served += 1;
                threads.push(std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 0 {
                        (&stream).write_all(line.to_uppercase().as_bytes()).unwrap();
                        line.clear();
                    }
                }));
            }
            for thread in threads {
                let _ = thread.join();
            }
            served
        })
    }

    #[test]
    fn concurrent_clients_round_trip_and_stop_ends_accept() {
        let path = endpoint("echo");
        let listener = Arc::new(Listener::bind(&path).unwrap());
        let server = echo_server(Arc::clone(&listener));
        let clients: Vec<_> = (0..4)
            .map(|n| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let stream = connect(&path).unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    for round in 0..3 {
                        (&stream).write_all(format!("c{n} r{round}\n").as_bytes()).unwrap();
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        assert_eq!(line, format!("C{n} R{round}\n"));
                    }
                })
            })
            .collect();
        for client in clients {
            client.join().unwrap();
        }
        listener.stop();
        assert_eq!(server.join().unwrap(), 4);
        listener.remove_endpoint();
        assert!(connect(&path).is_err());
    }

    #[test]
    fn shutdown_wakes_a_blocked_read_and_the_peer_sees_eof() {
        let path = endpoint("shut");
        let listener = Arc::new(Listener::bind(&path).unwrap());
        let accepting = Arc::clone(&listener);
        let accepted = std::thread::spawn(move || accepting.accept().unwrap().unwrap());
        let client = connect(&path).unwrap();
        let server_side = accepted.join().unwrap();

        let reader = server_side.try_clone().unwrap();
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut byte = [0u8; 1];
            let _ = done.send((&reader).read(&mut byte).unwrap_or(0));
        });
        std::thread::sleep(Duration::from_millis(50));
        server_side.shutdown().unwrap();
        assert_eq!(finished.recv_timeout(Duration::from_secs(2)).expect("read returns"), 0);
        drop(server_side);

        // macOS refuses SO_RCVTIMEO on a socket whose peer is gone (EINVAL).
        let _ = client.set_read_timeout(Some(Duration::from_secs(2)));
        let mut byte = [0u8; 1];
        assert!(matches!((&client).read(&mut byte), Ok(0) | Err(_)));
        listener.stop();
        listener.remove_endpoint();
    }

    #[test]
    fn read_timeout_reports_timed_out_or_would_block() {
        let path = endpoint("timeout");
        let listener = Arc::new(Listener::bind(&path).unwrap());
        let accepting = Arc::clone(&listener);
        let accepted = std::thread::spawn(move || accepting.accept().unwrap().unwrap());
        let client = connect(&path).unwrap();
        let _server_side = accepted.join().unwrap();
        client.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let mut byte = [0u8; 1];
        let error = (&client).read(&mut byte).unwrap_err();
        assert!(matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock), "{error}");
        listener.stop();
        listener.remove_endpoint();
    }

    #[test]
    fn connecting_to_nothing_fails() {
        assert!(connect(&endpoint("nothing")).is_err());
    }
}
