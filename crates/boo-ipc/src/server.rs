//! Server side of Boo's control socket: a port of `SocketServerCore`,
//! `UnixSocket` and the transport half of `BooSocketServer`.
//!
//! Wire format, identical to the Swift app:
//!
//! - request: one JSON object per line, `{"cmd":"<name>",...}\n`;
//! - reply: one JSON object per line, always carrying `"ok"`, and
//!   `"error"` when `ok` is false;
//! - a line that is not a JSON object with a string `cmd` gets
//!   `{"ok":false,"error":"invalid json"}` and the connection stays open;
//! - events pushed to subscribers: `{"event":"<name>","data":{...}}\n`.
//!
//! The server owns the socket file (mode 0600, replaced when stale, removed
//! on [`Server::stop`] only while it is still the one this server bound), the
//! per-connection buffers and limits, peer-UID admission, and event
//! subscriptions. Every other command goes to a [`Handler`], which answers
//! through a [`Responder`] now or later.
//!
//! Threads: one accept thread, one thread per connection, one event thread.
//! Unlike Swift's serial queue, [`Handler::handle`] runs on the calling
//! connection's thread, so calls for different clients run concurrently.
//! A handler that answers late (`wait_for_events`) should move its
//! [`Responder`] elsewhere and return, so the connection keeps reading.
//!
//! Transport: [`crate::transport`], a Unix domain socket on Unix and a
//! named pipe on Windows (same-user DACL and peer check; see
//! [`crate::transport::pipe_name`] for the path mapping). On other
//! platforms [`Server::start`] fails with [`std::io::ErrorKind::Unsupported`].

use crate::command::{Command, AVAILABLE_EVENTS};
use crate::transport::{Listener, Stream};
use crate::Message;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Identifies one accepted connection. Never reused within a server, so a
/// late reply can never reach a later client (Swift's generation check).
pub type ClientId = u64;

/// Tunables; [`Config::default`] matches `BooSocketServer`.
#[derive(Debug, Clone)]
pub struct Config {
    /// Concurrent connections; further accepts are closed at once.
    pub max_clients: usize,
    /// Cap on one connection's unconsumed bytes; past it the client is dropped.
    pub max_buffer_bytes: usize,
    /// Total time one reply or event may block on a slow peer.
    pub write_timeout: Duration,
    /// Total time one event fanout may take; later subscribers are skipped.
    pub broadcast_budget: Duration,
    /// Bytes per `read()`.
    pub read_chunk: usize,
    /// Answer `debug_*` commands (Swift: DEBUG builds only).
    pub debug_commands: bool,
    /// Admit only peers running as this user.
    pub same_user_only: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            max_clients: 128,
            max_buffer_bytes: 65536,
            write_timeout: Duration::from_secs(5),
            broadcast_budget: Duration::from_secs(2),
            read_chunk: 4096,
            debug_commands: cfg!(debug_assertions),
            same_user_only: true,
        }
    }
}

/// The app side of the server: answers every command except `subscribe`
/// and `unsubscribe`, which the server keeps itself.
pub trait Handler: Send + Sync + 'static {
    /// Answers `command` from `client` through `reply`, now or later.
    /// Dropping `reply` unanswered sends nothing, as in Swift.
    fn handle(&self, client: ClientId, command: Command, reply: Responder);

    /// `client` disconnected: release what it owns (status bar segments).
    fn client_closed(&self, _client: ClientId) {}
}

/// `{"ok":true}`.
pub fn ok_reply() -> Message {
    let mut reply = Message::new();
    reply.insert("ok".into(), Value::Bool(true));
    reply
}

/// `{"ok":false,"error":<message>}` (`sendResponse(ok: false, error:)`).
pub fn error_reply(message: impl Into<String>) -> Message {
    let mut reply = Message::new();
    reply.insert("ok".into(), Value::Bool(false));
    reply.insert("error".into(), Value::String(message.into()));
    reply
}

/// `{"event":<name>,"data":<data>}`: one pushed event.
pub fn event_message(name: &str, data: Message) -> Message {
    let mut event = Message::new();
    event.insert("event".into(), Value::from(name));
    event.insert("data".into(), Value::Object(data));
    event
}

/// One-shot reply channel to the client that sent a command.
pub struct Responder {
    client: ClientId,
    connection: Weak<Connection>,
    write_timeout: Duration,
}

impl Responder {
    pub fn client(&self) -> ClientId {
        self.client
    }

    /// Writes `reply` as one line. False when the client is gone or too
    /// slow; a failed write drops the connection.
    pub fn send(self, reply: Message) -> bool {
        match self.connection.upgrade() {
            Some(connection) => connection.send(&reply, self.write_timeout),
            None => false,
        }
    }

    pub fn ok(self) -> bool {
        self.send(ok_reply())
    }

    pub fn error(self, message: impl Into<String>) -> bool {
        self.send(error_reply(message))
    }
}

/// Queues events for subscribers from any thread (`emitEvent`). Cheap to
/// clone; does nothing once the server has stopped.
#[derive(Clone)]
pub struct EventSink {
    sender: mpsc::Sender<EventJob>,
}

impl EventSink {
    pub fn emit(&self, name: &str, data: Message) {
        let _ = self.sender.send(EventJob::Emit(name.to_string(), data));
    }
}

enum EventJob {
    Emit(String, Message),
    Stop,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One accepted client.
struct Connection {
    id: ClientId,
    stream: Stream,
    /// Serialises writes so a reply and an event never interleave mid-line.
    write_lock: Mutex<()>,
    closed: AtomicBool,
}

impl Connection {
    fn send(&self, message: &Message, budget: Duration) -> bool {
        let Ok(mut data) = serde_json::to_vec(message) else { return false };
        data.push(b'\n');
        if self.write_all(&data, budget) {
            return true;
        }
        self.close();
        false
    }

    /// Shuts the socket down; the connection's thread then tears it down.
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.stream.shutdown();
    }

    /// Writes `data` within `budget` in total, one writer at a time.
    fn write_all(&self, data: &[u8], budget: Duration) -> bool {
        let _guard = lock(&self.write_lock);
        if self.closed.load(Ordering::SeqCst) {
            return false;
        }
        self.stream.write_all_within(data, budget)
    }
}

/// State shared by the accept, connection and event threads.
struct Shared {
    config: Config,
    handler: Arc<dyn Handler>,
    clients: Mutex<HashMap<ClientId, Arc<Connection>>>,
    /// Event names per subscribed client; never holds `*` (it expands).
    subscriptions: Mutex<HashMap<ClientId, BTreeSet<String>>>,
    next_id: AtomicU64,
    stopping: AtomicBool,
}

impl Shared {
    fn responder(&self, connection: &Arc<Connection>) -> Responder {
        Responder {
            client: connection.id,
            connection: Arc::downgrade(connection),
            write_timeout: self.config.write_timeout,
        }
    }

    /// One request line, without its `\n` (`processCommand`).
    fn process_line(&self, connection: &Arc<Connection>, line: &[u8]) {
        let reply = self.responder(connection);
        match Command::decode_line(line) {
            Err(error) => {
                reply.error(error.0);
            }
            Ok(Command::Subscribe { events }) => {
                reply.send(self.subscribe(connection.id, &events));
            }
            Ok(Command::Unsubscribe { events }) => {
                self.unsubscribe(connection.id, &events);
                reply.ok();
            }
            Ok(Command::Debug { cmd, .. }) if !self.config.debug_commands => {
                reply.error(format!("unknown command: {cmd}"));
            }
            Ok(command) => self.handler.handle(connection.id, command, reply),
        }
    }

    /// `handleSubscribe`: `*` means every event; unknown names are ignored.
    fn subscribe(&self, client: ClientId, events: &[String]) -> Message {
        let resolved: BTreeSet<String> = if events.iter().any(|e| e == "*") {
            AVAILABLE_EVENTS.iter().map(|e| e.to_string()).collect()
        } else {
            events.iter().filter(|e| AVAILABLE_EVENTS.contains(&e.as_str())).cloned().collect()
        };
        if resolved.is_empty() {
            return error_reply("no valid events");
        }
        let mut subscriptions = lock(&self.subscriptions);
        let existing = subscriptions.entry(client).or_default();
        existing.extend(resolved);
        let mut reply = ok_reply();
        reply.insert("subscribed".into(), Value::from(existing.iter().cloned().collect::<Vec<_>>()));
        reply
    }

    /// `handleUnsubscribe`: `*` drops every subscription.
    fn unsubscribe(&self, client: ClientId, events: &[String]) {
        let mut subscriptions = lock(&self.subscriptions);
        if events.iter().any(|e| e == "*") {
            subscriptions.remove(&client);
        } else if let Some(existing) = subscriptions.get_mut(&client) {
            for event in events {
                existing.remove(event);
            }
            if existing.is_empty() {
                subscriptions.remove(&client);
            }
        }
    }

    /// `broadcastEvent`: writes to each subscriber within one overall
    /// budget. Subscribers past it are skipped, not dropped; subscribers
    /// whose write fails are dropped.
    fn broadcast(&self, name: &str, data: Message) {
        let targets: Vec<Arc<Connection>> = {
            let subscriptions = lock(&self.subscriptions);
            if subscriptions.is_empty() {
                return;
            }
            let clients = lock(&self.clients);
            subscriptions
                .iter()
                .filter(|(_, events)| events.contains(name) || events.contains("*"))
                .filter_map(|(id, _)| clients.get(id).cloned())
                .collect()
        };
        if targets.is_empty() {
            return;
        }
        let event = event_message(name, data);
        let deadline = Instant::now() + self.config.broadcast_budget;
        for connection in targets {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            if !connection.send(&event, remaining.min(self.config.write_timeout)) {
                lock(&self.subscriptions).remove(&connection.id);
            }
        }
    }

    /// Connection teardown (`socketServerDidCloseClient` + `cleanupClient`).
    fn remove_client(&self, connection: &Connection) {
        connection.close();
        lock(&self.clients).remove(&connection.id);
        lock(&self.subscriptions).remove(&connection.id);
        self.handler.client_closed(connection.id);
    }
}

/// A running socket server. Stops on drop.
pub struct Server {
    shared: Arc<Shared>,
    path: PathBuf,
    /// Dropped once stopped: that closes the endpoint, so clients still
    /// waiting in the backlog see EOF at once.
    listener: Option<Arc<Listener>>,
    events: EventSink,
    event_thread: Option<JoinHandle<()>>,
    accept_thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Binds `path` (Unix: replacing a stale socket file; Windows: the
    /// named pipe [`crate::transport::pipe_name`] derives from it),
    /// restricts it to this user, and starts accepting.
    pub fn start(path: impl AsRef<Path>, handler: Arc<dyn Handler>, config: Config) -> io::Result<Server> {
        let path = path.as_ref().to_path_buf();
        // A first launch has no ~/.boo yet. (Windows uses a named pipe.)
        #[cfg(unix)]
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let listener = Arc::new(Listener::bind(&path)?);

        let shared = Arc::new(Shared {
            config,
            handler,
            clients: Mutex::new(HashMap::new()),
            subscriptions: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            stopping: AtomicBool::new(false),
        });
        let (events, event_thread) = spawn_event_thread(&shared).inspect_err(|_| listener.remove_endpoint())?;
        let accept_shared = Arc::clone(&shared);
        let accept_listener = Arc::clone(&listener);
        let accept_thread = std::thread::Builder::new()
            .name("boo-ipc-accept".into())
            .spawn(move || accept_loop(&accept_shared, &accept_listener));
        let accept_thread = match accept_thread {
            Ok(thread) => thread,
            Err(error) => {
                listener.remove_endpoint();
                return Err(error);
            }
        };
        Ok(Server {
            shared,
            path,
            listener: Some(listener),
            events,
            event_thread: Some(event_thread),
            accept_thread: Some(accept_thread),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Pushes an event to its subscribers, asynchronously and in order.
    pub fn emit(&self, name: &str, data: Message) {
        self.events.emit(name, data);
    }

    /// A handle for emitting events from other threads.
    pub fn events(&self) -> EventSink {
        self.events.clone()
    }

    pub fn client_count(&self) -> usize {
        lock(&self.shared.clients).len()
    }

    /// The events `client` is subscribed to, sorted.
    pub fn subscriptions(&self, client: ClientId) -> Vec<String> {
        lock(&self.shared.subscriptions).get(&client).map(|s| s.iter().cloned().collect()).unwrap_or_default()
    }

    /// Closes a client's connection. False when it is already gone.
    pub fn drop_client(&self, client: ClientId) -> bool {
        let connection = lock(&self.shared.clients).get(&client).cloned();
        connection.map(|c| c.close()).is_some()
    }

    /// Stops accepting, closes every connection and removes the socket
    /// file if it is still ours. Idempotent.
    pub fn stop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        if let Some(listener) = &self.listener {
            listener.stop();
        }
        if let Some(thread) = self.accept_thread.take() {
            let _ = thread.join();
        }
        if let Some(listener) = self.listener.take() {
            listener.remove_endpoint();
        }
        let clients: Vec<Arc<Connection>> = lock(&self.shared.clients).values().cloned().collect();
        for connection in clients {
            connection.close();
        }
        lock(&self.shared.subscriptions).clear();
        if let Some(thread) = self.event_thread.take() {
            let _ = self.events.sender.send(EventJob::Stop);
            let _ = thread.join();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn_event_thread(shared: &Arc<Shared>) -> io::Result<(EventSink, JoinHandle<()>)> {
    let (sender, receiver) = mpsc::channel::<EventJob>();
    // Weak: queued events must not keep a stopped server's state alive.
    let shared = Arc::downgrade(shared);
    let thread = std::thread::Builder::new().name("boo-ipc-events".into()).spawn(move || {
        while let Ok(EventJob::Emit(name, data)) = receiver.recv() {
            let Some(shared) = shared.upgrade() else { break };
            if shared.stopping.load(Ordering::SeqCst) {
                break;
            }
            shared.broadcast(&name, data);
        }
    })?;
    Ok((EventSink { sender }, thread))
}

fn accept_loop(shared: &Arc<Shared>, listener: &Listener) {
    loop {
        match listener.accept() {
            Ok(Some(stream)) => {
                if shared.stopping.load(Ordering::SeqCst) {
                    return;
                }
                admit(shared, stream);
            }
            Ok(None) => return,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                if shared.stopping.load(Ordering::SeqCst) {
                    return;
                }
                // EMFILE, ECONNABORTED and the like: back off rather than spin.
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// Admits or refuses one accepted stream, then serves it on its own thread.
fn admit(shared: &Arc<Shared>, stream: Stream) {
    // Over the limit or a foreign user: accept-then-close, as Swift does.
    if lock(&shared.clients).len() >= shared.config.max_clients {
        return;
    }
    if shared.config.same_user_only && !stream.peer_is_same_user() {
        return;
    }
    let Ok(reader) = stream.try_clone() else { return };
    let id = shared.next_id.fetch_add(1, Ordering::SeqCst);
    let connection = Arc::new(Connection { id, stream, write_lock: Mutex::new(()), closed: AtomicBool::new(false) });
    lock(&shared.clients).insert(id, Arc::clone(&connection));
    let thread_shared = Arc::clone(shared);
    let spawned = std::thread::Builder::new()
        .name(format!("boo-ipc-client-{id}"))
        .spawn(move || serve(&thread_shared, &connection, reader));
    if spawned.is_err() {
        if let Some(connection) = lock(&shared.clients).remove(&id) {
            connection.close();
        }
    }
}

/// Reads newline-delimited requests until the peer leaves or misbehaves.
fn serve(shared: &Shared, connection: &Arc<Connection>, mut reader: Stream) {
    use std::io::Read;

    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; shared.config.read_chunk.max(1)];
    'read: loop {
        let count = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        buffer.extend_from_slice(&chunk[..count]);
        if buffer.len() > shared.config.max_buffer_bytes {
            break;
        }
        let mut start = 0;
        while let Some(newline) = buffer[start..].iter().position(|b| *b == b'\n') {
            let end = start + newline;
            shared.process_line(connection, &buffer[start..end]);
            start = end + 1;
            if connection.closed.load(Ordering::SeqCst) || shared.stopping.load(Ordering::SeqCst) {
                break 'read;
            }
        }
        buffer.drain(..start);
    }
    shared.remove_client(connection);
}

#[cfg(test)]
mod tests;
