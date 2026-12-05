//! What the plugin and its windows share: the inbox, the app layout and the
//! event log, each read through `Host::control` at most once per interval.
//! The control calls are cheap reads of the backend's model; git and
//! transcripts are read in the background (`fetch`).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use boo_plugin::serde_json::{json, Value};
use boo_plugin::Host;

use crate::model::{self, agent_rows, parse_events, parse_layout, AgentRow, EventLog, Inbox, LayoutTab};

pub type Shared = Rc<RefCell<Agents>>;

const INBOX_EVERY: Duration = Duration::from_secs(2);
const EVENTS_EVERY: Duration = Duration::from_secs(2);
const LAYOUT_EVERY: Duration = Duration::from_secs(3);
const EVENT_LIMIT: usize = 500;

/// Which parts a caller needs fresh.
#[derive(Clone, Copy, Debug, Default)]
pub struct Need {
    pub inbox: bool,
    pub layout: bool,
    pub events: bool,
}

impl Need {
    pub const ALL: Need = Need { inbox: true, layout: true, events: true };
}

pub struct Agents {
    pub inbox: Result<Inbox, String>,
    pub tabs: Vec<LayoutTab>,
    pub layout_error: Option<String>,
    pub events: EventLog,
    /// The agent the timeline window should show next.
    pub timeline_focus: Option<String>,
    /// The workspace the review window should select next.
    pub review_focus: Option<String>,
    last_inbox: Option<Instant>,
    last_layout: Option<Instant>,
    last_events: Option<Instant>,
}

impl Default for Agents {
    fn default() -> Self {
        Agents {
            inbox: Ok(Inbox::default()),
            tabs: Vec::new(),
            layout_error: None,
            events: EventLog::new(EVENT_LIMIT),
            timeline_focus: None,
            review_focus: None,
            last_inbox: None,
            last_layout: None,
            last_events: None,
        }
    }
}

fn due(last: Option<Instant>, every: Duration) -> bool {
    last.is_none_or(|time| time.elapsed() >= every)
}

impl Agents {
    pub fn shared() -> Shared {
        Rc::new(RefCell::new(Agents::default()))
    }

    /// Reads the parts in `need` whose interval passed.
    pub fn refresh(&mut self, host: &mut dyn Host, need: Need) {
        if need.inbox && due(self.last_inbox, INBOX_EVERY) {
            self.last_inbox = Some(Instant::now());
            self.inbox = Inbox::parse(&host.control("agent_inbox", json!({})));
        }
        if need.layout && due(self.last_layout, LAYOUT_EVERY) {
            self.last_layout = Some(Instant::now());
            match parse_layout(&host.control("get_layout", json!({ "scope": "app" }))) {
                Ok(tabs) => {
                    self.tabs = tabs;
                    self.layout_error = None;
                }
                Err(error) => self.layout_error = Some(error),
            }
        }
        if need.events && due(self.last_events, EVENTS_EVERY) {
            self.last_events = Some(Instant::now());
            let reply = host.control("wait_for_events", json!({ "since": self.events.since, "timeout": 0 }));
            if let Ok(batch) = parse_events(&reply) {
                self.events.absorb(batch);
            }
        }
    }

    /// Reads everything again on the next `refresh`, after an action.
    pub fn invalidate(&mut self) {
        self.last_inbox = None;
        self.last_layout = None;
        self.last_events = None;
    }

    pub fn inbox(&self) -> Option<&Inbox> {
        self.inbox.as_ref().ok()
    }

    pub fn rows(&self) -> Vec<AgentRow> {
        agent_rows(self.inbox().unwrap_or(&Inbox::default()), &self.tabs)
    }

    /// Shows the agent's tab; with no tab, the next agent waiting.
    pub fn jump(&mut self, host: &mut dyn Host, tab_id: Option<&str>) -> Result<(), String> {
        let args = match tab_id {
            Some(tab) => json!({ "tab_id": tab }),
            None => json!({}),
        };
        let reply = host.control("agent_jump", args);
        self.invalidate();
        if let Some(error) = model::reply_error(&reply) {
            return Err(error);
        }
        Ok(())
    }

    /// Types `text` into the agent's prompt.
    pub fn send(&mut self, host: &mut dyn Host, tab_id: &str, text: &str) -> Result<(), String> {
        let reply = host.control("agent_respond", json!({ "tab_id": tab_id, "text": text }));
        self.invalidate();
        model::reply_error(&reply).map_or(Ok(()), Err)
    }

    /// Answers a permission prompt.
    pub fn answer(&mut self, host: &mut dyn Host, tab_id: &str, approve: bool, updated_at: f64) -> Result<(), String> {
        let response = if approve { "approve" } else { "deny" };
        let reply =
            host.control("agent_respond", json!({ "tab_id": tab_id, "response": response, "updated_at": updated_at }));
        self.invalidate();
        model::reply_error(&reply).map_or(Ok(()), Err)
    }

    /// `merge_task` or `discard_task`; the backend asks the user first.
    pub fn task_action(&mut self, host: &mut dyn Host, cmd: &str, tab_id: &str) -> Result<String, String> {
        let reply = host.control(cmd, json!({ "tab_id": tab_id }));
        self.invalidate();
        if let Some(error) = model::reply_error(&reply) {
            let blocker = reply.get("blocker").and_then(Value::as_str);
            return Err(match blocker {
                Some(blocker) if !error.contains(blocker) => format!("{error} ({blocker})"),
                _ => error,
            });
        }
        Ok(match cmd {
            "merge_task" => {
                let target = reply.get("target").and_then(Value::as_str).unwrap_or("the main checkout");
                format!("Merged into {target}.")
            }
            _ => "Discarded the task.".to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::RecordingHost;

    fn object(value: Value) -> model::Reply {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn refresh_reads_once_per_interval() {
        let mut host = RecordingHost::new();
        host.replies.insert(
            "agent_inbox".into(),
            object(json!({"ok": true, "attention": 0, "items": [
                {"tab_id": "A", "agent": "claude", "state": "working", "updated_at": 1.0}
            ]})),
        );
        let mut agents = Agents::default();
        agents.refresh(&mut host, Need { inbox: true, ..Need::default() });
        agents.refresh(&mut host, Need { inbox: true, ..Need::default() });
        assert_eq!(host.calls_to("control agent_inbox").len(), 1);
        assert_eq!(agents.inbox().map(|inbox| inbox.items.len()), Some(1));
        agents.invalidate();
        agents.refresh(&mut host, Need::ALL);
        assert_eq!(host.calls_to("control agent_inbox").len(), 2);
        assert_eq!(host.calls_to("control get_layout {\"scope\":\"app\"}").len(), 1);
        assert_eq!(host.calls_to("control wait_for_events").len(), 1);
    }

    #[test]
    fn events_continue_from_the_last_seq() {
        let mut host = RecordingHost::new();
        host.replies.insert(
            "wait_for_events".into(),
            object(json!({"ok": true, "seq": 7, "missed": false, "events": [
                {"type": "pane_closed", "seq": 7, "time": 1.0, "tab_id": "A"}
            ]})),
        );
        let mut agents = Agents::default();
        agents.refresh(&mut host, Need { events: true, ..Need::default() });
        agents.invalidate();
        agents.refresh(&mut host, Need { events: true, ..Need::default() });
        let calls = host.calls_to("control wait_for_events");
        assert!(calls[0].contains("\"since\":0"));
        assert!(calls[1].contains("\"since\":7"));
        assert_eq!(agents.events.events().count(), 1);
    }

    #[test]
    fn actions_send_control_commands() {
        let mut host = RecordingHost::new();
        host.replies.insert("merge_task".into(), object(json!({"ok": false, "error": "The user denied merge_task"})));
        host.replies.insert("discard_task".into(), object(json!({"ok": true, "restore": "boo/x"})));
        let mut agents = Agents::default();
        assert!(agents.jump(&mut host, Some("A")).is_ok());
        assert!(agents.jump(&mut host, None).is_ok());
        assert!(agents.send(&mut host, "A", "go on").is_ok());
        assert!(agents.answer(&mut host, "A", true, 5.0).is_ok());
        assert_eq!(agents.task_action(&mut host, "merge_task", "A"), Err("The user denied merge_task".into()));
        assert_eq!(agents.task_action(&mut host, "discard_task", "A"), Ok("Discarded the task.".into()));
        assert_eq!(
            host.calls_to("control agent_"),
            [
                "control agent_jump {\"tab_id\":\"A\"}",
                "control agent_jump {}",
                "control agent_respond {\"tab_id\":\"A\",\"text\":\"go on\"}",
                "control agent_respond {\"tab_id\":\"A\",\"response\":\"approve\",\"updated_at\":5.0}",
            ]
        );
    }
}
