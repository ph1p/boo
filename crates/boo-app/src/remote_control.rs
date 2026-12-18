//! Remote Control: a small HTTP server on
//! `remoteControlPort` that serves the web UI and answers `POST /api/cmd`
//! from a phone or another computer on the LAN.
//!
//! One request per connection (`Connection: close`). Only allow-listed
//! control commands run, and only with `Authorization: Bearer <token>`; the
//! token is fresh on every start and travels in the URL fragment, which the
//! browser never sends. The server stops itself after 30 minutes without an
//! authorized request. The web UI is a phone client: an agent inbox and a
//! terminal view that renders `get_view` VT snapshots in colour with the
//! ghostty-vt wasm (plain `get_screen` text if it fails to load). It can
//! read and type but never resize: no size command is allow-listed.
//! There is no `/api/stream`: the view polls snapshots.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use boo_ipc::Message;
use serde_json::{json, Value};

/// Runs a control command for a client and returns the reply.
pub type Dispatch = Arc<dyn Fn(&str, &Message) -> Message + Send + Sync>;

/// The commands a remote client may run.
pub const ALLOWED_COMMANDS: [&str; 8] =
    ["get_state", "get_view", "get_screen", "send_text", "send_key", "agent_inbox", "agent_respond", "agent_jump"];

/// The largest request body accepted; larger requests drop the connection.
pub const MAX_BODY: usize = 65_536;
/// The largest request head accepted.
const MAX_HEAD: usize = 16_384;
pub const MAX_CLIENTS: usize = 32;
/// A client that sends nothing for this long is dropped.
pub const READ_TIMEOUT: Duration = Duration::from_secs(15);
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// The server stops after this long without an authorized request.
pub const IDLE_STOP: Duration = Duration::from_secs(30 * 60);
/// How often the accept loop checks for a stop.
const POLL: Duration = Duration::from_millis(100);

const INDEX: &[u8] = include_bytes!("../assets/remote-control/index.html");
/// Gzipped by `build.rs`, served with `Content-Encoding: gzip`.
const WASM_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ghostty-vt.wasm.gz"));
const MANIFEST: &[u8] = include_bytes!("../assets/remote-control/manifest.webmanifest");
const ICON_192: &[u8] = include_bytes!("../assets/remote-control/icon-192.png");
const ICON_512: &[u8] = include_bytes!("../assets/remote-control/icon-512.png");
const TOUCH_ICON: &[u8] = include_bytes!("../assets/remote-control/apple-touch-icon.png");

/// A response: status line text, content type and body.
#[derive(Debug, PartialEq)]
pub struct Response {
    pub status: &'static str,
    pub content_type: &'static str,
    /// The `Content-Encoding` of `body`, when it is stored compressed.
    pub encoding: Option<&'static str>,
    pub body: Vec<u8>,
}

impl Response {
    fn bytes(status: &'static str, content_type: &'static str, body: &[u8]) -> Self {
        Response { status, content_type, encoding: None, body: body.to_vec() }
    }

    fn json(status: &'static str, value: &Value) -> Self {
        Response { status, content_type: "application/json", encoding: None, body: value.to_string().into_bytes() }
    }

    fn error(status: &'static str) -> Self {
        Response { status, content_type: "text/plain", encoding: None, body: status.as_bytes().to_vec() }
    }

    /// The full HTTP message.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 {}\r\nContent-Type: {}\r\n{}Content-Length: {}\r\nCache-Control: no-store\r\n\
             X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n\
             Connection: close\r\n\r\n",
            self.status,
            self.content_type,
            self.encoding.map(|encoding| format!("Content-Encoding: {encoding}\r\n")).unwrap_or_default(),
            self.body.len()
        )
        .into_bytes();
        out.extend_from_slice(&self.body);
        out
    }
}

/// The value of header `name` (case-insensitive) in `head`, trimmed.
pub fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.split("\r\n").skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// Whether `head` carries `Authorization: Bearer <token>`. An empty token
/// never matches; the comparison takes the same time for every same-length
/// value.
pub fn authorized(head: &str, token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    let Some(value) = header_value(head, "authorization") else { return false };
    constant_time_eq(value.as_bytes(), format!("Bearer {token}").as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

/// The body length `head` announces; `None` when it is over [`MAX_BODY`] or
/// not a number.
pub fn content_length(head: &str) -> Option<usize> {
    match header_value(head, "content-length") {
        None => Some(0),
        Some(value) => value.parse::<usize>().ok().filter(|&n| n <= MAX_BODY),
    }
}

/// What a request gets. `activity` is called for every authorized request.
pub fn respond(head: &str, body: &[u8], token: &str, dispatch: Option<&Dispatch>, activity: &dyn Fn()) -> Response {
    let mut parts = head.lines().next().unwrap_or("").split(' ');
    let (Some(method), Some(target)) = (parts.next().filter(|m| !m.is_empty()), parts.next()) else {
        return Response::error("400 Bad Request");
    };
    let path = target.split('?').next().unwrap_or(target);
    match (method, path) {
        ("GET", "/" | "/index.html") => Response::bytes("200 OK", "text/html; charset=utf-8", INDEX),
        ("GET", "/ghostty-vt.wasm") => {
            Response { encoding: Some("gzip"), ..Response::bytes("200 OK", "application/wasm", WASM_GZ) }
        }
        ("GET", "/manifest.webmanifest") => Response::bytes("200 OK", "application/manifest+json", MANIFEST),
        ("GET", "/icon-192.png") => Response::bytes("200 OK", "image/png", ICON_192),
        ("GET", "/icon-512.png") => Response::bytes("200 OK", "image/png", ICON_512),
        ("GET", "/apple-touch-icon.png") => Response::bytes("200 OK", "image/png", TOUCH_ICON),
        ("POST", "/api/cmd") => {
            if !authorized(head, token) {
                return Response::json("401 Unauthorized", &json!({"ok": false, "error": "unauthorized"}));
            }
            activity();
            command(body, dispatch)
        }
        _ => Response::error("404 Not Found"),
    }
}

fn command(body: &[u8], dispatch: Option<&Dispatch>) -> Response {
    let message = serde_json::from_slice::<Value>(body).ok().and_then(|value| match value {
        Value::Object(map) => Some(map),
        _ => None,
    });
    let Some((cmd, message)) = message.and_then(|m| Some((m.get("cmd")?.as_str()?.to_string(), m))) else {
        return Response::json("400 Bad Request", &json!({"ok": false, "error": "invalid json"}));
    };
    if !ALLOWED_COMMANDS.contains(&cmd.as_str()) {
        return Response::json("403 Forbidden", &json!({"ok": false, "error": format!("command not allowed: {cmd}")}));
    }
    let Some(dispatch) = dispatch else {
        return Response::json("503 Service Unavailable", &json!({"ok": false, "error": "no handler"}));
    };
    Response::json("200 OK", &Value::Object(dispatch(&cmd, &message)))
}

/// The position after the blank line that ends the head, if read.
fn head_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// Reads one request: the head as text and the body. `None` drops the
/// connection (timeout, too large, closed early).
fn read_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(end) = head_end(&buffer) {
            break end;
        }
        if buffer.len() > MAX_HEAD {
            return None;
        }
        let n = stream.read(&mut chunk).ok().filter(|&n| n > 0)?;
        buffer.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buffer[..end - 4]).into_owned();
    let length = content_length(&head)?;
    let mut body = buffer.split_off(end);
    while body.len() < length {
        let n = stream.read(&mut chunk).ok().filter(|&n| n > 0)?;
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(length);
    Some((head, body))
}

/// 16 random bytes as lowercase hex.
pub fn new_token() -> String {
    let mut bytes = [0u8; 16];
    let read = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes));
    if read.is_err() {
        // No urandom: fall back to the clock and the process id.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        bytes = (now ^ (u128::from(std::process::id()) << 64)).to_le_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The URL a client opens: the token rides in the fragment.
pub fn url(host: Ipv4Addr, port: u16, token: &str) -> String {
    format!("http://{host}:{port}/#{token}")
}

/// The first non-loopback IPv4 address, `en0` first; loopback without one.
pub fn lan_address() -> Ipv4Addr {
    pick_address(&interfaces()).unwrap_or(Ipv4Addr::LOCALHOST)
}

/// The address to show from `(interface, address)` pairs.
pub fn pick_address(interfaces: &[(String, Ipv4Addr)]) -> Option<Ipv4Addr> {
    let usable = |(_, ip): &&(String, Ipv4Addr)| !ip.is_loopback() && !ip.is_unspecified();
    interfaces
        .iter()
        .filter(usable)
        .find(|(name, _)| name == "en0")
        .or_else(|| interfaces.iter().find(usable))
        .map(|(_, ip)| *ip)
}

#[cfg(unix)]
fn interfaces() -> Vec<(String, Ipv4Addr)> {
    let mut out = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list`, freed below; each entry is read only
    // while the list lives.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut entry = list;
        while !entry.is_null() {
            let ifa = &*entry;
            let up = ifa.ifa_flags & libc::IFF_UP as libc::c_uint != 0;
            if up && !ifa.ifa_addr.is_null() && i32::from((*ifa.ifa_addr).sa_family) == libc::AF_INET {
                let addr = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let ip = Ipv4Addr::from(u32::from_be(addr.sin_addr.s_addr));
                let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                out.push((name, ip));
            }
            entry = ifa.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    out
}

#[cfg(not(unix))]
fn interfaces() -> Vec<(String, Ipv4Addr)> {
    Vec::new()
}

/// A running server. Dropping it stops it.
pub struct RemoteControl {
    port: u16,
    token: String,
    url: String,
    running: Arc<AtomicBool>,
}

impl RemoteControl {
    /// Listens on every interface at `port` and answers with `dispatch`.
    pub fn start(port: u16, dispatch: Dispatch) -> std::io::Result<Self> {
        Self::start_on(Ipv4Addr::UNSPECIFIED, port, dispatch, IDLE_STOP)
    }

    fn start_on(bind: Ipv4Addr, port: u16, dispatch: Dispatch, idle: Duration) -> std::io::Result<Self> {
        let listener = TcpListener::bind((bind, port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let token = new_token();
        let url = url(lan_address(), port, &token);
        let running = Arc::new(AtomicBool::new(true));
        let state = Arc::new(Serve {
            token: token.clone(),
            dispatch,
            clients: AtomicUsize::new(0),
            activity: Mutex::new(Instant::now()),
        });
        let flag = running.clone();
        thread::Builder::new()
            .name("boo-remote-control".into())
            .spawn(move || accept_loop(listener, state, flag, idle))?;
        Ok(RemoteControl { port, token, url, running })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// False after [`stop`](Self::stop) or an idle stop.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
    }
}

impl Drop for RemoteControl {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Serve {
    token: String,
    dispatch: Dispatch,
    clients: AtomicUsize,
    activity: Mutex<Instant>,
}

fn accept_loop(listener: TcpListener, state: Arc<Serve>, running: Arc<AtomicBool>, idle: Duration) {
    while running.load(Ordering::SeqCst) {
        let since = state.activity.lock().map(|at| at.elapsed()).unwrap_or_default();
        if since >= idle {
            running.store(false, Ordering::SeqCst);
            break;
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if state.clients.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
                    state.clients.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let spawned = thread::Builder::new().name("boo-remote-client".into()).spawn({
                    let state = state.clone();
                    move || {
                        serve(stream, &state);
                        state.clients.fetch_sub(1, Ordering::SeqCst);
                    }
                });
                if spawned.is_err() {
                    state.clients.fetch_sub(1, Ordering::SeqCst);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(POLL),
            Err(_) => thread::sleep(POLL),
        }
    }
}

fn serve(mut stream: TcpStream, state: &Serve) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let Some((head, body)) = read_request(&mut stream) else { return };
    let activity = || {
        if let Ok(mut at) = state.activity.lock() {
            *at = Instant::now();
        }
    };
    let response = respond(&head, &body, &state.token, Some(&state.dispatch), &activity);
    let _ = stream.write_all(&response.encode());
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn echo() -> Dispatch {
        Arc::new(|cmd: &str, _: &Message| {
            let mut reply = Message::new();
            reply.insert("ok".into(), Value::Bool(true));
            reply.insert("cmd".into(), Value::String(cmd.into()));
            reply
        })
    }

    fn post(token: Option<&str>) -> String {
        let auth = token.map(|t| format!("\r\nAuthorization: Bearer {t}")).unwrap_or_default();
        format!("POST /api/cmd HTTP/1.1\r\nHost: x{auth}")
    }

    #[test]
    fn headers_match_any_case_and_trim() {
        let head = "GET / HTTP/1.1\r\nHost: a\r\nAUTHORIZATION:   Bearer abc  \r\nContent-Length: 12";
        assert_eq!(header_value(head, "authorization"), Some("Bearer abc"));
        assert_eq!(content_length(head), Some(12));
        assert_eq!(content_length("GET / HTTP/1.1"), Some(0));
        assert_eq!(content_length("POST / HTTP/1.1\r\nContent-Length: 65537"), None);
        assert_eq!(content_length("POST / HTTP/1.1\r\nContent-Length: x"), None);
    }

    #[test]
    fn only_the_bearer_token_authorizes() {
        assert!(authorized(&post(Some("t0k")), "t0k"));
        assert!(!authorized(&post(Some("t0x")), "t0k"));
        assert!(!authorized(&post(None), "t0k"));
        assert!(!authorized(&post(Some("")), ""));
        // The token is never read from the query.
        assert!(!authorized("POST /api/cmd?token=t0k HTTP/1.1", "t0k"));
    }

    #[test]
    fn routes_serve_the_assets() {
        let none = || {};
        let index = respond("GET /?x=1 HTTP/1.1", b"", "t", None, &none);
        assert_eq!((index.status, index.content_type), ("200 OK", "text/html; charset=utf-8"));
        assert_eq!(index.body, INDEX);
        assert_eq!(respond("GET /icon-512.png HTTP/1.1", b"", "t", None, &none).content_type, "image/png");
        assert_eq!(
            respond("GET /manifest.webmanifest HTTP/1.1", b"", "t", None, &none).content_type,
            "application/manifest+json"
        );
        let missing = respond("GET /etc/passwd HTTP/1.1", b"", "t", None, &none);
        assert_eq!(missing, Response::error("404 Not Found"));
        assert_eq!(respond("POST /api/stream HTTP/1.1", b"", "t", None, &none).status, "404 Not Found");
        assert_eq!(respond("", b"", "t", None, &none).status, "400 Bad Request");
    }

    #[test]
    fn commands_need_auth_and_the_allowlist() {
        let hits = Cell::new(0);
        let activity = || hits.set(hits.get() + 1);
        let dispatch = echo();
        let run = |head: &str, body: &str| respond(head, body.as_bytes(), "tok", Some(&dispatch), &activity);

        let denied = run(&post(Some("bad")), r#"{"cmd":"get_state"}"#);
        assert_eq!(denied.status, "401 Unauthorized");
        assert_eq!(
            serde_json::from_slice::<Value>(&denied.body).unwrap(),
            json!({"ok": false, "error": "unauthorized"})
        );
        assert_eq!(hits.get(), 0);

        let ok = run(&post(Some("tok")), r#"{"cmd":"get_state"}"#);
        assert_eq!(ok.status, "200 OK");
        assert_eq!(serde_json::from_slice::<Value>(&ok.body).unwrap(), json!({"ok": true, "cmd": "get_state"}));
        assert_eq!(hits.get(), 1);

        let blocked = run(&post(Some("tok")), r#"{"cmd":"quit"}"#);
        assert_eq!(blocked.status, "403 Forbidden");
        assert_eq!(
            serde_json::from_slice::<Value>(&blocked.body).unwrap(),
            json!({"ok": false, "error": "command not allowed: quit"})
        );
        assert_eq!(run(&post(Some("tok")), "[1]").status, "400 Bad Request");
        assert_eq!(run(&post(Some("tok")), r#"{"cmd":1}"#).status, "400 Bad Request");
        let none = respond(&post(Some("tok")), br#"{"cmd":"get_state"}"#, "tok", None, &activity);
        assert_eq!(none.status, "503 Service Unavailable");
    }

    #[test]
    fn the_phone_client_never_resizes() {
        // No allow-listed command changes a terminal's size.
        for cmd in ALLOWED_COMMANDS {
            assert!(!cmd.contains("resize") && !cmd.contains("size") && !cmd.contains("viewport"), "{cmd}");
        }
        let none = || {};
        let dispatch = echo();
        for cmd in ["resize_pane", "set_viewport", "resize"] {
            let body = format!(r#"{{"cmd":"{cmd}"}}"#);
            let reply = respond(&post(Some("tok")), body.as_bytes(), "tok", Some(&dispatch), &none);
            assert_eq!(reply.status, "403 Forbidden", "{cmd}");
        }
        // The page calls only allow-listed commands, none for size, and has no stream.
        let page = std::str::from_utf8(INDEX).unwrap();
        let mut called = Vec::new();
        for part in page.split("api(\"").skip(1) {
            called.push(part.split('"').next().unwrap());
        }
        assert!(!called.is_empty());
        for cmd in called {
            assert!(ALLOWED_COMMANDS.contains(&cmd), "page calls {cmd}");
        }
        assert!(!page.contains("/api/stream") && !page.contains("resize_pane"));
        let wasm = respond("GET /ghostty-vt.wasm HTTP/1.1", b"", "t", None, &none);
        assert_eq!((wasm.content_type, wasm.encoding), ("application/wasm", Some("gzip")));
        assert!(String::from_utf8_lossy(&wasm.encode()).contains("\r\nContent-Encoding: gzip\r\n"));
        assert_eq!(&wasm.body[..2], &[0x1f, 0x8b], "a gzip stream");
        assert!(page.contains("/ghostty-vt.wasm") && page.contains("get_view"));
    }

    #[test]
    fn responses_carry_the_hardening_headers() {
        let text = String::from_utf8(Response::error("404 Not Found").encode()).unwrap();
        assert!(text.starts_with("HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: 13\r\n"));
        for header in
            ["Cache-Control: no-store", "X-Frame-Options: DENY", "Referrer-Policy: no-referrer", "Connection: close"]
        {
            assert!(text.contains(header), "{header}");
        }
        assert!(text.ends_with("\r\n\r\n404 Not Found"));
    }

    #[test]
    fn token_url_and_address() {
        let token = new_token();
        assert_eq!(token.len(), 32);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(token, new_token());
        assert_eq!(url(Ipv4Addr::new(10, 0, 0, 2), 8899, "ab"), "http://10.0.0.2:8899/#ab");
        let lo = ("lo0".to_string(), Ipv4Addr::LOCALHOST);
        let en1 = ("en1".to_string(), Ipv4Addr::new(10, 0, 0, 9));
        let en0 = ("en0".to_string(), Ipv4Addr::new(192, 168, 1, 4));
        assert_eq!(pick_address(&[lo.clone(), en1.clone(), en0]), Some(Ipv4Addr::new(192, 168, 1, 4)));
        assert_eq!(pick_address(&[lo.clone(), en1]), Some(Ipv4Addr::new(10, 0, 0, 9)));
        assert_eq!(pick_address(&[lo]), None);
    }

    fn request(port: u16, raw: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.write_all(raw.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = stream.read_to_string(&mut out);
        out
    }

    #[test]
    fn serves_commands_over_http() {
        let server = RemoteControl::start_on(Ipv4Addr::LOCALHOST, 0, echo(), IDLE_STOP).unwrap();
        assert!(server.url().ends_with(&format!(":{}/#{}", server.port(), server.token())));
        let body = r#"{"cmd":"get_screen"}"#;
        let raw = format!(
            "POST /api/cmd HTTP/1.1\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\n\r\n{body}",
            server.token(),
            body.len()
        );
        let reply = request(server.port(), &raw);
        assert!(reply.starts_with("HTTP/1.1 200 OK\r\n"), "{reply}");
        assert!(reply.ends_with(r#"{"ok":true,"cmd":"get_screen"}"#), "{reply}");
        let big = request(server.port(), "POST /api/cmd HTTP/1.1\r\nContent-Length: 70000\r\n\r\n");
        assert_eq!(big, "");
        server.stop();
        assert!(!server.is_running());
    }

    #[test]
    fn stops_when_idle() {
        let server = RemoteControl::start_on(Ipv4Addr::LOCALHOST, 0, echo(), Duration::from_millis(50)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while server.is_running() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!server.is_running());
    }
}
