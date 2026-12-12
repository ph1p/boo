//! Reads JSON-RPC lines and answers them without one slow call blocking the
//! rest: `tools/call` runs on its own thread (`wait_for_events` can wait
//! minutes, a browser load over a minute), protocol messages answer at once.
//! `notifications/cancelled` aborts a running call and drops its reply.

use boo_ipc::{Cancel, Message, MessageExt};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub type Handle = dyn Fn(&Message, &Cancel) -> Option<Message> + Send + Sync;
pub type Write = dyn Fn(&[u8]) + Send + Sync;

pub struct Dispatcher {
    handle: Arc<Handle>,
    write: Arc<Write>,
    write_lock: Arc<Mutex<()>>,
    running: Arc<Mutex<HashMap<String, Arc<Cancel>>>>,
    calls: Mutex<Vec<JoinHandle<()>>>,
}

impl Dispatcher {
    pub fn new(handle: Arc<Handle>, write: Arc<Write>) -> Self {
        Dispatcher {
            handle,
            write,
            write_lock: Arc::new(Mutex::new(())),
            running: Arc::new(Mutex::new(HashMap::new())),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub fn receive(&self, line: &str) {
        if line.trim().is_empty() {
            return;
        }
        let message = match serde_json::from_str::<Value>(line) {
            Ok(Value::Object(message)) => message,
            _ => {
                let response = crate::error_response(Value::Null, -32700, "parse error");
                send(&self.write, &self.write_lock, &response);
                return;
            }
        };
        let method = message.str("method");
        if method == Some("notifications/cancelled") {
            if let Some(id) = message.object("params").and_then(|params| params.get("requestId")) {
                let cancel = lock(&self.running).get(&key(id)).cloned();
                if let Some(cancel) = cancel {
                    cancel.cancel();
                }
            }
            return;
        }
        let id = message.get("id").filter(|id| !id.is_null());
        let (Some("tools/call"), Some(id)) = (method, id) else {
            if let Some(response) = (self.handle)(&message, &Cancel::new()) {
                send(&self.write, &self.write_lock, &response);
            }
            return;
        };
        let key = key(id);
        let cancel = Arc::new(Cancel::new());
        lock(&self.running).insert(key.clone(), cancel.clone());
        let (handle, write, write_lock, running) =
            (self.handle.clone(), self.write.clone(), self.write_lock.clone(), self.running.clone());
        let thread = std::thread::spawn(move || {
            let response = handle(&message, &cancel);
            {
                let mut running = lock(&running);
                if running.get(&key).is_some_and(|current| Arc::ptr_eq(current, &cancel)) {
                    running.remove(&key);
                }
            }
            // A cancelled request gets no reply (MCP: the client has moved on).
            if cancel.is_cancelled() {
                return;
            }
            if let Some(response) = response {
                send(&write, &write_lock, &response);
            }
        });
        let mut calls = lock(&self.calls);
        calls.retain(|call| !call.is_finished());
        calls.push(thread);
    }

    /// Blocks until every running call has answered.
    pub fn wait_for_calls(&self) {
        loop {
            let calls: Vec<JoinHandle<()>> = lock(&self.calls).drain(..).collect();
            if calls.is_empty() {
                return;
            }
            for call in calls {
                let _ = call.join();
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One line per reply; the lock keeps concurrent replies from interleaving.
fn send(write: &Arc<Write>, write_lock: &Mutex<()>, response: &Message) {
    let Ok(mut data) = serde_json::to_vec(response) else { return };
    data.push(b'\n');
    let _guard = lock(write_lock);
    write(&data);
}

/// JSON-RPC ids are numbers or strings; keep 1 and "1" apart.
fn key(id: &Value) -> String {
    match id {
        Value::String(string) => format!("s:{string}"),
        other => format!("n:{other}"),
    }
}
