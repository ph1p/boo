//! Windows named pipes, with overlapped I/O throughout.
//!
//! Overlapped handles matter here: on a synchronous handle Windows
//! serialises every operation, so a thread blocked in `ReadFile` would block
//! the event thread's `WriteFile` on the same pipe. Each operation also
//! waits on the stream's shutdown event, which is how [`Stream::shutdown`]
//! wakes a blocked read and how timeouts are enforced.
//!
//! Security: the pipe's DACL grants access to this user's SID only, remote
//! clients are refused, and the first instance is created with
//! `FILE_FLAG_FIRST_PIPE_INSTANCE`, so binding fails rather than joining a
//! pipe someone else created under the same name. The listener always keeps
//! one idle instance, so the name never lapses while it serves.

use std::io;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, LocalFree, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcess, OpenProcessToken, SetEvent, WaitForMultipleObjects,
    WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

/// In and out buffer size of each pipe instance (a hint to the OS).
const BUFFER: u32 = 65536;
/// How long `connect` waits for a free instance while every one is busy.
const CONNECT_WAIT: Duration = Duration::from_secs(5);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn millis(timeout: Option<Duration>) -> u32 {
    match timeout {
        None => INFINITE,
        Some(timeout) => timeout.as_millis().min(u128::from(INFINITE - 1)) as u32,
    }
}

fn is_os_error(error: &io::Error, code: u32) -> bool {
    error.raw_os_error() == Some(code as i32)
}

/// An owned kernel handle, closed on drop.
struct Handle(HANDLE);

// SAFETY: kernel handles may be used and closed from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Handle {
    /// Takes ownership of `raw`; null and `INVALID_HANDLE_VALUE` mean the
    /// call that produced it failed.
    fn new(raw: HANDLE) -> io::Result<Handle> {
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(Handle(raw))
        }
    }

    /// A manual-reset event, initially unsignalled.
    fn event() -> io::Result<Handle> {
        // SAFETY: null attributes and name are allowed.
        Handle::new(unsafe { CreateEventW(null(), 1, 0, null()) })
    }

    fn is_signalled(&self) -> bool {
        // SAFETY: `self.0` is a live event handle.
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it once.
        unsafe { CloseHandle(self.0) };
    }
}

/// How one overlapped operation ended.
enum Outcome {
    Done(u32),
    TimedOut,
    Aborted,
}

/// Starts one overlapped operation on `handle` with `start`, then waits for
/// it, at most `timeout`, or until `abort` is signalled. A late operation
/// is cancelled and awaited, so the `OVERLAPPED` never outlives its use.
fn overlapped(
    handle: HANDLE,
    abort: HANDLE,
    timeout: Option<Duration>,
    start: impl FnOnce(*mut OVERLAPPED) -> i32,
) -> io::Result<Outcome> {
    let event = Handle::event()?;
    // SAFETY: all-zero is a valid OVERLAPPED.
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.hEvent = event.0;
    if start(&mut overlapped) == 0 {
        let error = io::Error::last_os_error();
        if !is_os_error(&error, ERROR_IO_PENDING) {
            return Err(error);
        }
    }
    let handles = [event.0, abort];
    // SAFETY: both handles are live events.
    let waited = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, millis(timeout)) };
    if waited != WAIT_OBJECT_0 {
        // SAFETY: `overlapped` is the pending operation's.
        unsafe { CancelIoEx(handle, &overlapped) };
    }
    let mut transferred = 0u32;
    // SAFETY: bWait = TRUE returns only once the operation is settled.
    if unsafe { GetOverlappedResult(handle, &overlapped, &mut transferred, 1) } != 0 {
        // Finished, possibly just before the cancel landed.
        return Ok(Outcome::Done(transferred));
    }
    let error = io::Error::last_os_error();
    match waited {
        WAIT_TIMEOUT => Ok(Outcome::TimedOut),
        w if w == WAIT_OBJECT_0 + 1 => Ok(Outcome::Aborted),
        _ => Err(error),
    }
}

struct Inner {
    pipe: Handle,
    /// Signalled by `shutdown`: every pending and later operation ends.
    shutdown: Handle,
    read_timeout: Mutex<Option<Duration>>,
    write_timeout: Mutex<Option<Duration>>,
}

/// One end of a pipe. Clones share the handle, the timeouts and the
/// shutdown state, as `dup`ed sockets do; the pipe closes with the last.
pub struct Stream(Arc<Inner>);

impl Stream {
    fn from_pipe(pipe: Handle) -> io::Result<Stream> {
        Ok(Stream(Arc::new(Inner {
            pipe,
            shutdown: Handle::event()?,
            read_timeout: Mutex::new(None),
            write_timeout: Mutex::new(None),
        })))
    }

    pub fn connect(path: &Path) -> io::Result<Stream> {
        let name = wide(&super::pipe_name(path));
        let deadline = Instant::now() + CONNECT_WAIT;
        loop {
            // SAFETY: `name` is NUL-terminated; the other pointers may be null.
            let raw = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                )
            };
            match Handle::new(raw) {
                Ok(pipe) => return Stream::from_pipe(pipe),
                Err(error) if is_os_error(&error, ERROR_PIPE_BUSY) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(error);
                    }
                    // SAFETY: `name` is NUL-terminated.
                    unsafe { WaitNamedPipeW(name.as_ptr(), millis(Some(left)).max(1)) };
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn check_timeout(timeout: Option<Duration>) -> io::Result<()> {
        if timeout == Some(Duration::ZERO) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "cannot set a 0 duration timeout"));
        }
        Ok(())
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        Self::check_timeout(timeout)?;
        *lock(&self.0.read_timeout) = timeout;
        Ok(())
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        Self::check_timeout(timeout)?;
        *lock(&self.0.write_timeout) = timeout;
        Ok(())
    }

    pub fn try_clone(&self) -> io::Result<Stream> {
        Ok(Stream(Arc::clone(&self.0)))
    }

    pub fn shutdown(&self) -> io::Result<()> {
        // SAFETY: `shutdown` is a live event handle.
        if unsafe { SetEvent(self.0.shutdown.0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// End of stream once the peer closed its end or this one shut down.
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.0.shutdown.is_signalled() {
            return Ok(0);
        }
        let pipe = self.0.pipe.0;
        let len = buf.len().min(u32::MAX as usize) as u32;
        let timeout = *lock(&self.0.read_timeout);
        // SAFETY: `buf` outlives the operation: `overlapped` waits for it.
        let outcome = overlapped(pipe, self.0.shutdown.0, timeout, |ov| unsafe {
            ReadFile(pipe, buf.as_mut_ptr(), len, null_mut(), ov)
        });
        match outcome {
            Ok(Outcome::Done(count)) => Ok(count as usize),
            Ok(Outcome::Aborted) => Ok(0),
            Ok(Outcome::TimedOut) => Err(io::Error::new(io::ErrorKind::TimedOut, "pipe read timed out")),
            Err(error)
                if is_os_error(&error, ERROR_BROKEN_PIPE)
                    || is_os_error(&error, ERROR_PIPE_NOT_CONNECTED)
                    || is_os_error(&error, ERROR_NO_DATA) =>
            {
                Ok(0)
            }
            Err(error) => Err(error),
        }
    }

    pub fn write(&self, buf: &[u8]) -> io::Result<usize> {
        let timeout = *lock(&self.0.write_timeout);
        self.write_within(buf, timeout)
    }

    fn write_within(&self, buf: &[u8], timeout: Option<Duration>) -> io::Result<usize> {
        if self.0.shutdown.is_signalled() {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe shut down"));
        }
        if buf.is_empty() {
            return Ok(0);
        }
        let pipe = self.0.pipe.0;
        let len = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: `buf` outlives the operation: `overlapped` waits for it.
        let outcome = overlapped(pipe, self.0.shutdown.0, timeout, |ov| unsafe {
            WriteFile(pipe, buf.as_ptr(), len, null_mut(), ov)
        });
        match outcome? {
            Outcome::Done(count) => Ok(count as usize),
            Outcome::Aborted => Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe shut down")),
            Outcome::TimedOut => Err(io::Error::new(io::ErrorKind::TimedOut, "pipe write timed out")),
        }
    }

    pub fn write_all_within(&self, data: &[u8], budget: Duration) -> bool {
        let deadline = Instant::now() + budget;
        let mut offset = 0;
        while offset < data.len() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            match self.write_within(&data[offset..], Some(remaining)) {
                Ok(0) => return false,
                Ok(count) => offset += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
        }
        true
    }

    /// The client process's token user equals ours. Server side only.
    pub fn peer_is_same_user(&self) -> bool {
        let mut pid = 0u32;
        // SAFETY: `pid` is valid for writes.
        if unsafe { GetNamedPipeClientProcessId(self.0.pipe.0, &mut pid) } == 0 {
            return false;
        }
        // SAFETY: plain query; a failure returns null.
        let Ok(process) = Handle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) }) else {
            return false;
        };
        // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing.
        let (Ok(theirs), Ok(ours)) = (UserToken::of(process.0), UserToken::of(unsafe { GetCurrentProcess() })) else {
            return false;
        };
        // SAFETY: both SIDs point into live TOKEN_USER buffers.
        unsafe { EqualSid(theirs.sid(), ours.sid()) != 0 }
    }
}

/// A process's `TOKEN_USER`, in a buffer aligned for it.
struct UserToken(Vec<u64>);

impl UserToken {
    fn of(process: HANDLE) -> io::Result<UserToken> {
        let mut raw: HANDLE = null_mut();
        // SAFETY: `raw` is valid for writes.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = Handle::new(raw)?;
        let mut needed = 0u32;
        // SAFETY: a null buffer of length 0 asks for the size.
        unsafe { GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut needed) };
        if needed == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
        // SAFETY: `buffer` holds `needed` bytes.
        if unsafe { GetTokenInformation(token.0, TokenUser, buffer.as_mut_ptr().cast(), needed, &mut needed) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(UserToken(buffer))
    }

    fn sid(&self) -> *mut std::ffi::c_void {
        // SAFETY: the buffer holds a TOKEN_USER written by GetTokenInformation.
        unsafe { (*(self.0.as_ptr() as *const TOKEN_USER)).User.Sid }
    }
}

/// A security descriptor from `ConvertStringSecurityDescriptorToSecurityDescriptorW`.
struct Descriptor(PSECURITY_DESCRIPTOR);

// SAFETY: read-only after creation; freed once on drop.
unsafe impl Send for Descriptor {}
unsafe impl Sync for Descriptor {}

impl Descriptor {
    /// Full access for this process's user, nobody else (`D:P(A;;GA;;;<sid>)`).
    fn current_user_only() -> io::Result<Descriptor> {
        // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing.
        let user = UserToken::of(unsafe { GetCurrentProcess() })?;
        let mut text: *mut u16 = null_mut();
        // SAFETY: `text` receives a LocalAlloc'd string, freed below.
        if unsafe { ConvertSidToStringSidW(user.sid(), &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `text` is NUL-terminated.
        let sid = unsafe {
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            sid
        };
        let sddl = wide(&format!("D:P(A;;GA;;;{sid})"));
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: `sddl` is NUL-terminated; `descriptor` receives a LocalAlloc'd block.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Descriptor(descriptor))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated with LocalAlloc by the conversion call.
        unsafe { LocalFree(self.0) };
    }
}

pub struct Listener {
    name: Vec<u16>,
    display: String,
    descriptor: Descriptor,
    /// The idle instance the next client connects to.
    pending: Mutex<Option<Handle>>,
    stop: Handle,
}

impl Listener {
    pub fn bind(path: &Path) -> io::Result<Listener> {
        let display = super::pipe_name(path);
        let mut listener = Listener {
            name: wide(&display),
            display,
            descriptor: Descriptor::current_user_only()?,
            pending: Mutex::new(None),
            stop: Handle::event()?,
        };
        let first = listener.instance(true).map_err(|error| {
            if is_os_error(&error, ERROR_ACCESS_DENIED) {
                io::Error::new(io::ErrorKind::AddrInUse, format!("{} is already served", listener.display))
            } else {
                error
            }
        })?;
        listener.pending = Mutex::new(Some(first));
        Ok(listener)
    }

    fn instance(&self, first: bool) -> io::Result<Handle> {
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor.0,
            bInheritHandle: 0,
        };
        let open = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        // SAFETY: `name` is NUL-terminated and `attributes` outlives the call.
        Handle::new(unsafe {
            CreateNamedPipeW(self.name.as_ptr(), open, mode, PIPE_UNLIMITED_INSTANCES, BUFFER, BUFFER, 0, &attributes)
        })
    }

    pub fn accept(&self) -> io::Result<Option<Stream>> {
        if self.stop.is_signalled() {
            return Ok(None);
        }
        let pipe = match lock(&self.pending).take() {
            Some(pipe) => pipe,
            None => self.instance(false)?,
        };
        // SAFETY: `pipe` is a live overlapped pipe instance.
        let outcome = overlapped(pipe.0, self.stop.0, None, |ov| unsafe { ConnectNamedPipe(pipe.0, ov) });
        let connected = match outcome {
            Ok(Outcome::Done(_)) => Ok(()),
            Err(error) if is_os_error(&error, ERROR_PIPE_CONNECTED) => Ok(()),
            Ok(Outcome::Aborted) | Ok(Outcome::TimedOut) => return Ok(None),
            // ERROR_NO_DATA: the client came and went before we saw it.
            Err(error) => Err(error),
        };
        {
            // Under the lock, so `stop` either sees this instance or we see stop.
            let mut pending = lock(&self.pending);
            if self.stop.is_signalled() {
                return Ok(None);
            }
            *pending = self.instance(false).ok();
        }
        connected?;
        Stream::from_pipe(pipe).map(Some)
    }

    pub fn stop(&self) {
        // SAFETY: `stop` is a live event handle.
        unsafe { SetEvent(self.stop.0) };
        lock(&self.pending).take();
    }

    pub fn remove_endpoint(&self) {}
}
