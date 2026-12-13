//! The daemon: owns PTYs, keeps the tail of each one's output for replay and
//! serves any number of attached clients over a unix socket.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::CommandBuilder;

use crate::proto::{read_msg, write_msg, write_output, Entry, Info, Msg, SpawnReq, MAJOR, MINOR};
use crate::spawn::{echo_of, pty_size, SharedMaster};

/// How long a dead terminal nobody is attached to stays listed.
const DEAD_KEEP: Duration = Duration::from_secs(600);
/// Grace between a polite kill signal and SIGKILL.
const KILL_ESCALATE: Duration = Duration::from_secs(3);
/// How often the sweep and the idle check run.
const TICK: Duration = Duration::from_millis(500);
/// Live output bytes a client may have queued. A client further behind loses
/// its queued output and gets a fresh replay instead (see [`Sink`]).
const QUEUE_BUDGET: usize = 8 << 20;
/// Resets the emulator of a client about to get a replay on top of its screen.
const RESET: &[u8] = b"\x1bc";

pub struct Config {
    pub socket: PathBuf,
    /// The daemon exits after this long with no live terminal and no client.
    pub idle_exit: Duration,
    /// Output bytes kept per terminal for replay.
    pub ring_bytes: usize,
}

impl Config {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self { socket: socket.into(), idle_exit: Duration::from_secs(10), ring_bytes: 4 << 20 }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Shared {
    socket: PathBuf,
    terms: Mutex<HashMap<String, Arc<Term>>>,
    clients: AtomicUsize,
    next_client: AtomicU64,
    shutdown: AtomicBool,
    ring_bytes: usize,
}

impl Shared {
    /// Ends the accept loop: flags it and connects once to wake the blocked `accept`.
    fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = UnixStream::connect(&self.socket);
    }
}

/// What a connection's writer thread sends.
enum Item {
    Msg(Msg),
    /// Live output, shared by every client attached to the terminal.
    Output(Arc<Term>, Arc<[u8]>),
}

#[derive(Default)]
struct SinkState {
    queue: VecDeque<Item>,
    /// Bytes of [`Item::Output`] in `queue`.
    bytes: usize,
    /// Terminals whose output was dropped for this client: it gets a replay
    /// from the ring, and no live output of theirs until then.
    lagged: Vec<Arc<Term>>,
    closed: bool,
}

/// The bounded outgoing queue of one client connection. A client that does
/// not keep up never grows it past [`QUEUE_BUDGET`]: its queued output is
/// dropped and the terminals concerned are resynced from their rings.
struct Sink {
    state: Mutex<SinkState>,
    ready: Condvar,
}

enum Work {
    Item(Item),
    Resync(Arc<Term>),
}

impl Sink {
    fn new() -> Arc<Sink> {
        Arc::new(Sink { state: Mutex::new(SinkState::default()), ready: Condvar::new() })
    }

    /// Queues a control message (replies are small and answer requests, so they are not bounded).
    /// False once the connection is closed.
    fn send(&self, msg: Msg) -> bool {
        let mut st = lock(&self.state);
        if st.closed {
            return false;
        }
        st.queue.push_back(Item::Msg(msg));
        self.ready.notify_one();
        true
    }

    /// Queues live output of `term`. False once the connection is closed.
    /// Called with the terminal's lock held, so a resync stays in order.
    fn output(&self, term: &Arc<Term>, bytes: &Arc<[u8]>) -> bool {
        let mut guard = lock(&self.state);
        let st = &mut *guard;
        if st.closed {
            return false;
        }
        let is_lagged = |st: &SinkState, t: &Arc<Term>| st.lagged.iter().any(|l| Arc::ptr_eq(l, t));
        if is_lagged(st, term) {
            // The replay it waits for is built from the ring, which has these bytes.
            return true;
        }
        if st.bytes + bytes.len() > QUEUE_BUDGET {
            let lagged = &mut st.lagged;
            st.queue.retain(|item| match item {
                Item::Output(t, _) => {
                    if !lagged.iter().any(|l| Arc::ptr_eq(l, t)) {
                        lagged.push(Arc::clone(t));
                    }
                    false
                }
                Item::Msg(_) => true,
            });
            st.bytes = 0;
            if !is_lagged(st, term) {
                st.lagged.push(Arc::clone(term));
            }
        } else {
            st.bytes += bytes.len();
            st.queue.push_back(Item::Output(Arc::clone(term), Arc::clone(bytes)));
        }
        self.ready.notify_one();
        true
    }

    /// Drops a pending resync of `term` (the client detached from it).
    fn forget(&self, term: &Arc<Term>) {
        lock(&self.state).lagged.retain(|l| !Arc::ptr_eq(l, term));
    }

    fn close(&self) {
        let mut st = lock(&self.state);
        st.closed = true;
        st.queue.clear();
        st.lagged.clear();
        st.bytes = 0;
        self.ready.notify_all();
    }

    /// Blocks for the next thing to write; resyncs go first. `None` once closed.
    fn next(&self) -> Option<Work> {
        let mut st = lock(&self.state);
        loop {
            if st.closed {
                return None;
            }
            if let Some(term) = st.lagged.first() {
                return Some(Work::Resync(Arc::clone(term)));
            }
            if let Some(item) = st.queue.pop_front() {
                if let Item::Output(_, bytes) = &item {
                    st.bytes -= bytes.len();
                }
                return Some(Work::Item(item));
            }
            st = self.ready.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// The fresh start for a lagged terminal: an emulator reset and the ring.
    /// Taking the terminal's lock before the queue's matches [`Term::output`].
    fn resync(&self, term: &Arc<Term>) -> Msg {
        let inner = lock(&term.inner);
        let mut bytes = RESET.to_vec();
        bytes.extend(Term::replay(&inner));
        lock(&self.state).lagged.retain(|l| !Arc::ptr_eq(l, term));
        Msg::Output { id: term.id.clone(), bytes }
    }
}

struct Term {
    id: String,
    pid: u32,
    cwd: Option<String>,
    master: SharedMaster,
    writer: Mutex<Box<dyn Write + Send>>,
    inner: Mutex<Inner>,
}

struct Inner {
    ring: VecDeque<u8>,
    ring_cap: usize,
    /// The ring dropped its oldest bytes: its start may be mid-escape.
    wrapped: bool,
    attached: Vec<(u64, Arc<Sink>)>,
    cols: u16,
    rows: u16,
    exit: Option<(u32, Option<String>)>,
    exited_at: Option<Instant>,
    /// Kill was asked: drop the terminal when it exits.
    closing: bool,
}

impl Term {
    fn output(self: &Arc<Self>, bytes: &[u8]) {
        let mut inner = lock(&self.inner);
        inner.ring.extend(bytes);
        let over = inner.ring.len().saturating_sub(inner.ring_cap);
        if over > 0 {
            inner.ring.drain(..over);
            inner.wrapped = true;
        }
        if !inner.attached.is_empty() {
            // One copy, then a refcount bump per attached client.
            let bytes: Arc<[u8]> = Arc::from(bytes);
            inner.attached.retain(|(_, sink)| sink.output(self, &bytes));
        }
    }

    /// The ring as a replay. Once the ring has wrapped, its start may lie
    /// inside an escape sequence or a UTF-8 character, so it starts after the
    /// first line break and opens with an SGR reset.
    fn replay(inner: &Inner) -> Vec<u8> {
        safe_replay(&inner.ring, inner.wrapped)
    }

    fn finish(&self, shared: &Weak<Shared>, code: u32, signal: Option<String>) {
        let mut inner = lock(&self.inner);
        inner.exit = Some((code, signal.clone()));
        inner.exited_at = Some(Instant::now());
        let msg = Msg::Exited { id: self.id.clone(), code, signal };
        inner.attached.retain(|(_, sink)| sink.send(msg.clone()));
        let closing = inner.closing;
        drop(inner);
        if closing {
            if let Some(shared) = shared.upgrade() {
                lock(&shared.terms).remove(&self.id);
            }
        }
    }

    fn alive(&self) -> bool {
        lock(&self.inner).exit.is_none()
    }

    fn signal(&self, signal: i32) {
        let pid = self.pid as libc::pid_t;
        // SAFETY: plain kill(2) calls on a pid we spawned; errors are ignored.
        unsafe {
            libc::kill(pid, signal);
            // The shell leads its own session; this reaches what it started.
            libc::kill(-pid, signal);
        }
    }

    fn entry(&self) -> Entry {
        let (fg_pid, desc) = self.foreground();
        let inner = lock(&self.inner);
        Entry {
            id: self.id.clone(),
            pid: self.pid,
            cwd: self.cwd.clone(),
            alive: inner.exit.is_none(),
            cols: inner.cols,
            rows: inner.rows,
            exit_code: inner.exit.as_ref().map(|(code, _)| *code),
            clients: u16::try_from(inner.attached.len()).unwrap_or(u16::MAX - 1),
            fg_pid: u32::try_from(fg_pid).unwrap_or(0),
            fg_name: desc.name,
            fg_cmd: desc.cmd,
        }
    }

    /// The foreground group leader of a live terminal and what it runs; (0, empty) when unknown.
    fn foreground(&self) -> (i32, crate::fgproc::ProcDesc) {
        if lock(&self.inner).exit.is_some() {
            return (0, Default::default());
        }
        let leader =
            lock(&self.master).as_ref().and_then(|master| master.process_group_leader()).filter(|pid| *pid > 0);
        match leader {
            Some(pid) => (pid, crate::fgproc::describe(pid).unwrap_or_default()),
            None => (0, Default::default()),
        }
    }

    fn info(&self) -> Info {
        let (fg, echo) = match lock(&self.master).as_ref() {
            Some(master) => (
                master.process_group_leader().filter(|pid| *pid > 0),
                master.as_raw_fd().and_then(echo_of).map_or(2, u8::from),
            ),
            None => (None, 2),
        };
        let cwd = fg.and_then(process_cwd).or_else(|| process_cwd(self.pid as i32));
        Info { id: self.id.clone(), fg_pid: fg.unwrap_or(0), cwd, echo }
    }
}

#[cfg(target_os = "linux")]
pub fn process_cwd(pid: i32) -> Option<String> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok().map(|p| p.to_string_lossy().into_owned())
}

#[cfg(target_os = "macos")]
pub fn process_cwd(pid: i32) -> Option<String> {
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: `info` is a writable proc_vnodepathinfo of `size` bytes.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut info as *mut libc::proc_vnodepathinfo).cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: the kernel NUL-terminates the path.
    let path = unsafe { std::ffi::CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast::<libc::c_char>()) };
    Some(path.to_string_lossy().into_owned()).filter(|p| !p.is_empty())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn process_cwd(_pid: i32) -> Option<String> {
    None
}

fn other(err: impl std::fmt::Display) -> io::Error {
    io::Error::other(err.to_string())
}

fn spawn_term(shared: &Arc<Shared>, req: &SpawnReq) -> io::Result<Arc<Term>> {
    if req.program.is_empty() {
        return Err(other("no program"));
    }
    let mut cmd = CommandBuilder::new(&req.program);
    cmd.args(&req.args);
    let (spawned, pending) = crate::spawn::open(cmd, req.cwd.as_deref(), &req.env, req.cols, req.rows)?;
    let term = Arc::new(Term {
        id: req.id.clone(),
        pid: spawned.pid.unwrap_or(0),
        cwd: req.cwd.clone(),
        master: spawned.master,
        writer: Mutex::new(spawned.writer),
        inner: Mutex::new(Inner {
            ring: VecDeque::new(),
            ring_cap: shared.ring_bytes,
            wrapped: false,
            attached: Vec::new(),
            cols: spawned.size.cols,
            rows: spawned.size.rows,
            exit: None,
            exited_at: None,
            closing: false,
        }),
    });
    let reader = Arc::clone(&term);
    let waiter = Arc::clone(&term);
    let weak = Arc::downgrade(shared);
    pending.start(
        move |bytes| {
            reader.output(bytes);
            true
        },
        move |code, signal| waiter.finish(&weak, code, signal),
    )?;
    Ok(term)
}

/// A bound daemon socket, ready to [`run`](Server::run).
pub struct Server {
    listener: UnixListener,
    config: Config,
    shared: Arc<Shared>,
}

impl Server {
    /// Binds the socket (0600). Fails with `AddrInUse` when a daemon already
    /// answers on it; a stale socket file is replaced.
    pub fn bind(config: Config) -> io::Result<Server> {
        if let Some(dir) = config.socket.parent() {
            if !dir.exists() {
                std::fs::create_dir_all(dir)?;
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            }
        }
        if config.socket.exists() {
            if UnixStream::connect(&config.socket).is_ok() {
                return Err(io::Error::new(io::ErrorKind::AddrInUse, "boo-ptyd already running"));
            }
            std::fs::remove_file(&config.socket)?;
        }
        let listener = bind_private(&config.socket)?;
        let shared = Arc::new(Shared {
            socket: config.socket.clone(),
            terms: Mutex::new(HashMap::new()),
            clients: AtomicUsize::new(0),
            next_client: AtomicU64::new(1),
            shutdown: AtomicBool::new(false),
            ring_bytes: config.ring_bytes.max(1024),
        });
        Ok(Server { listener, config, shared })
    }

    /// Serves until [`Msg::Shutdown`] or the idle timeout; removes the socket.
    ///
    /// The calling thread blocks in `accept`; a timer thread runs the sweep
    /// and the idle check, and wakes `accept` when the daemon has to stop.
    pub fn run(self) -> io::Result<()> {
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let timer = {
            let shared = Arc::clone(&self.shared);
            let idle_exit = self.config.idle_exit;
            thread::Builder::new().name("ptyd-timer".into()).spawn(move || {
                let mut idle_since: Option<Instant> = None;
                // A message or a dropped sender means: stop.
                while let Err(mpsc::RecvTimeoutError::Timeout) = stop_rx.recv_timeout(TICK) {
                    sweep(&shared);
                    let busy =
                        shared.clients.load(Ordering::Acquire) > 0 || lock(&shared.terms).values().any(|t| t.alive());
                    if busy {
                        idle_since = None;
                    } else if idle_since.get_or_insert_with(Instant::now).elapsed() >= idle_exit {
                        shared.request_shutdown();
                        break;
                    }
                }
            })?
        };
        // SAFETY: getuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        while !self.shared.shutdown.load(Ordering::Acquire) {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if self.shared.shutdown.load(Ordering::Acquire) || peer_uid(&stream) != Some(me) {
                        continue;
                    }
                    // BSD-derived systems hand out sockets inheriting O_NONBLOCK.
                    let _ = stream.set_nonblocking(false);
                    self.shared.clients.fetch_add(1, Ordering::AcqRel);
                    let shared = Arc::clone(&self.shared);
                    let spawned = thread::Builder::new().name("ptyd-conn".into()).spawn({
                        let shared = Arc::clone(&shared);
                        move || {
                            let _ = serve_conn(&shared, stream);
                            shared.clients.fetch_sub(1, Ordering::AcqRel);
                        }
                    });
                    if spawned.is_err() {
                        shared.clients.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => thread::sleep(Duration::from_millis(200)),
            }
        }
        drop(stop_tx);
        let _ = timer.join();
        let _ = std::fs::remove_file(&self.config.socket);
        Ok(())
    }
}

/// Forgets dead terminals nobody looks at.
fn sweep(shared: &Shared) {
    lock(&shared.terms).retain(|_, term| {
        let inner = lock(&term.inner);
        let stale = inner.exited_at.is_some_and(|at| at.elapsed() > DEAD_KEEP);
        !(stale && inner.attached.is_empty())
    });
}

#[cfg(target_os = "linux")]
fn peer_uid(stream: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` describe a writable ucred.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    (rc == 0).then_some(cred.uid)
}

#[cfg(target_os = "macos")]
fn peer_uid(stream: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both out-pointers are valid.
    (unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } == 0).then_some(uid)
}

/// Other unixes: the 0600 socket mode is the check.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn peer_uid(_stream: &UnixStream) -> Option<u32> {
    Some(unsafe { libc::geteuid() })
}

fn serve_conn(shared: &Arc<Shared>, stream: UnixStream) -> io::Result<()> {
    let mut reader = stream.try_clone()?;
    let mut out = stream.try_clone()?;
    let peer_minor = match read_msg(&mut reader)? {
        Some(Msg::Hello { major, minor }) if major == MAJOR => minor,
        Some(Msg::Hello { major, .. }) => {
            let message = format!("protocol major {major} not supported (server speaks {MAJOR})");
            return write_msg(&mut out, &Msg::Error { id: None, message });
        }
        _ => return Ok(()),
    };
    write_msg(&mut out, &Msg::HelloOk { major: MAJOR, minor: MINOR, pid: std::process::id() })?;

    let sink = Sink::new();
    let writer = Arc::clone(&sink);
    thread::Builder::new().name("ptyd-write".into()).spawn(move || {
        while let Some(work) = writer.next() {
            let written = match work {
                Work::Item(Item::Msg(msg)) => out.write_all(&msg.encode_for(peer_minor)),
                Work::Item(Item::Output(term, bytes)) => write_output(&mut out, &term.id, &bytes),
                Work::Resync(term) => write_msg(&mut out, &writer.resync(&term)),
            };
            if written.is_err() {
                break;
            }
        }
        writer.close();
        let _ = out.shutdown(std::net::Shutdown::Both);
    })?;

    let client = shared.next_client.fetch_add(1, Ordering::AcqRel);
    let mut attached: Vec<Arc<Term>> = Vec::new();
    let result = loop {
        match read_msg(&mut reader) {
            Ok(Some(msg)) => handle(shared, client, &sink, &mut attached, msg),
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    for term in &attached {
        lock(&term.inner).attached.retain(|(id, _)| *id != client);
    }
    sink.close();
    let _ = stream.shutdown(std::net::Shutdown::Both);
    result
}

fn find(shared: &Shared, id: &str) -> Option<Arc<Term>> {
    lock(&shared.terms).get(id).cloned()
}

fn handle(shared: &Arc<Shared>, client: u64, sink: &Arc<Sink>, attached: &mut Vec<Arc<Term>>, msg: Msg) {
    let reply = |msg: Msg| {
        sink.send(msg);
    };
    let missing = |id: &str| Msg::Error { id: Some(id.to_string()), message: "no such terminal".into() };
    match msg {
        Msg::Spawn(req) => {
            if find(shared, &req.id).is_some_and(|t| t.alive()) {
                return reply(Msg::Error { id: Some(req.id), message: "terminal exists".into() });
            }
            match spawn_term(shared, &req) {
                Ok(term) => {
                    let pid = term.pid;
                    lock(&shared.terms).insert(req.id.clone(), term);
                    reply(Msg::Spawned { id: req.id, pid });
                }
                Err(e) => reply(Msg::Error { id: Some(req.id), message: e.to_string() }),
            }
        }
        Msg::Attach { id, cols, rows } => {
            let Some(term) = find(shared, &id) else { return reply(missing(&id)) };
            if cols > 0 && rows > 0 {
                resize(&term, cols, rows);
            }
            // Replay and registration under one lock: no output is lost or doubled.
            let mut inner = lock(&term.inner);
            inner.attached.retain(|(c, _)| *c != client);
            reply(Msg::Replay { id: id.clone(), bytes: Term::replay(&inner) });
            match &inner.exit {
                Some((code, signal)) => reply(Msg::Exited { id: id.clone(), code: *code, signal: signal.clone() }),
                None => inner.attached.push((client, Arc::clone(sink))),
            }
            drop(inner);
            if !attached.iter().any(|t| t.id == id) {
                attached.push(term);
            }
        }
        Msg::Input { id, bytes } => {
            if let Some(term) = find(shared, &id) {
                let mut writer = lock(&term.writer);
                let _ = writer.write_all(&bytes).and_then(|()| writer.flush());
            }
        }
        Msg::Resize { id, cols, rows } => {
            if let Some(term) = find(shared, &id) {
                resize(&term, cols, rows);
            }
        }
        Msg::Kill { id, signal } => {
            let Some(term) = find(shared, &id) else { return };
            let signal = if signal <= 0 { libc::SIGHUP } else { signal };
            lock(&term.inner).closing = true;
            if !term.alive() {
                lock(&shared.terms).remove(&id);
                return;
            }
            term.signal(signal);
            if signal == libc::SIGHUP || signal == libc::SIGTERM {
                // A program that ignores the polite signal must not linger unseen.
                thread::spawn(move || {
                    thread::sleep(KILL_ESCALATE);
                    if term.alive() {
                        term.signal(libc::SIGKILL);
                    }
                });
            }
        }
        Msg::Detach { id } => {
            if let Some(term) = find(shared, &id) {
                lock(&term.inner).attached.retain(|(c, _)| *c != client);
                sink.forget(&term);
            }
            attached.retain(|t| t.id != id);
        }
        Msg::List => {
            let mut entries: Vec<Entry> = lock(&shared.terms).values().map(|t| t.entry()).collect();
            entries.sort_by(|a, b| a.id.cmp(&b.id));
            reply(Msg::Listing(entries));
        }
        Msg::Query { id } => match find(shared, &id) {
            Some(term) => reply(Msg::Info(term.info())),
            None => reply(missing(&id)),
        },
        Msg::Ping => reply(Msg::Pong),
        Msg::Shutdown => {
            for term in lock(&shared.terms).values() {
                if term.alive() {
                    term.signal(libc::SIGKILL);
                }
            }
            shared.request_shutdown();
        }
        Msg::Hello { .. } => {}
        // Daemon-to-client messages from a client are a protocol error.
        _ => reply(Msg::Error { id: None, message: "unexpected message".into() }),
    }
}

fn resize(term: &Term, cols: u16, rows: u16) {
    let size = pty_size(cols, rows);
    let resized = lock(&term.master).as_ref().is_some_and(|master| master.resize(size).is_ok());
    if resized {
        let mut inner = lock(&term.inner);
        inner.cols = size.cols;
        inner.rows = size.rows;
    }
}

/// Runs the daemon to completion on `socket` (used by the binary).
pub fn serve(config: Config) -> io::Result<()> {
    Server::bind(config)?.run()
}

/// How far into a wrapped ring to look for a line break to start at.
const SAFE_START_WINDOW: usize = 8 * 1024;

/// What to replay from `ring`. A ring that never wrapped is the program's
/// whole output. A wrapped one is cut at an arbitrary byte, so the replay
/// starts after the first line break (no escape sequence spans one) or, with
/// none near, after any cut UTF-8 character, and begins with an SGR reset so
/// a style lost with the cut bytes does not leak into what follows.
fn safe_replay(ring: &VecDeque<u8>, wrapped: bool) -> Vec<u8> {
    if !wrapped {
        return ring.iter().copied().collect();
    }
    let skip = match ring.iter().take(SAFE_START_WINDOW).position(|b| *b == b'\n') {
        Some(newline) => newline + 1,
        None => ring.iter().take(4).take_while(|b| (**b & 0xC0) == 0x80).count(),
    };
    let mut out = Vec::with_capacity(ring.len() - skip + 4);
    out.extend_from_slice(b"\x1b[0m");
    out.extend(ring.iter().skip(skip));
    out
}

/// Whether a daemon answers on `socket`.
pub fn is_running(socket: &Path) -> bool {
    UnixStream::connect(socket).is_ok()
}

/// Binds `socket` so no other user can ever connect: the socket is made in a
/// fresh 0700 folder, set to 0600 and then moved into place. A umask would do
/// the same but is process-wide, and races every thread that creates files.
fn bind_private(socket: &Path) -> io::Result<UnixListener> {
    use std::os::unix::fs::DirBuilderExt;
    let name = socket.file_name().unwrap_or_default().to_string_lossy();
    let staging = socket.with_file_name(format!(".{name}.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::DirBuilder::new().mode(0o700).create(&staging)?;
    let staged = staging.join("s");
    let result = UnixListener::bind(&staged).and_then(|listener| {
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&staged, socket)?;
        Ok(listener)
    });
    let _ = std::fs::remove_dir_all(&staging);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(bytes: &[u8]) -> VecDeque<u8> {
        bytes.iter().copied().collect()
    }

    #[test]
    fn an_unwrapped_ring_replays_verbatim() {
        assert_eq!(safe_replay(&ring(b"\x1b[31mred\r\n"), false), b"\x1b[31mred\r\n");
    }

    #[test]
    fn a_wrapped_ring_cut_mid_escape_starts_after_the_next_line() {
        // The ring starts inside "\x1b[38;5;196m": the tail "5;196mjunk" must not be shown.
        let out = safe_replay(&ring(b"5;196mjunk\r\nnext line\r\n"), true);
        assert_eq!(out, b"\x1b[0mnext line\r\n");
    }

    #[test]
    fn a_wrapped_ring_without_a_line_break_skips_a_cut_character() {
        // "é" is 0xC3 0xA9; the ring starts on the continuation byte.
        let out = safe_replay(&ring(b"\xA9abc"), true);
        assert_eq!(out, b"\x1b[0mabc");
    }

    #[test]
    fn a_wrapped_ring_is_always_prefixed_with_an_sgr_reset() {
        assert_eq!(safe_replay(&ring(b""), true), b"\x1b[0m");
        assert!(safe_replay(&ring(b"plain"), true).starts_with(b"\x1b[0m"));
    }

    #[test]
    fn a_ring_that_never_wrapped_replays_without_a_reset() {
        let mut inner = Inner {
            ring: VecDeque::new(),
            ring_cap: 8,
            wrapped: false,
            attached: Vec::new(),
            cols: 80,
            rows: 24,
            exit: None,
            exited_at: None,
            closing: false,
        };
        inner.ring.extend(b"12345678");
        assert!(!inner.wrapped);
        assert_eq!(Term::replay(&inner), b"12345678");
    }
}
