//! Processes registered with `set_status` and external status bar segments
//! (`statusbar.set`), as `BooSocketServer` keeps them.

use boo_ipc::command::StatusBarPosition;
use boo_ipc::server::ClientId;
use boo_ipc::Message;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// A process an agent or tool registered with `set_status`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessStatus {
    pub pid: i32,
    pub name: String,
    pub category: String,
    pub metadata: BTreeMap<String, String>,
}

impl ProcessStatus {
    /// The `list_status` entry.
    pub fn to_message(&self) -> Message {
        let mut entry = Message::new();
        entry.insert("pid".into(), json!(self.pid));
        entry.insert("name".into(), json!(self.name));
        entry.insert("category".into(), json!(self.category));
        entry.insert("metadata".into(), json!(self.metadata));
        entry
    }
}

/// An external status bar segment, owned by the client that pushed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub id: String,
    pub text: String,
    pub icon: Option<String>,
    pub tint: Option<String>,
    pub position: StatusBarPosition,
    pub priority: i64,
    pub owner: ClientId,
}

impl Segment {
    /// The `statusbar.list` entry (Swift leaves `tint` out).
    pub fn to_message(&self) -> Message {
        let mut entry = Message::new();
        entry.insert("id".into(), json!(self.id));
        entry.insert("text".into(), json!(self.text));
        entry.insert("icon".into(), self.icon.clone().map_or(Value::Null, Value::String));
        entry.insert("position".into(), json!(self.position.as_str()));
        entry.insert("priority".into(), json!(self.priority));
        entry
    }
}

/// Registered processes and external segments.
#[derive(Clone, Debug, Default)]
pub struct StatusRegistry {
    processes: BTreeMap<i32, ProcessStatus>,
    segments: BTreeMap<String, Segment>,
}

impl StatusRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, status: ProcessStatus) {
        self.processes.insert(status.pid, status);
    }

    /// True when `pid` was registered.
    pub fn clear(&mut self, pid: i32) -> bool {
        self.processes.remove(&pid).is_some()
    }

    pub fn processes(&self) -> impl Iterator<Item = &ProcessStatus> {
        self.processes.values()
    }

    pub fn process(&self, pid: i32) -> Option<&ProcessStatus> {
        self.processes.get(&pid)
    }

    /// Drops every process `gone` reports as exited (Swift: `kill(pid, 0)`
    /// failing with `ESRCH`). True when any was dropped.
    pub fn sweep(&mut self, gone: impl Fn(i32) -> bool) -> bool {
        let before = self.processes.len();
        self.processes.retain(|pid, _| !gone(*pid));
        self.processes.len() != before
    }

    pub fn set_segment(&mut self, segment: Segment) {
        self.segments.insert(segment.id.clone(), segment);
    }

    pub fn clear_segment(&mut self, id: &str) -> bool {
        self.segments.remove(id).is_some()
    }

    pub fn segments(&self) -> impl Iterator<Item = &Segment> {
        self.segments.values()
    }

    /// Drops the segments `client` pushed. True when any was dropped.
    pub fn remove_segments_of(&mut self, client: ClientId) -> bool {
        let before = self.segments.len();
        self.segments.retain(|_, segment| segment.owner != client);
        self.segments.len() != before
    }
}

/// Swift's `ProcessTree.isAlive`: signal 0 succeeds, or the process exists
/// but belongs to someone else.
#[cfg(unix)]
pub fn is_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    // SAFETY: signal 0 only checks that the process exists.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
pub fn is_alive(pid: i32) -> bool {
    pid > 0
}

/// The sweep's test: `kill(pid, 0)` fails with `ESRCH`.
#[cfg(unix)]
pub fn is_gone(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let result = unsafe { libc::kill(pid, 0) };
    result == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[cfg(not(unix))]
pub fn is_gone(_pid: i32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(pid: i32) -> ProcessStatus {
        ProcessStatus { pid, name: "x".into(), category: "unknown".into(), metadata: BTreeMap::new() }
    }

    #[test]
    fn sweep_drops_gone() {
        let mut registry = StatusRegistry::new();
        registry.set(status(1));
        registry.set(status(2));
        assert!(registry.sweep(|pid| pid == 2));
        assert_eq!(registry.processes().count(), 1);
        assert!(!registry.sweep(|_| false));
    }

    #[test]
    fn own_process_is_alive() {
        assert!(is_alive(std::process::id() as i32));
        assert!(!is_gone(std::process::id() as i32));
        assert!(!is_alive(0));
    }

    #[test]
    fn segments_owned_by_client() {
        let mut registry = StatusRegistry::new();
        for (id, owner) in [("a", 1), ("b", 2)] {
            registry.set_segment(Segment {
                id: id.into(),
                text: "t".into(),
                icon: None,
                tint: None,
                position: StatusBarPosition::Right,
                priority: 50,
                owner,
            });
        }
        assert!(registry.remove_segments_of(1));
        assert_eq!(registry.segments().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(Value::Object(registry.segments().next().unwrap().to_message())["icon"], Value::Null);
    }
}
