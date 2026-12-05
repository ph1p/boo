//! Client side of Boo's control socket (`~/.boo/boo.sock`; a named pipe
//! derived from that path on Windows, see [`transport`]).
//!
//! The protocol is one JSON object per line: the client writes a request
//! terminated by `\n`, Boo answers with one JSON object terminated by `\n`.
//! Every reply carries `"ok": true|false`; a refusal names its reason in
//! `"error"`.

pub mod command;
pub mod server;
pub mod transport;

pub use command::{Command, DecodeError};

use serde_json::{Map, Value};
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

/// A JSON object: the shape of every request and reply.
pub type Message = Map<String, Value>;

/// A request that failed: Boo refused it, or it never got an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure(pub String);

impl Failure {
    pub fn new(message: impl Into<String>) -> Self {
        Failure(message.into())
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Failure {}

/// `$BOO_SOCK` when set and not empty, else `~/.boo/boo.sock` (home is
/// `$HOME`, or `%USERPROFILE%` on Windows).
pub fn socket_path_from_env(env: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    if let Some(path) = env("BOO_SOCK").filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    let home = env("HOME").filter(|h| !h.is_empty()).or_else(|| env("USERPROFILE")).unwrap_or_default();
    PathBuf::from(home).join(".boo").join("boo.sock")
}

/// Builds a [`Message`] from `key => value` pairs.
#[macro_export]
macro_rules! msg {
    ($($key:expr => $value:expr),* $(,)?) => {{
        #[allow(unused_mut)]
        let mut map = $crate::Message::new();
        $( map.insert(($key).to_string(), ::serde_json::json!($value)); )*
        map
    }};
}

/// The agents a task or helper can start, in Boo's picker order: the names
/// the socket, `boo run --agent` and inbox rows use.
pub const AGENT_KINDS: &[&str] = &["claude", "codex", "opencode", "copilot", "pi", "hermes"];

/// Lets a cancelled request abort its socket read: [`Cancel::cancel`] shuts
/// the connection down, so the blocked read returns at once.
#[derive(Default)]
pub struct Cancel {
    state: std::sync::Mutex<CancelState>,
}

#[derive(Default)]
struct CancelState {
    cancelled: bool,
    stream: Option<transport::Stream>,
}

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.lock().cancelled
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CancelState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Binds the open socket. False when the request was already cancelled.
    pub fn attach(&self, stream: &transport::Stream) -> bool {
        let mut state = self.lock();
        if state.cancelled {
            return false;
        }
        state.stream = stream.try_clone().ok();
        true
    }

    /// Called before the socket is closed.
    pub fn detach(&self) {
        self.lock().stream = None;
    }

    pub fn cancel(&self) {
        let mut state = self.lock();
        state.cancelled = true;
        if let Some(stream) = &state.stream {
            let _ = stream.shutdown();
        }
    }
}

/// Sends one request over the socket at `path` and returns Boo's reply.
/// `timeout` bounds each read and write. On Windows `path` names the pipe
/// [`transport::pipe_name`] derives from it.
pub fn request(message: &Message, path: &std::path::Path, timeout: Duration) -> Result<Message, Failure> {
    request_cancellable(message, path, timeout, None)
}

/// [`request`] that `cancel` can abort while it waits for the reply.
pub fn request_cancellable(
    message: &Message,
    path: &std::path::Path,
    timeout: Duration,
    cancel: Option<&Cancel>,
) -> Result<Message, Failure> {
    use std::io::{ErrorKind, Read, Write};

    let mut stream = transport::connect(path).map_err(|e| match e.kind() {
        // A path the platform cannot address (too long for sun_path).
        ErrorKind::InvalidInput => Failure(e.to_string()),
        _ => Failure(format!("Boo is not running (no socket at {}).", path.display())),
    })?;
    if let Some(cancel) = cancel {
        if !cancel.attach(&stream) {
            return Err(Failure::new("cancelled"));
        }
    }
    // Detached before the stream closes, so a late cancel never shuts down
    // a reused descriptor.
    struct Detach<'a>(Option<&'a Cancel>);
    impl Drop for Detach<'_> {
        fn drop(&mut self) {
            if let Some(cancel) = self.0 {
                cancel.detach();
            }
        }
    }
    let _detach = Detach(cancel);
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let mut payload = serde_json::to_vec(message).map_err(|e| Failure(e.to_string()))?;
    payload.push(b'\n');
    stream.write_all(&payload).map_err(|_| Failure::new("could not write to Boo"))?;

    let mut response = Vec::new();
    let mut chunk = vec![0u8; 65536];
    while response.last() != Some(&b'\n') {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => response.extend_from_slice(&chunk[..count]),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Err(Failure(format!("Boo did not answer within {}s", timeout.as_secs())));
            }
            Err(_) => break,
        }
    }
    match serde_json::from_slice::<Value>(&response) {
        Ok(Value::Object(reply)) => Ok(reply),
        _ => Err(Failure::new("no reply from Boo")),
    }
}

/// Typed reads of loosely shaped replies, mirroring Swift's `as? T`.
pub trait MessageExt {
    fn str(&self, key: &str) -> Option<&str>;
    fn int(&self, key: &str) -> Option<i64>;
    fn float(&self, key: &str) -> Option<f64>;
    fn bool(&self, key: &str) -> Option<bool>;
    fn object(&self, key: &str) -> Option<&Message>;
    fn objects(&self, key: &str) -> Option<Vec<&Message>>;
}

impl MessageExt for Message {
    fn str(&self, key: &str) -> Option<&str> {
        self.get(key)?.as_str()
    }

    fn int(&self, key: &str) -> Option<i64> {
        let value = self.get(key)?;
        value.as_i64().or_else(|| value.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
    }

    fn float(&self, key: &str) -> Option<f64> {
        self.get(key)?.as_f64()
    }

    fn bool(&self, key: &str) -> Option<bool> {
        self.get(key)?.as_bool()
    }

    fn object(&self, key: &str) -> Option<&Message> {
        self.get(key)?.as_object()
    }

    /// An array of objects; `None` when the value is not an array or holds
    /// anything but objects.
    fn objects(&self, key: &str) -> Option<Vec<&Message>> {
        self.get(key)?.as_array()?.iter().map(Value::as_object).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_path_prefers_boo_sock() {
        let env = |key: &str| match key {
            "BOO_SOCK" => Some("/tmp/x.sock".to_string()),
            "HOME" => Some("/home/me".to_string()),
            _ => None,
        };
        assert_eq!(socket_path_from_env(&env), PathBuf::from("/tmp/x.sock"));
        let env = |key: &str| match key {
            "BOO_SOCK" => Some(String::new()),
            "HOME" => Some("/home/me".to_string()),
            _ => None,
        };
        assert_eq!(socket_path_from_env(&env), PathBuf::from("/home/me/.boo/boo.sock"));
    }

    #[test]
    fn request_round_trips_one_line() {
        use std::io::{BufRead, BufReader, Write};

        let dir = std::env::temp_dir().join(format!("boo-ipc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");
        let listener = transport::Listener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let stream = listener.accept().unwrap().expect("a client");
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let reply = serde_json::json!({"ok": true, "echo": request["cmd"]});
            (&stream).write_all(format!("{reply}\n").as_bytes()).unwrap();
            listener.remove_endpoint();
        });
        let reply = request(&msg! {"cmd" => "ping"}, &path, Duration::from_secs(5)).unwrap();
        server.join().unwrap();
        assert_eq!(reply.bool("ok"), Some(true));
        assert_eq!(reply.str("echo"), Some("ping"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn cancel_shuts_down_the_socket_read() {
        use std::io::Read;
        use std::os::unix::net::UnixStream;

        let (reader, _writer) = UnixStream::pair().unwrap();
        let mut reader = transport::Stream::from(reader);
        let cancel = std::sync::Arc::new(Cancel::new());
        assert!(cancel.attach(&reader));
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut byte = [0u8; 1];
            let _ = reader.read(&mut byte);
            let _ = done.send(());
        });
        std::thread::sleep(Duration::from_millis(50));
        cancel.cancel();
        finished.recv_timeout(Duration::from_secs(2)).expect("read returns");
        let (other, _) = UnixStream::pair().unwrap();
        assert!(!cancel.attach(&transport::Stream::from(other)), "a cancelled request must not start a new read");
    }

    #[cfg(unix)]
    #[test]
    fn too_long_socket_path_is_reported() {
        let path = std::path::PathBuf::from(format!("/tmp/{}.sock", "x".repeat(120)));
        let error = request(&Message::new(), &path, Duration::from_secs(1)).unwrap_err();
        assert!(error.0.starts_with("socket path too long"), "{error}");
    }

    #[test]
    fn missing_socket_says_boo_is_not_running() {
        let error = request(&Message::new(), std::path::Path::new("/nonexistent/boo.sock"), Duration::from_secs(1))
            .unwrap_err();
        assert!(error.0.starts_with("Boo is not running"), "{error}");
    }
}
