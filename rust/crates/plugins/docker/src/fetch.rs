//! Talks to the Docker daemon over its unix socket (the Engine API, as the
//! Swift plugin does) and runs the docker CLI for compose. Every function
//! here blocks: call it from a `Poller` or `Task` thread.

use std::path::Path;
use std::time::Duration;

use boo_plugin::process;

use crate::model::{self, ComposeAction, ComposeProject, Container, Image, Network, Volume};

const API: &str = "/v1.43";
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const ACTION_TIMEOUT: Duration = Duration::from_secs(60);

/// Everything the panel shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub socket: String,
    pub containers: Vec<Container>,
    pub images: Vec<Image>,
    pub networks: Vec<Network>,
    pub volumes: Vec<Volume>,
}

/// The daemon socket: the configured path, else the first that exists of
/// [`model::socket_candidates`].
pub fn find_socket(configured: &str) -> Result<String, String> {
    let configured = configured.trim();
    if !configured.is_empty() {
        let path = expand_home(configured);
        return if Path::new(&path).exists() { Ok(path) } else { Err(format!("Socket not found at {path}")) };
    }
    let docker_host = std::env::var("DOCKER_HOST").ok();
    let home = std::env::var("HOME").ok();
    model::socket_candidates(docker_host.as_deref(), home.as_deref())
        .into_iter()
        .find(|p| Path::new(p).exists())
        .ok_or_else(|| "No Docker socket found".to_string())
}

fn expand_home(path: &str) -> String {
    match (path.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => path.to_string(),
    }
}

/// One HTTP request over the socket: status and body.
#[cfg(unix)]
pub fn request(socket: &str, method: &str, path: &str, timeout: Duration) -> Result<(u16, String), String> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(socket).map_err(|e| format!("Cannot connect to {socket}: {e}"))?;
    stream.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    let head = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
    stream.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| format!("Docker daemon: {e}"))?;
    let (status, body) = model::parse_http_response(&raw)?;
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

#[cfg(not(unix))]
pub fn request(_socket: &str, _method: &str, _path: &str, _timeout: Duration) -> Result<(u16, String), String> {
    Err("Docker sockets need a unix system".into())
}

fn get(socket: &str, path: &str) -> Result<String, String> {
    match request(socket, "GET", &format!("{API}{path}"), READ_TIMEOUT)? {
        (status, body) if status < 300 => Ok(body),
        (status, body) => Err(format!("{status}: {}", model::api_error(&body))),
    }
}

/// Loads a [`Snapshot`]. Fails when no socket answers; the image, network
/// and volume lists are empty when only they fail.
pub fn snapshot(configured: &str) -> Result<Snapshot, String> {
    let socket = find_socket(configured)?;
    if !matches!(request(&socket, "GET", "/_ping", READ_TIMEOUT), Ok((200, _))) {
        return Err("Docker socket found but daemon is not responding".into());
    }
    let s = socket.as_str();
    let (containers, images, networks, volumes) = std::thread::scope(|scope| {
        let containers = scope.spawn(|| get(s, "/containers/json?all=true"));
        let images = scope.spawn(|| get(s, "/images/json"));
        let networks = scope.spawn(|| get(s, "/networks"));
        let volumes = scope.spawn(|| get(s, "/volumes"));
        let join = |h: std::thread::ScopedJoinHandle<'_, Result<String, String>>| {
            h.join().unwrap_or_else(|_| Err("docker thread panicked".into()))
        };
        (join(containers), join(images), join(networks), join(volumes))
    });
    Ok(Snapshot {
        containers: model::parse_containers(&containers?),
        images: images.map(|b| model::parse_images(&b)).unwrap_or_default(),
        networks: networks.map(|b| model::parse_networks(&b)).unwrap_or_default(),
        volumes: volumes.map(|b| model::parse_volumes(&b)).unwrap_or_default(),
        socket,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContainerOp {
    Start,
    Stop,
    Restart,
    Pause,
    Unpause,
    Remove,
}

impl ContainerOp {
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "Start",
            Self::Stop => "Stop",
            Self::Restart => "Restart",
            Self::Pause => "Pause",
            Self::Unpause => "Unpause",
            Self::Remove => "Remove",
        }
    }
}

/// A change the panel makes, run in the background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Container { id: String, name: String, op: ContainerOp },
    RemoveImage { id: String, tag: String },
    RemoveNetwork { id: String, name: String },
    RemoveVolume { name: String },
    Compose { project: Box<ComposeProject>, action: ComposeAction },
}

impl Action {
    pub fn label(&self) -> String {
        match self {
            Action::Container { name, op, .. } => format!("{} {name}", op.label()),
            Action::RemoveImage { tag, .. } => format!("Remove image {tag}"),
            Action::RemoveNetwork { name, .. } => format!("Remove network {name}"),
            Action::RemoveVolume { name } => format!("Remove volume {name}"),
            Action::Compose { project, action } => {
                format!("docker compose {} {}", action.as_str(), project.display_name())
            }
        }
    }

    /// The Engine API request: method and path.
    pub fn endpoint(&self) -> Option<(&'static str, String)> {
        Some(match self {
            Action::Container { id, op: ContainerOp::Remove, .. } => ("DELETE", format!("{API}/containers/{id}")),
            Action::Container { id, op, .. } => {
                let verb = match op {
                    ContainerOp::Start => "start",
                    ContainerOp::Stop => "stop",
                    ContainerOp::Restart => "restart",
                    ContainerOp::Pause => "pause",
                    ContainerOp::Unpause => "unpause",
                    ContainerOp::Remove => unreachable!(),
                };
                ("POST", format!("{API}/containers/{id}/{verb}"))
            }
            Action::RemoveImage { id, .. } => ("DELETE", format!("{API}/images/{id}")),
            Action::RemoveNetwork { id, .. } => ("DELETE", format!("{API}/networks/{id}")),
            Action::RemoveVolume { name } => ("DELETE", format!("{API}/volumes/{}", percent_encode(name))),
            Action::Compose { .. } => return None,
        })
    }
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The docker CLI, for compose: the usual install paths, then `PATH`.
pub fn docker_cli() -> Option<String> {
    ["/usr/local/bin/docker", "/opt/homebrew/bin/docker", "/usr/bin/docker"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .map(str::to_string)
        .or_else(|| process::exists("docker").then(|| "docker".to_string()))
}

/// Runs `action` against `socket`.
pub fn run_action(socket: &str, action: &Action) -> Result<(), String> {
    if let Action::Compose { project, action } = action {
        return run_compose(project, *action);
    }
    let Some((method, path)) = action.endpoint() else { return Ok(()) };
    match request(socket, method, &path, ACTION_TIMEOUT)? {
        // 304: already started or stopped.
        (status, _) if status < 400 => Ok(()),
        (status, body) => {
            let message = model::api_error(&body);
            Err(if message.is_empty() { format!("HTTP {status}") } else { message })
        }
    }
}

fn run_compose(project: &ComposeProject, action: ComposeAction) -> Result<(), String> {
    let cli = docker_cli().ok_or("docker CLI not found")?;
    let args = project.arguments(action, |f| Path::new(f).exists());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let cwd = project.working_dir.as_deref().map(Path::new).filter(|p| p.is_dir());
    let out = process::run(&cli, &args, cwd, Duration::from_secs(action.timeout_secs())).map_err(|e| {
        if e.contains("timed out") {
            format!("docker compose {} timed out", action.as_str())
        } else {
            e
        }
    })?;
    if out.success() {
        return Ok(());
    }
    let err = out.stderr.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    Err(if err.is_empty() { format!("docker compose {} failed", action.as_str()) } else { err })
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};

    /// A fake daemon: answers each request by path, records the request
    /// lines.
    pub(crate) fn fake_daemon(name: &str) -> (String, Arc<Mutex<Vec<String>>>) {
        let path = std::env::temp_dir().join(format!("bood-{name}-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let line = String::from_utf8_lossy(&buf).lines().next().unwrap_or("").to_string();
                log.lock().unwrap().push(line.clone());
                let path = line.split_whitespace().nth(1).unwrap_or("");
                let (status, body) = match path {
                    "/_ping" => ("200 OK", "OK".to_string()),
                    p if p.ends_with("/containers/json?all=true") => (
                        "200 OK",
                        r#"[{"Id":"aaaabbbbccccdddd","Names":["/web"],"Image":"nginx","Status":"Up","State":"running"}]"#
                            .to_string(),
                    ),
                    p if p.ends_with("/images/json") => ("200 OK", r#"[{"Id":"sha256:1234567890abcdef","RepoTags":["a:1"],"Size":10}]"#.into()),
                    p if p.ends_with("/networks") => ("200 OK", "[]".into()),
                    p if p.ends_with("/volumes") => ("500 Internal Server Error", r#"{"message":"boom"}"#.into()),
                    p if p.contains("/containers/bad/") => ("404 Not Found", r#"{"message":"No such container: bad"}"#.into()),
                    _ => ("204 No Content", String::new()),
                };
                // Chunked, as the daemon answers.
                let reply = format!(
                    "HTTP/1.1 {status}\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        (path.to_string_lossy().into_owned(), seen)
    }

    #[test]
    fn snapshot_reads_every_list() {
        let (socket, _) = fake_daemon("snap");
        let snap = snapshot(&socket).unwrap();
        assert_eq!(snap.socket, socket);
        assert_eq!(snap.containers.len(), 1);
        assert_eq!(snap.containers[0].name, "web");
        assert_eq!(snap.images[0].id, "1234567890ab");
        assert!(snap.networks.is_empty());
        // A failing list is empty, not an error.
        assert!(snap.volumes.is_empty());
        let _ = std::fs::remove_file(socket);
    }

    #[test]
    fn actions_hit_the_engine_api() {
        let (socket, seen) = fake_daemon("act");
        let stop = Action::Container { id: "abc".into(), name: "web".into(), op: ContainerOp::Stop };
        run_action(&socket, &stop).unwrap();
        run_action(&socket, &Action::RemoveVolume { name: "my vol".into() }).unwrap();
        let bad = Action::Container { id: "bad".into(), name: "bad".into(), op: ContainerOp::Start };
        assert_eq!(run_action(&socket, &bad).unwrap_err(), "No such container: bad");
        let seen = seen.lock().unwrap().clone();
        assert_eq!(
            seen,
            [
                "POST /v1.43/containers/abc/stop HTTP/1.1",
                "DELETE /v1.43/volumes/my%20vol HTTP/1.1",
                "POST /v1.43/containers/bad/start HTTP/1.1"
            ]
        );
        let _ = std::fs::remove_file(socket);
    }

    #[test]
    fn missing_sockets_explain_themselves() {
        assert_eq!(
            find_socket("/nonexistent/docker.sock").unwrap_err(),
            "Socket not found at /nonexistent/docker.sock"
        );
        let err = snapshot("/nonexistent/docker.sock").unwrap_err();
        assert!(err.starts_with("Socket not found"));
        // A socket file nobody listens on.
        let path = std::env::temp_dir().join(format!("bood-dead-{}.sock", std::process::id()));
        drop(UnixListener::bind(&path));
        if path.exists() {
            assert_eq!(
                snapshot(path.to_str().unwrap()).unwrap_err(),
                "Docker socket found but daemon is not responding"
            );
            let _ = std::fs::remove_file(path);
        }
        let remove = Action::Container { id: "x".into(), name: "x".into(), op: ContainerOp::Remove };
        assert_eq!(remove.endpoint().unwrap(), ("DELETE", "/v1.43/containers/x".to_string()));
        assert_eq!(remove.label(), "Remove x");
    }
}
