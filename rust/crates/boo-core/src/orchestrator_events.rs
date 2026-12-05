//! What happened to agents, numbered, for `wait_for_events` (Swift
//! `OrchestratorEvents`): an orchestrator passes the last `seq` it saw as
//! `since` and gets everything after it, or waits for the next event.

use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

/// Events kept; older ones are reported as `missed`.
pub const CAPACITY: usize = 500;
/// Seconds a wait lasts without `timeout`.
pub const DEFAULT_TIMEOUT: f64 = 300.0;
/// Longest wait, under the socket clients' 600 s read timeout.
pub const MAX_TIMEOUT: f64 = 540.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub seq: u64,
    pub kind: String,
    /// Unix seconds.
    pub time: f64,
    pub data: Map<String, Value>,
}

#[derive(Clone, Debug, Default)]
pub struct EventLog {
    seq: u64,
    events: VecDeque<Event>,
}

impl EventLog {
    pub fn new() -> Self {
        Self::default()
    }

    /// The number of the newest event, 0 before the first.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Appends an event; the caller answers its waiters after.
    pub fn post(&mut self, kind: &str, data: Map<String, Value>) -> u64 {
        let time = SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs_f64()).unwrap_or(0.0);
        self.post_at(kind, data, time)
    }

    pub fn post_at(&mut self, kind: &str, data: Map<String, Value>, time: f64) -> u64 {
        self.seq += 1;
        self.events.push_back(Event { seq: self.seq, kind: kind.to_string(), time, data });
        while self.events.len() > CAPACITY {
            self.events.pop_front();
        }
        self.seq
    }

    /// `since` as a wait uses it: one from before a restart (larger than
    /// `seq`) starts over at 0.
    pub fn effective_since(&self, since: u64) -> u64 {
        if since > self.seq {
            0
        } else {
            since
        }
    }

    /// Whether a wait for events after `since` can be answered now.
    pub fn has_events_after(&self, since: u64) -> bool {
        self.seq > self.effective_since(since)
    }

    /// `{ok, seq, missed, events}` for everything after `since`. `missed`:
    /// events after `since` fell out of the log.
    pub fn response(&self, since: u64) -> Value {
        let since = self.effective_since(since);
        let oldest = self.events.front().map(|event| event.seq).unwrap_or(self.seq + 1);
        let missed = since + 1 < oldest && since < self.seq;
        let events: Vec<Value> = self
            .events
            .iter()
            .filter(|event| event.seq > since)
            .map(|event| {
                let mut entry = event.data.clone();
                entry.insert("seq".into(), json!(event.seq));
                entry.insert("type".into(), json!(event.kind));
                entry.insert("time".into(), json!(event.time));
                Value::Object(entry)
            })
            .collect();
        json!({"ok": true, "seq": self.seq, "missed": missed, "events": events})
    }
}

/// The `since` and `timeout` (seconds, clamped) of a `wait_for_events`.
pub fn wait_arguments(json: &Map<String, Value>, seq: u64) -> (u64, f64) {
    let since = json.get("since").and_then(Value::as_i64).map(|since| since.max(0) as u64).unwrap_or(seq);
    let timeout = json.get("timeout").and_then(Value::as_f64).unwrap_or(DEFAULT_TIMEOUT);
    (since, timeout.clamp(0.0, MAX_TIMEOUT))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn numbers_events_and_answers_since() {
        let mut log = EventLog::new();
        assert!(!log.has_events_after(0));
        log.post_at("task_spawned", data(json!({"tab_id": "a"})), 1.5);
        log.post_at("state_changed", data(json!({"tab_id": "a", "state": "done"})), 2.0);
        assert!(log.has_events_after(1));
        assert!(!log.has_events_after(2));
        let response = log.response(1);
        assert_eq!(response["seq"], 2);
        assert_eq!(response["missed"], false);
        assert_eq!(
            response["events"],
            json!([{"tab_id": "a", "state": "done", "seq": 2, "type": "state_changed", "time": 2.0}])
        );
        // A since from before a restart starts over.
        assert_eq!(log.response(99)["events"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn reports_missed_events() {
        let mut log = EventLog::new();
        for _ in 0..CAPACITY + 5 {
            log.post_at("x", Map::new(), 0.0);
        }
        let response = log.response(0);
        assert_eq!(response["missed"], true);
        assert_eq!(response["events"].as_array().unwrap().len(), CAPACITY);
        assert_eq!(log.response(10)["missed"], false);
        assert_eq!(log.response(log.seq())["missed"], false);
    }

    #[test]
    fn reads_wait_arguments() {
        assert_eq!(wait_arguments(&data(json!({})), 7), (7, 300.0));
        assert_eq!(wait_arguments(&data(json!({"since": 3, "timeout": 2})), 7), (3, 2.0));
        assert_eq!(wait_arguments(&data(json!({"timeout": 9999.0})), 0), (0, 540.0));
        assert_eq!(wait_arguments(&data(json!({"timeout": -1})), 0), (0, 0.0));
    }
}
