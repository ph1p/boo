//! The app's side: one connection to the daemon shared by all terminals.

use std::collections::HashMap;
use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::proto::{read_msg, write_input, write_msg, Entry, Info, Msg, SpawnReq, BUILD, MAJOR, MINOR};

/// How long a request waits for the daemon's answer.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// Events a subscribed terminal may have pending. A consumer further behind
/// makes the connection's reader wait, which in turn lets the daemon resync
/// this client instead of queueing without bound.
const SUB_QUEUE: usize = 1024;

/// What a subscribed terminal delivers, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Output(Vec<u8>),
    Exited {
        code: u32,
        signal: Option<String>,
    },
    /// The daemon went away; nothing more arrives.
    Disconnected,
}

type Subs = Arc<Mutex<HashMap<String, SyncSender<Event>>>>;
type Replays = Arc<Mutex<HashMap<String, Sender<Result<Replay, String>>>>>;

/// What an attach finds: the terminal's recent output and how it runs.
#[derive(Debug)]
pub struct Replay {
    pub bytes: Vec<u8>,
    pub pid: u32,
    /// The size the output was written at, before the attach resized it.
    pub cols: u16,
    pub rows: u16,
    pub alive: bool,
}

struct Inner {
    writer: Mutex<UnixStream>,
    subs: Subs,
    /// Attaches waiting for their replay.
    replays: Replays,
    /// Replies to requests; held for the whole request so answers cannot mix.
    replies: Mutex<Receiver<Msg>>,
    alive: AtomicBool,
}

/// A connection to the daemon. Cheap to clone; all clones share it.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
    /// The daemon's build, empty when it is too old to say.
    build: Arc<str>,
    /// The daemon's protocol minor.
    minor: u16,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Client {
    /// Connects to the daemon on `socket` and shakes hands.
    pub fn connect(socket: &Path) -> io::Result<Client> {
        let stream = UnixStream::connect(socket)?;
        let mut writer = stream.try_clone()?;
        let mut reader = stream;
        reader.set_read_timeout(Some(REPLY_TIMEOUT))?;
        write_msg(&mut writer, &Msg::Hello { major: MAJOR, minor: MINOR })?;
        let (build, minor) = match read_msg(&mut reader)? {
            Some(Msg::HelloOk { major, minor, build, .. }) if major == MAJOR => (build, minor),
            Some(Msg::Error { message, .. }) => return Err(io::Error::other(message)),
            _ => return Err(io::Error::other("bad handshake")),
        };
        reader.set_read_timeout(None)?;

        let subs: Subs = Arc::new(Mutex::new(HashMap::new()));
        let replays: Replays = Arc::new(Mutex::new(HashMap::new()));
        let (reply_tx, reply_rx) = mpsc::channel();
        let inner = Arc::new(Inner {
            writer: Mutex::new(writer),
            subs: Arc::clone(&subs),
            replays: Arc::clone(&replays),
            replies: Mutex::new(reply_rx),
            alive: AtomicBool::new(true),
        });
        let state = Arc::clone(&inner);
        thread::Builder::new().name("server-client".into()).spawn(move || {
            while let Ok(Some(msg)) = read_msg(&mut reader) {
                route(&subs, &replays, &reply_tx, msg);
            }
            state.alive.store(false, Ordering::Release);
            lock(&replays).clear();
            for (_, tx) in lock(&subs).drain() {
                // A full queue is not waited for: dropping the sender ends the feed too.
                let _ = tx.try_send(Event::Disconnected);
            }
            // Unblock a request waiting for an answer that will not come.
            drop(reply_tx);
        })?;
        Ok(Client { inner, build: build.into(), minor })
    }

    /// The build of the daemon; empty from a daemon older than protocol 1.3.
    pub fn daemon_build(&self) -> &str {
        &self.build
    }

    /// The daemon runs the same build as this code.
    pub fn is_current(&self) -> bool {
        &*self.build == BUILD
    }

    pub fn is_alive(&self) -> bool {
        self.inner.alive.load(Ordering::Acquire)
    }

    fn send(&self, msg: &Msg) -> io::Result<()> {
        self.send_with(|writer| write_msg(writer, msg))
    }

    fn send_with(&self, write: impl FnOnce(&mut UnixStream) -> io::Result<()>) -> io::Result<()> {
        if !self.is_alive() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let mut writer = lock(&self.inner.writer);
        write(&mut writer).and_then(|()| writer.flush())
    }

    /// Sends `msg` and returns the first reply `pick` accepts. A reply it
    /// refuses is a late answer to an earlier request that timed out: taking
    /// it would hand one request another's answer.
    fn request<T>(&self, msg: &Msg, timeout: Duration, pick: impl Fn(Msg) -> Option<T>) -> io::Result<T> {
        let replies = lock(&self.inner.replies);
        while replies.try_recv().is_ok() {}
        self.send(msg)?;
        let deadline = Instant::now() + timeout;
        loop {
            match replies.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Msg::Error { message, .. }) => return Err(io::Error::other(message)),
                Ok(reply) => {
                    if let Some(value) = pick(reply) {
                        return Ok(value);
                    }
                }
                Err(RecvTimeoutError::Timeout) => return Err(io::ErrorKind::TimedOut.into()),
                Err(RecvTimeoutError::Disconnected) => return Err(io::ErrorKind::BrokenPipe.into()),
            }
        }
    }

    /// Starts a terminal; returns the child's pid.
    pub fn spawn(&self, req: &SpawnReq) -> io::Result<u32> {
        self.request(&Msg::Spawn(req.clone()), REPLY_TIMEOUT, |reply| match reply {
            Msg::Spawned { id, pid } if id == req.id => Some(pid),
            _ => None,
        })
    }

    /// Subscribes to terminal `id` (resizing it to `cols` x `rows` first when
    /// both are non-zero). Returns the replay of its recent output and the
    /// live events after it.
    pub fn attach(&self, id: &str, cols: u16, rows: u16) -> io::Result<(Replay, Receiver<Event>)> {
        // A daemon older than protocol 1.4 tells how the terminal runs only in its listing,
        // which must come before the attach resizes it.
        let listed = if self.minor < 4 {
            let entry = self.list()?.into_iter().find(|entry| entry.id == id);
            Some(entry.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such terminal"))?)
        } else {
            None
        };
        let (tx, rx) = mpsc::sync_channel(SUB_QUEUE);
        let (first_tx, first_rx) = mpsc::channel();
        // The replay is routed on its own, so the subscriber sees only live events.
        lock(&self.inner.subs).insert(id.to_string(), tx);
        lock(&self.inner.replays).insert(id.to_string(), first_tx);
        let sent = self.send(&Msg::Attach { id: id.to_string(), cols, rows });
        let first = sent.and_then(|()| match first_rx.recv_timeout(REPLY_TIMEOUT) {
            Ok(Ok(replay)) => Ok(replay),
            Ok(Err(message)) => Err(io::Error::other(message)),
            Err(_) => Err(io::ErrorKind::TimedOut.into()),
        });
        lock(&self.inner.replays).remove(id);
        match first {
            Ok(mut replay) => {
                if let Some(entry) = listed {
                    (replay.pid, replay.cols, replay.rows, replay.alive) =
                        (entry.pid, entry.cols, entry.rows, entry.alive);
                }
                Ok((replay, rx))
            }
            Err(e) => {
                lock(&self.inner.subs).remove(id);
                Err(e)
            }
        }
    }

    /// Stops the events of `id`; the terminal keeps running.
    pub fn detach(&self, id: &str) {
        lock(&self.inner.subs).remove(id);
        let _ = self.send(&Msg::Detach { id: id.to_string() });
    }

    pub fn input(&self, id: &str, bytes: &[u8]) -> io::Result<()> {
        self.send_with(|writer| write_input(writer, id, bytes))
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> io::Result<()> {
        self.send(&Msg::Resize { id: id.to_string(), cols, rows })
    }

    /// Signals the terminal's program (0 means SIGHUP) and has the daemon
    /// forget the terminal once it exits.
    pub fn kill(&self, id: &str, signal: i32) -> io::Result<()> {
        self.send(&Msg::Kill { id: id.to_string(), signal })
    }

    pub fn list(&self) -> io::Result<Vec<Entry>> {
        self.list_within(REPLY_TIMEOUT)
    }

    /// [`Client::list`] that gives up after `timeout`: for callers on a path a person waits on.
    pub fn list_within(&self, timeout: Duration) -> io::Result<Vec<Entry>> {
        self.request(&Msg::List, timeout, |reply| match reply {
            Msg::Listing(entries) => Some(entries),
            _ => None,
        })
    }

    /// Foreground process, its directory and the echo flag of terminal `id`.
    pub fn query(&self, id: &str) -> io::Result<Info> {
        self.request(&Msg::Query { id: id.to_string() }, Duration::from_secs(1), |reply| match reply {
            Msg::Info(info) if info.id == id => Some(info),
            _ => None,
        })
    }

    pub fn ping(&self) -> io::Result<()> {
        self.request(&Msg::Ping, REPLY_TIMEOUT, |reply| matches!(reply, Msg::Pong).then_some(()))
    }

    /// Ends the daemon and every terminal.
    pub fn shutdown(&self) -> io::Result<()> {
        self.send(&Msg::Shutdown)
    }
}

fn route(subs: &Subs, replays: &Replays, replies: &Sender<Msg>, msg: Msg) {
    match msg {
        Msg::Replay { id, bytes, pid, cols, rows, alive } => {
            if let Some(tx) = lock(replays).remove(&id) {
                let _ = tx.send(Ok(Replay { bytes, pid, cols, rows, alive }));
            }
        }
        // The sender is cloned out so a full queue blocks only this reader, never the subscriptions lock.
        Msg::Output { id, bytes } => {
            let tx = lock(subs).get(&id).cloned();
            if let Some(tx) = tx {
                let _ = tx.send(Event::Output(bytes));
            }
        }
        Msg::Exited { id, code, signal } => {
            let tx = lock(subs).get(&id).cloned();
            if let Some(tx) = tx {
                let _ = tx.send(Event::Exited { code, signal });
            }
        }
        Msg::Error { id: Some(id), message } => {
            // An attach that failed answers through its slot; any other error is a reply.
            if let Some(tx) = lock(replays).remove(&id) {
                let _ = tx.send(Err(message));
            } else {
                let _ = replies.send(Msg::Error { id: Some(id), message });
            }
        }
        other => {
            let _ = replies.send(other);
        }
    }
}

/// Ends `client`'s daemon, from another build, when it runs no terminal, and
/// waits up to `wait` for its socket to close. A daemon with live terminals
/// stays, since ending it would end them; a later start replaces it once they
/// are gone.
fn retire(client: &Client, socket: &Path, wait: Duration) -> bool {
    let build = match client.daemon_build() {
        "" => "an older build",
        build => build,
    };
    match client.list() {
        Ok(entries) if entries.iter().all(|entry| !entry.alive) => {}
        Ok(_) => {
            eprintln!(
                "boo-server: the server on {} runs {build}, not {BUILD}; it stays while its terminals run",
                socket.display()
            );
            return false;
        }
        Err(_) => return false,
    }
    if client.shutdown().is_err() {
        return false;
    }
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        if UnixStream::connect(socket).is_err() {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }
    false
}

/// Connects to the daemon on `socket`, starting `daemon_exe` first when none
/// answers. The daemon is detached into its own session so it outlives the
/// caller; waits up to `wait` for the socket.
pub fn connect_or_start(socket: &Path, daemon_exe: &Path, wait: Duration) -> io::Result<Client> {
    connect_or_start_idle(socket, daemon_exe, wait, None)
}

/// [`connect_or_start`] with the daemon's idle timeout set to `idle` (when given):
/// how long it lives with no terminal and no client.
#[allow(clippy::disallowed_methods)] // Unix only: no console windows there.
pub fn connect_or_start_idle(
    socket: &Path,
    daemon_exe: &Path,
    wait: Duration,
    idle: Option<Duration>,
) -> io::Result<Client> {
    if let Ok(client) = Client::connect(socket) {
        if client.is_current() || !retire(&client, socket, wait) {
            return Ok(client);
        }
    }
    let mut cmd = Command::new(daemon_exe);
    cmd.arg("--socket").arg(socket);
    if let Some(idle) = idle {
        cmd.arg("--idle").arg(idle.as_secs().to_string());
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and runs in the forked child only.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + wait;
    let mut last = io::Error::from(io::ErrorKind::TimedOut);
    while Instant::now() < deadline {
        match Client::connect(socket) {
            Ok(client) => {
                // Reap the launcher if it already left (a second daemon loses the bind race and exits).
                let _ = child.try_wait();
                return Ok(client);
            }
            Err(e) => last = e,
        }
        if let Ok(Some(status)) = child.try_wait() {
            // It exited: either another daemon won the race (connect then works) or it failed.
            if let Ok(client) = Client::connect(socket) {
                return Ok(client);
            }
            return Err(io::Error::other(format!("boo-server exited early: {status}")));
        }
        thread::sleep(Duration::from_millis(25));
    }
    Err(last)
}
