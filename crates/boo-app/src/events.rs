//! Event emission, as `BooSocketServer+Events.swift`: one helper per event,
//! the same data keys. Events before the server is attached are dropped.

use crate::hooks::Hooks;
use boo_core::remote::RemoteSessionType;
use boo_core::Id;
use boo_ipc::server::EventSink;
use boo_ipc::Message;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;

/// Sends events to subscribed socket clients once [`Events::attach`] has run.
#[derive(Default)]
pub struct Events {
    sink: OnceLock<EventSink>,
    hooks: OnceLock<Hooks>,
}

impl Events {
    pub fn new() -> Self {
        Self::default()
    }

    /// Connects the server's sink; later calls are ignored.
    pub fn attach(&self, sink: EventSink) {
        let _ = self.sink.set(sink);
    }

    pub fn is_attached(&self) -> bool {
        self.sink.get().is_some()
    }

    /// Runs the scripts in `dir` (`~/.boo/hooks`) on every event, attached
    /// or not; later calls are ignored.
    pub fn enable_hooks(&self, dir: impl Into<PathBuf>) {
        let _ = self.hooks.set(Hooks::new(dir));
    }

    pub fn emit(&self, name: &str, data: Message) {
        if let Some(hooks) = self.hooks.get() {
            hooks.dispatch(name, &data);
        }
        if let Some(sink) = self.sink.get() {
            sink.emit(name, data);
        }
    }

    pub fn cwd_changed(&self, path: &str, is_remote: bool, pane_id: Id) {
        self.emit("cwd_changed", data([("path", json!(path)), ("is_remote", json!(is_remote)), pane(pane_id)]));
    }

    pub fn title_changed(&self, title: &str, pane_id: Id) {
        self.emit("title_changed", data([("title", json!(title)), pane(pane_id)]));
    }

    pub fn process_changed(
        &self,
        name: &str,
        category: Option<&str>,
        pane_id: Id,
        pid: Option<i32>,
        metadata: &BTreeMap<String, String>,
    ) {
        let mut message = data([("name", json!(name)), pane(pane_id)]);
        if let Some(category) = category {
            message.insert("category".into(), json!(category));
        }
        if let Some(pid) = pid {
            message.insert("pid".into(), json!(pid));
        }
        if !metadata.is_empty() {
            message.insert("metadata".into(), json!(metadata));
        }
        self.emit("process_changed", message);
    }

    pub fn remote_session_changed(&self, session: Option<&RemoteSessionType>, pane_id: Id) {
        let message = match session {
            Some(session) => {
                let mut message = serialize_remote_session(session);
                message.insert("active".into(), json!(true));
                message.insert("pane_id".into(), json!(pane_id.to_string()));
                message
            }
            None => data([("active", json!(false)), pane(pane_id)]),
        };
        self.emit("remote_session_changed", message);
    }

    pub fn focus_changed(&self, pane_id: Id) {
        self.emit("focus_changed", data([pane(pane_id)]));
    }

    pub fn workspace_switched(&self, workspace_id: Id) {
        self.emit("workspace_switched", data([("workspace_id", json!(workspace_id.to_string()))]));
    }

    pub fn theme_changed(&self, name: &str, is_dark: bool) {
        self.emit("theme_changed", data([("name", json!(name)), ("is_dark", json!(is_dark))]));
    }

    pub fn settings_changed(&self, topic: &str) {
        self.emit("settings_changed", data([("topic", json!(topic))]));
    }

    pub fn command_started(&self, command: &str, pane_id: Id) {
        self.emit("cmd_started", data([("command", json!(command)), pane(pane_id)]));
    }

    /// `duration` in seconds.
    pub fn command_ended(&self, command: &str, exit_code: i32, duration: f64, pane_id: Id) {
        self.emit(
            "cmd_ended",
            data([
                ("command", json!(command)),
                ("exit_code", json!(exit_code)),
                ("duration", json!(duration)),
                pane(pane_id),
            ]),
        );
    }
}

fn pane(id: Id) -> (&'static str, Value) {
    ("pane_id", json!(id.to_string()))
}

fn data<const N: usize>(pairs: [(&str, Value); N]) -> Message {
    pairs.into_iter().map(|(key, value)| (key.to_string(), value)).collect()
}

/// A remote session as its event JSON object.
pub fn serialize_remote_session(session: &RemoteSessionType) -> Message {
    match session {
        RemoteSessionType::Ssh { host, alias } => {
            let mut message = data([("type", json!("ssh")), ("host", json!(host))]);
            if let Some(alias) = alias {
                message.insert("alias".into(), json!(alias));
            }
            message
        }
        RemoteSessionType::Mosh { host } => data([("type", json!("mosh")), ("host", json!(host))]),
        RemoteSessionType::Container { target, tool } => {
            data([("type", json!("container")), ("target", json!(target)), ("tool", json!(tool.raw()))])
        }
    }
}
