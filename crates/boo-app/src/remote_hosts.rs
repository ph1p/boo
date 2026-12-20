//! Remote machines: one managed `ssh` per host forwards the host's `boo-server`
//! socket to `~/.boo/run/remote/<host>.sock`, and a [`DaemonClient`] on that
//! socket lets tabs run shells there. A host reconnects with backoff when the
//! tunnel drops, and every ssh child is killed by [`shutdown_all`].
//!
//! The tunnel runs `ssh -T … 'boo-server --ensure; exec cat'` and holds the
//! child's stdin open: when this process dies the pipe closes, `cat` ends and
//! so does the ssh session, so no tunnel outlives the app.

use crate::paths::BooPaths;
use boo_core::sync::lock;
use boo_ipc::server::{error_reply, ok_reply};
use boo_ipc::{Message, MessageExt};
use boo_term::DaemonClient;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// How a host's tunnel is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Connected,
    /// The last attempt or connection failed; the reason is for the user.
    Disconnected(String),
    /// The host has no `boo-server`, or installing it failed (the reason
    /// says which). Boo stops retrying until someone installs it.
    Missing(String),
    /// Boo copies `boo-server` to the host; the text is the current step.
    Installing(String),
    /// `boo-server --uninstall` runs on the host.
    Uninstalling,
}

impl Status {
    /// `connecting`, `connected`, `disconnected`, `missing`, `installing` or `uninstalling`.
    pub fn name(&self) -> &'static str {
        match self {
            Status::Connecting => "connecting",
            Status::Connected => "connected",
            Status::Disconnected(_) => "disconnected",
            Status::Missing(_) => "missing",
            Status::Installing(_) => "installing",
            Status::Uninstalling => "uninstalling",
        }
    }

    /// The text that goes with the state, for the user.
    pub fn reason(&self) -> Option<&str> {
        match self {
            Status::Disconnected(text) | Status::Missing(text) | Status::Installing(text) => Some(text),
            _ => None,
        }
    }
}

/// Why a host is [`Status::Missing`] before anyone tried to install.
pub const NOT_INSTALLED: &str = "boo-server is not installed on the host";

/// The remote `sh -lc` command around `boo-server --ensure`, with `$tail` run after
/// it. A login shell finds binaries the plain ssh command's PATH does not have.
macro_rules! ensure_command {
    ($tail:literal) => {
        concat!("sh -lc 'PATH=\"$PATH:$HOME/.local/bin:$HOME/.cargo/bin\" boo-server --ensure", $tail, "'")
    };
}

/// Makes sure a `boo-server` runs on the remote host and prints its socket path.
const ENSURE: &str = ensure_command!("");

/// The same, then waits on stdin so the session lives as long as the tunnel.
const TUNNEL_COMMAND: &str = ensure_command!(" >/dev/null; exec cat");

const ENSURE_TIMEOUT: Duration = Duration::from_secs(30);
const UNINSTALL_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(250);
/// How long a control command waits on a remote daemon: a person is waiting, and a
/// half-dead tunnel would otherwise hold the answer for the full 5 s reply timeout.
const QUERY_TIMEOUT: Duration = Duration::from_millis(1500);
/// Longest unix socket path that is safe on macOS (104 bytes with the NUL).
const MAX_SOCKET_PATH: usize = 100;

/// Whether `host` is an SSH destination Boo accepts: an alias, `host`, `user@host`
/// or `host:port`-like text, never an option.
pub fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && !host.starts_with('-')
        && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@' | ':'))
}

/// The local socket the tunnel to `host` listens on, in `run_dir/remote/`.
pub fn socket_for(run_dir: &Path, host: &str) -> PathBuf {
    let dir = run_dir.join("remote");
    let name: String =
        host.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') { c } else { '_' }).collect();
    let path = dir.join(format!("{name}.sock"));
    if path.as_os_str().len() <= MAX_SOCKET_PATH {
        return path;
    }
    // A very long name would overflow the socket path limit: use a stable hash.
    let hash = host
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
    dir.join(format!("h{hash:016x}.sock"))
}

/// The ssh arguments that run `command` on `host`; with `forward` as
/// `(local socket, remote socket)` it also forwards one to the other.
pub fn ssh_args(host: &str, forward: Option<(&Path, &str)>, command: &str) -> Vec<String> {
    let mut args: Vec<String> =
        ["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "-o", "StrictHostKeyChecking=accept-new"]
            .iter()
            .map(|arg| (*arg).to_string())
            .collect();
    // A user's multiplexing would hand the forward to a master and end this child at once.
    args.extend(["-o", "ControlMaster=no", "-o", "ControlPath=none"].map(String::from));
    if let Some((local, remote)) = forward {
        args.extend(
            ["-o", "ExitOnForwardFailure=yes", "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"]
                .map(String::from),
        );
        args.push("-L".to_string());
        args.push(format!("{}:{remote}", local.display()));
    }
    args.extend(["--".to_string(), host.to_string(), command.to_string()]);
    args
}

/// The socket path `boo-server --ensure` printed: its last non-empty line, when absolute.
pub fn parse_socket_line(output: &str) -> Option<String> {
    let line = output.lines().map(str::trim).rfind(|line| !line.is_empty())?;
    (line.starts_with('/') && !line.contains(':')).then(|| line.to_string())
}

/// How long to wait before reconnect attempt `attempt` (0 is the first retry).
pub fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(1u64 << attempt.min(5)).min(Duration::from_secs(30))
}

struct Host {
    name: String,
    status: Mutex<Status>,
    client: Mutex<Option<DaemonClient>>,
    stop: AtomicBool,
    /// The running ssh child, so [`shutdown_all`] can kill it without joining the thread.
    ssh_pid: AtomicI32,
    /// Set to have the host's thread install `boo-server` before it connects.
    install: AtomicBool,
    /// While `boo-server --uninstall` runs, the thread does not reconnect.
    uninstalling: AtomicBool,
}

impl Host {
    fn new(name: &str) -> Self {
        Host {
            name: name.to_string(),
            status: Mutex::new(Status::Connecting),
            client: Mutex::new(None),
            stop: AtomicBool::new(false),
            ssh_pid: AtomicI32::new(0),
            install: AtomicBool::new(false),
            uninstalling: AtomicBool::new(false),
        }
    }

    fn set(&self, status: Status) {
        *lock(&self.status) = status;
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn kill_ssh(&self) {
        let pid = self.ssh_pid.swap(0, Ordering::AcqRel);
        if pid > 0 {
            // SAFETY: plain kill(2) of a child this module spawned.
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
    }
}

fn hosts() -> &'static Mutex<HashMap<String, Arc<Host>>> {
    static HOSTS: OnceLock<Mutex<HashMap<String, Arc<Host>>>> = OnceLock::new();
    HOSTS.get_or_init(Mutex::default)
}

fn host(name: &str) -> Option<Arc<Host>> {
    lock(hosts()).get(name).cloned()
}

/// Starts keeping a tunnel to `host` up. Returns at once; [`status`] says how
/// it goes. A host already attached is left alone.
pub fn attach(name: &str) -> Result<(), String> {
    attach_entry(name, false).map(drop)
}

/// Attaches `name` unless it is; with `install` a new host installs
/// `boo-server` first. Returns the entry and whether it is new.
fn attach_entry(name: &str, install: bool) -> Result<(Arc<Host>, bool), String> {
    if !valid_host(name) {
        return Err(format!("invalid host: {name:?}"));
    }
    let mut map = lock(hosts());
    if let Some(entry) = map.get(name) {
        return Ok((Arc::clone(entry), false));
    }
    let run_dir = BooPaths::from_env().map_or_else(|| PathBuf::from("/tmp/boo-run"), |paths| paths.run_dir());
    let entry = Arc::new(Host::new(name));
    entry.install.store(install, Ordering::Release);
    let worker = Arc::clone(&entry);
    thread::Builder::new()
        .name(format!("boo-remote-{name}"))
        .spawn(move || manage(&worker, &run_dir))
        .map_err(|error| format!("cannot start the tunnel thread: {error}"))?;
    map.insert(name.to_string(), Arc::clone(&entry));
    // Attached anew, the host may ask to install again.
    lock(offered()).retain(|offered| offered != name);
    Ok((entry, true))
}

/// Hosts the GUI already asked about installing `boo-server`.
fn offered() -> &'static Mutex<Vec<String>> {
    static OFFERED: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    OFFERED.get_or_init(Mutex::default)
}

/// Hosts that just turned out to lack `boo-server` and were not offered an
/// install since they were attached. Each is returned once, so the GUI asks
/// once; a person can still install from the Hosts panel or the CLI.
pub fn take_install_prompts() -> Vec<String> {
    let missing: Vec<String> = attached()
        .into_iter()
        .filter(|(_, status)| *status == Status::Missing(NOT_INSTALLED.to_string()))
        .map(|(name, _)| name)
        .collect();
    let mut offered = lock(offered());
    missing
        .into_iter()
        .filter(|name| {
            let new = !offered.contains(name);
            if new {
                offered.push(name.clone());
            }
            new
        })
        .collect()
}

/// Installs `boo-server` on `name` and connects: attaches the host when it
/// is not, and returns at once; [`status`] reports each step.
pub fn install(name: &str) -> Result<(), String> {
    let (entry, new) = attach_entry(name, true)?;
    if new {
        return Ok(());
    }
    match &*lock(&entry.status) {
        Status::Connected => return Err(format!("boo-server already runs on {name}")),
        Status::Installing(_) => return Ok(()),
        Status::Uninstalling => return Err(format!("boo-server is being removed from {name}")),
        _ => {}
    }
    entry.install.store(true, Ordering::Release);
    // A host in its reconnect backoff would wait out the delay first.
    entry.kill_ssh();
    Ok(())
}

/// How removing `boo-server` from a host went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Uninstall {
    Running,
    /// Done; the text is what `boo-server --uninstall` printed.
    Done(String),
    Failed(String),
}

fn uninstalls() -> &'static Mutex<HashMap<String, Uninstall>> {
    static UNINSTALLS: OnceLock<Mutex<HashMap<String, Uninstall>>> = OnceLock::new();
    UNINSTALLS.get_or_init(Mutex::default)
}

/// The last uninstall of `name` this run, if any.
pub fn uninstall_state(name: &str) -> Option<Uninstall> {
    lock(uninstalls()).get(name).cloned()
}

/// Removes `boo-server` from `name`: ends its terminals, stops the server
/// and deletes the binary, then detaches the host. Returns at once;
/// [`uninstall_state`] reports the outcome.
pub fn uninstall(name: &str) -> Result<(), String> {
    if !valid_host(name) {
        return Err(format!("invalid host: {name:?}"));
    }
    {
        let mut map = lock(uninstalls());
        if map.get(name) == Some(&Uninstall::Running) {
            return Err(format!("boo-server is already being removed from {name}"));
        }
        map.insert(name.to_string(), Uninstall::Running);
    }
    let attached = host(name);
    if let Some(entry) = &attached {
        entry.uninstalling.store(true, Ordering::Release);
        entry.set(Status::Uninstalling);
    }
    let owned = name.to_string();
    let spawned = thread::Builder::new().name(format!("boo-remote-uninstall-{name}")).spawn(move || {
        let outcome = remove_from(&owned);
        let state = match outcome {
            Ok(text) => {
                if attached.is_some() {
                    // The tunnel carries the terminals' exit to their tabs before it goes.
                    thread::sleep(Duration::from_millis(500));
                    detach(&owned);
                }
                Uninstall::Done(text)
            }
            Err(reason) => {
                if let Some(entry) = &attached {
                    entry.uninstalling.store(false, Ordering::Release);
                    let up = lock(&entry.client).as_ref().is_some_and(DaemonClient::is_alive);
                    entry.set(if up { Status::Connected } else { Status::Connecting });
                }
                Uninstall::Failed(reason)
            }
        };
        lock(uninstalls()).insert(owned, state);
    });
    spawned.map(drop).map_err(|error| {
        lock(uninstalls()).remove(name);
        format!("cannot start the uninstall: {error}")
    })
}

/// Runs `boo-server --uninstall` on `name` over its own ssh session.
fn remove_from(name: &str) -> Result<String, String> {
    let probe = Host::new(name);
    let output = run_ssh(&probe, install::UNINSTALL, None, UNINSTALL_TIMEOUT)?;
    if output.status.success() {
        return Ok(output.out.trim().to_string());
    }
    if output.status.code() == Some(127) {
        return Err(format!("boo-server is not installed on {name}"));
    }
    Err(format!("boo-server --uninstall failed on {name}: {}", output.detail()))
}

/// Stops the tunnel to `host`. True when it was attached.
pub fn detach(name: &str) -> bool {
    let removed = lock(hosts()).remove(name);
    let Some(entry) = removed else { return false };
    entry.stop.store(true, Ordering::Release);
    entry.kill_ssh();
    true
}

/// The tunnel's state, or `None` when `host` is not attached.
pub fn status(name: &str) -> Option<Status> {
    host(name).map(|entry| lock(&entry.status).clone())
}

/// Every attached host with its state, by name.
pub fn attached() -> Vec<(String, Status)> {
    let map = lock(hosts());
    let mut list: Vec<(String, Status)> =
        map.values().map(|entry| (entry.name.clone(), lock(&entry.status).clone())).collect();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    list
}

/// The connection to the host's `boo-server`, while the tunnel is up.
pub fn client(name: &str) -> Option<DaemonClient> {
    let entry = host(name)?;
    let client = lock(&entry.client).clone()?;
    client.is_alive().then_some(client)
}

/// Terminals to kill on hosts that were down when their tab closed, as
/// `(host, terminal id)`. Without this the remote shell would run on forever.
#[derive(Default)]
struct KillQueue(Vec<(String, String)>);

impl KillQueue {
    fn push(&mut self, host: &str, id: &str) {
        if !self.0.iter().any(|(h, i)| h == host && i == id) {
            self.0.push((host.to_string(), id.to_string()));
        }
    }

    /// Removes and returns the ids queued for `host`.
    fn take(&mut self, host: &str) -> Vec<String> {
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.0).into_iter().partition(|(h, _)| h == host);
        self.0 = rest;
        mine.into_iter().map(|(_, id)| id).collect()
    }
}

fn kill_queue() -> &'static Mutex<KillQueue> {
    static QUEUE: OnceLock<Mutex<KillQueue>> = OnceLock::new();
    QUEUE.get_or_init(Mutex::default)
}

/// Kills terminal `id` on `host`: now when the host is connected, else when
/// it next connects. True when it was sent now.
pub fn kill_terminal(host: &str, id: &str) -> bool {
    if let Some(client) = client(host) {
        if client.kill(id, 0).is_ok() {
            return true;
        }
    }
    lock(kill_queue()).push(host, id);
    false
}

/// Sends the kills queued for `host`; one that fails on a dead connection waits for the next.
fn flush_kills(host: &str, client: &DaemonClient) {
    let ids = lock(kill_queue()).take(host);
    for id in ids {
        if client.kill(&id, 0).is_err() && !client.is_alive() {
            lock(kill_queue()).push(host, &id);
        }
    }
}

/// Kills every ssh child and stops the reconnect loops; call when the app quits.
pub fn shutdown_all() {
    let all: Vec<Arc<Host>> = lock(hosts()).drain().map(|(_, entry)| entry).collect();
    for entry in all {
        entry.stop.store(true, Ordering::Release);
        entry.kill_ssh();
    }
}

/// The control commands that never touch the model, so the app's lock is not
/// held while ssh or a remote daemon answers.
pub const COMMANDS: &[&str] = &[
    "remote_attach",
    "remote_detach",
    "remote_list",
    "remote_status",
    "remote_install",
    "remote_uninstall",
    "remote_uninstalled",
];

/// Answers one of [`COMMANDS`]; `None` for any other command.
///
/// - `remote_attach {host}`: starts the tunnel and returns at once (`status`).
/// - `remote_detach {host}`: stops it.
/// - `remote_status {host?}`: one host's `status` and `reason`, or every host in `hosts`.
/// - `remote_list {host}`: the terminals the host's `boo-server` runs, in `terminals`.
/// - `remote_install {host}`: installs `boo-server` on the host, then connects;
///   returns at once, `remote_status` follows the steps.
/// - `remote_uninstall {host}`: removes `boo-server` from the host; returns at once.
/// - `remote_uninstalled {host}`: how that went: `state` is `running`, `done`,
///   `failed` or `none`, with a `message`.
pub fn command(cmd: &str, message: &Message) -> Option<Message> {
    if !COMMANDS.contains(&cmd) {
        return None;
    }
    Some(match run_command(cmd, message) {
        Ok(reply) | Err(reply) => reply,
    })
}

fn run_command(cmd: &str, message: &Message) -> Result<Message, Message> {
    if cmd == "remote_status" && message.str("host").is_none() {
        let list: Vec<Value> = attached().iter().map(|(name, status)| status_json(name, status)).collect();
        let mut reply = ok_reply();
        reply.insert("hosts".into(), json!(list));
        return Ok(reply);
    }
    let name = message.str("host").ok_or_else(|| error_reply("missing host"))?;
    let mut reply = ok_reply();
    match cmd {
        "remote_attach" => {
            attach(name).map_err(error_reply)?;
            reply.insert("status".into(), json!(status(name).map_or("connecting", |status| status.name())));
        }
        "remote_detach" => {
            if !detach(name) {
                return Err(error_reply(format!("{name} is not attached")));
            }
        }
        "remote_status" => {
            let status = status(name).ok_or_else(|| error_reply(format!("{name} is not attached")))?;
            if let Value::Object(fields) = status_json(name, &status) {
                reply.extend(fields);
            }
        }
        "remote_install" => install(name).map_err(error_reply)?,
        "remote_uninstall" => uninstall(name).map_err(error_reply)?,
        "remote_uninstalled" => {
            let (state, message) = match uninstall_state(name) {
                None => ("none", String::new()),
                Some(Uninstall::Running) => ("running", String::new()),
                Some(Uninstall::Done(text)) => ("done", text),
                Some(Uninstall::Failed(text)) => ("failed", text),
            };
            reply.insert("state".into(), json!(state));
            reply.insert("message".into(), json!(message));
        }
        _ => {
            let client = client(name).ok_or_else(|| error_reply(format!("{name} is not connected")))?;
            let entries = client.list_within(QUERY_TIMEOUT).map_err(|error| error_reply(list_error(name, &error)))?;
            let terminals: Vec<Value> = entries
                .into_iter()
                .map(|entry| {
                    json!({
                        "id": entry.id,
                        "pid": entry.pid,
                        "cwd": entry.cwd,
                        "alive": entry.alive,
                        "cols": entry.cols,
                        "rows": entry.rows,
                    })
                })
                .collect();
            reply.insert("terminals".into(), json!(terminals));
        }
    }
    Ok(reply)
}

/// The reply text for a failed remote query: a timeout says the host is not answering.
fn list_error(name: &str, error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::TimedOut => {
            format!("{name} did not answer within {} ms (the tunnel may be down)", QUERY_TIMEOUT.as_millis())
        }
        _ => format!("cannot list terminals on {name}: {error}"),
    }
}

fn status_json(name: &str, status: &Status) -> Value {
    json!({ "host": name, "status": status.name(), "reason": status.reason() })
}

/// How often a connected host's terminals are asked what runs in their foreground.
const FOREGROUND_POLL: Duration = Duration::from_millis(1500);

/// What runs in the foreground of one remote terminal, as its daemon said. The
/// pids belong to the remote machine: never signal or inspect them here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Foreground {
    /// The remote shell the terminal started.
    pub shell_pid: u32,
    pub pid: u32,
    pub name: String,
    pub cmd: String,
}

impl Foreground {
    /// Whether the terminal's own shell holds its foreground.
    pub fn at_shell(&self) -> bool {
        self.pid == self.shell_pid
    }
}

/// The foreground of every live terminal of a listing that reported one
/// (a daemon older than protocol 1.2 reports none).
pub fn foreground_map(entries: &[boo_server::proto::Entry]) -> HashMap<String, Foreground> {
    entries
        .iter()
        .filter(|entry| entry.alive && entry.fg_pid > 0)
        .map(|entry| {
            let foreground = Foreground {
                shell_pid: entry.pid,
                pid: entry.fg_pid,
                name: entry.fg_name.clone(),
                cmd: entry.fg_cmd.clone(),
            };
            (entry.id.clone(), foreground)
        })
        .collect()
}

type ForegroundCache = HashMap<String, HashMap<String, Foreground>>;

/// The latest foreground info per host and terminal id, filled by each connected host's poller.
fn foreground_cache() -> &'static Mutex<ForegroundCache> {
    static CACHE: OnceLock<Mutex<ForegroundCache>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

/// What last ran in the foreground of terminal `id` on `host`; `None` when the
/// host is down, the daemon does not say, or the terminal is gone.
pub fn foreground(host: &str, id: &str) -> Option<Foreground> {
    lock(foreground_cache()).get(host)?.get(id).cloned()
}

fn forget_foreground(host: &str) {
    lock(foreground_cache()).remove(host);
}

/// Lists the host's terminals every [`FOREGROUND_POLL`] into the cache until
/// the host stops or its connection ends.
fn poll_foreground(host: &Arc<Host>, client: DaemonClient) {
    let host = Arc::clone(host);
    let spawned = thread::Builder::new().name(format!("boo-remote-fg-{}", host.name)).spawn(move || {
        while !host.stopped() && client.is_alive() {
            if let Ok(entries) = client.list_within(Duration::from_secs(2)) {
                lock(foreground_cache()).insert(host.name.clone(), foreground_map(&entries));
            }
            let next = Instant::now() + FOREGROUND_POLL;
            while Instant::now() < next && !host.stopped() {
                thread::sleep(POLL);
            }
        }
        forget_foreground(&host.name);
    });
    drop(spawned);
}

/// The reconnect loop of one host, until it is detached.
fn manage(host: &Arc<Host>, run_dir: &Path) {
    let local = socket_for(run_dir, &host.name);
    let scratch = run_dir.join("remote");
    let mut attempt = 0u32;
    while !host.stopped() {
        if host.install.swap(false, Ordering::AcqRel) {
            if let Err(reason) = install::install(host, &scratch) {
                if host.stopped() {
                    return;
                }
                host.set(Status::Missing(format!("Install failed: {reason}")));
                wait_for_install(host);
                continue;
            }
            attempt = 0;
        }
        if host.uninstalling.load(Ordering::Acquire) {
            thread::sleep(POLL);
            continue;
        }
        host.set(Status::Connecting);
        let outcome = run_tunnel(host, &local);
        lock(&host.client).take();
        forget_foreground(&host.name);
        let _ = std::fs::remove_file(&local);
        if host.stopped() {
            return;
        }
        let (connected, reason) = match outcome {
            Tunnel::Missing => {
                host.set(Status::Missing(NOT_INSTALLED.to_string()));
                attempt = 0;
                wait_for_install(host);
                continue;
            }
            Tunnel::Ended { connected, reason } => (connected, reason),
        };
        if host.uninstalling.load(Ordering::Acquire) || host.install.load(Ordering::Acquire) {
            continue;
        }
        host.set(Status::Disconnected(reason));
        if connected {
            attempt = 0;
        }
        let deadline = Instant::now() + backoff(attempt);
        attempt = attempt.saturating_add(1);
        while Instant::now() < deadline && !host.stopped() && !host.install.load(Ordering::Acquire) {
            thread::sleep(POLL);
        }
    }
}

/// Waits until someone asks to install `boo-server` or the host is detached.
fn wait_for_install(host: &Host) {
    while !host.stopped() && !host.install.load(Ordering::Acquire) {
        thread::sleep(POLL);
    }
}

/// How one connection ended.
enum Tunnel {
    /// The host has no `boo-server`.
    Missing,
    /// Whether it got connected, and why it ended.
    Ended { connected: bool, reason: String },
}

/// One connection: learn the remote socket, open the tunnel, publish the
/// client and watch it.
fn run_tunnel(host: &Arc<Host>, local: &Path) -> Tunnel {
    let ended = |connected, reason| Tunnel::Ended { connected, reason };
    let remote = match ensure_remote(host) {
        Ok(path) => path,
        Err(Ensure::Missing) => return Tunnel::Missing,
        Err(Ensure::Failed(reason)) => return ended(false, reason),
    };
    if let Some(dir) = local.parent() {
        use std::os::unix::fs::DirBuilderExt;
        if let Err(error) = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir) {
            return ended(false, format!("cannot create {}: {error}", dir.display()));
        }
    }
    let _ = std::fs::remove_file(local);
    let mut command = boo_core::process::command("ssh");
    command
        .args(ssh_args(&host.name, Some((local, &remote)), TUNNEL_COMMAND))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return ended(false, format!("cannot run ssh: {error}")),
    };
    host.ssh_pid.store(i32::try_from(child.id()).unwrap_or(0), Ordering::Release);
    // Held until the tunnel ends: closing it is what stops the remote `cat`.
    let _stdin = child.stdin.take();
    let (connected, reason) = watch(host, &mut child, local);
    host.ssh_pid.store(0, Ordering::Release);
    let _ = child.kill();
    let _ = child.wait();
    ended(connected, reason)
}

fn watch(host: &Arc<Host>, child: &mut Child, local: &Path) -> (bool, String) {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let client = loop {
        if host.stopped() {
            return (false, "detached".to_string());
        }
        if let Ok(Some(status)) = child.try_wait() {
            return (false, format!("ssh exited ({status}) before the tunnel was up"));
        }
        if local.exists() {
            if let Ok(client) = DaemonClient::connect(local) {
                break client;
            }
        }
        if Instant::now() >= deadline {
            return (false, "timed out opening the tunnel".to_string());
        }
        thread::sleep(Duration::from_millis(150));
    };
    *lock(&host.client) = Some(client.clone());
    host.set(Status::Connected);
    flush_kills(&host.name, &client);
    poll_foreground(host, client.clone());
    loop {
        thread::sleep(POLL);
        if host.stopped() {
            return (true, "detached".to_string());
        }
        if let Ok(Some(status)) = child.try_wait() {
            return (true, format!("tunnel closed ({status})"));
        }
        if !client.is_alive() {
            return (true, "connection to boo-server lost".to_string());
        }
    }
}

/// Why `boo-server --ensure` gave no socket.
enum Ensure {
    /// The host's shell did not find `boo-server` (exit 127).
    Missing,
    Failed(String),
}

/// Runs `boo-server --ensure` on the host and returns the socket it serves.
fn ensure_remote(host: &Host) -> Result<String, Ensure> {
    let output = run_ssh(host, ENSURE, None, ENSURE_TIMEOUT).map_err(Ensure::Failed)?;
    if output.status.success() {
        return parse_socket_line(&output.out)
            .ok_or_else(|| Ensure::Failed(format!("unexpected reply from boo-server: {}", output.out.trim())));
    }
    if output.status.code() == Some(127) {
        return Err(Ensure::Missing);
    }
    Err(Ensure::Failed(format!("ssh failed ({}): {}", output.status, output.detail())))
}

/// What a finished ssh command left.
struct Output {
    status: ExitStatus,
    out: String,
    err: String,
}

impl Output {
    /// The last line it printed to stderr, else to stdout, for an error message.
    fn detail(&self) -> String {
        let last = |text: &str| text.lines().map(str::trim).rfind(|line| !line.is_empty()).map(str::to_string);
        last(&self.err).or_else(|| last(&self.out)).unwrap_or_else(|| "no details".to_string())
    }
}

/// Runs `command` on the host over ssh with `input` on its stdin, and waits
/// for it. Fails when ssh cannot start, the host is detached, or `timeout`
/// passes; the child's pid sits in `ssh_pid` meanwhile, so detaching kills it.
fn run_ssh(host: &Host, command: &str, input: Option<Vec<u8>>, timeout: Duration) -> Result<Output, String> {
    let mut child = boo_core::process::command("ssh")
        .args(ssh_args(&host.name, None, command))
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run ssh: {error}"))?;
    host.ssh_pid.store(i32::try_from(child.id()).unwrap_or(0), Ordering::Release);
    if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
        // Closing stdin at the end is what tells the remote `cat` the copy is complete.
        thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut text);
            }
            String::from_utf8_lossy(&text).into_owned()
        })
    };
    let out = read(child.stdout.take().map(|pipe| Box::new(pipe) as Box<dyn Read + Send>));
    let err = read(child.stderr.take().map(|pipe| Box::new(pipe) as Box<dyn Read + Send>));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {}
            Err(error) => break Err(format!("ssh failed: {error}")),
        }
        if host.stopped() || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break Err(if host.stopped() { "detached".to_string() } else { "timed out reaching the host".to_string() });
        }
        thread::sleep(Duration::from_millis(100));
    };
    host.ssh_pid.store(0, Ordering::Release);
    let status = status?;
    Ok(Output { status, out: out.join().unwrap_or_default(), err: err.join().unwrap_or_default() })
}

pub mod install;

#[cfg(test)]
mod tests;
