//! Agent notifications: a desktop notification, an ntfy push, a sound and the
//! dock badge when an agent starts waiting, finishes or fails.
//!
//! The GUI already reads the agent rows each frame. [`Notifier::observe`] diffs
//! their states per tab and plans [`Action`]s; planning is pure, and only
//! [`run`] touches the system (off the UI thread, except the dock badge).

use std::collections::HashMap;
#[cfg(not(windows))]
use std::process::Command;
use std::time::{Duration, Instant};

use boo_core::agents::State;
use boo_core::settings::{AppSettings, MemoryStore};
use boo_core::Id;

use crate::workspaces::AgentRow;

/// Events closer together than this become one notification (with group bursts on).
const BURST: Duration = Duration::from_secs(2);

/// The notification settings, read once per frame.
#[derive(Clone, Debug, PartialEq)]
pub struct NotifyConfig {
    /// `activityNotificationsEnabled`: the master switch for everything but the badge.
    pub enabled: bool,
    pub needs_input: bool,
    pub done: bool,
    pub error: bool,
    pub sound: bool,
    pub badge: bool,
    pub only_when_away: bool,
    pub group_bursts: bool,
    /// A full ntfy topic URL; empty is off.
    pub ntfy_url: String,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            needs_input: true,
            done: true,
            error: true,
            sound: true,
            badge: true,
            only_when_away: false,
            group_bursts: true,
            ntfy_url: String::new(),
        }
    }
}

impl NotifyConfig {
    pub fn from_settings(s: &AppSettings<MemoryStore>) -> Self {
        Self {
            enabled: s.activity_notifications_enabled(),
            needs_input: s.notify_agent_needs_input(),
            done: s.notify_agent_done(),
            error: s.notify_agent_error(),
            sound: s.notify_sound(),
            badge: s.notify_dock_badge(),
            only_when_away: s.notify_only_when_away(),
            group_bursts: s.notification_group_bursts(),
            ntfy_url: s.ntfy_url().trim().to_string(),
        }
    }

    /// Reads the settings into `self`, allocating only when the ntfy URL changed.
    pub fn update_from(&mut self, s: &AppSettings<MemoryStore>) {
        self.enabled = s.activity_notifications_enabled();
        self.needs_input = s.notify_agent_needs_input();
        self.done = s.notify_agent_done();
        self.error = s.notify_agent_error();
        self.sound = s.notify_sound();
        self.badge = s.notify_dock_badge();
        self.only_when_away = s.notify_only_when_away();
        self.group_bursts = s.notification_group_bursts();
        let url = s.ntfy_url();
        let url = url.trim();
        if self.ntfy_url != url {
            self.ntfy_url = url.to_string();
        }
    }

    fn wants(&self, state: State) -> bool {
        match state {
            State::NeedsInput => self.needs_input,
            State::Done => self.done,
            State::Error => self.error,
            State::Working => false,
        }
    }
}

/// One agent that changed into a state worth telling about.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub label: String,
    pub state: State,
    pub detail: String,
}

/// Something to do for the user.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Desktop { title: String, body: String },
    Sound { error: bool },
    Ntfy { url: String, title: String, body: String, tags: &'static str, priority: &'static str },
    Badge(usize),
}

#[derive(Default)]
pub struct Notifier {
    config: NotifyConfig,
    last: HashMap<Id, State>,
    /// The next `last`, refilled each changed frame so no map is allocated.
    scratch: HashMap<Id, State>,
    primed: bool,
    pending: Vec<Event>,
    pending_since: Option<Instant>,
    badge: Option<usize>,
}

impl Notifier {
    pub fn set_config(&mut self, config: NotifyConfig) {
        self.config = config;
    }

    /// [`Self::set_config`] from the settings, every frame: nothing is
    /// allocated or replaced while they are unchanged.
    pub fn update_config(&mut self, s: &AppSettings<MemoryStore>) {
        self.config.update_from(s);
    }

    /// Call every frame with the latest rows. Fires on transitions into
    /// needs-input, done or error; the first call only records the states.
    pub fn observe(&mut self, rows: &[AgentRow], focused_tab: Option<Id>, window_focused: bool) {
        for action in self.plan(rows, focused_tab, window_focused, Instant::now()) {
            run(action);
        }
    }

    /// How long until buffered events flush; ask the UI for a repaint then.
    pub fn next_wake(&self) -> Option<Duration> {
        self.pending_since.map(|since| BURST.saturating_sub(since.elapsed()))
    }

    /// The pure core of [`Self::observe`].
    pub fn plan(
        &mut self,
        rows: &[AgentRow],
        focused_tab: Option<Id>,
        window_focused: bool,
        now: Instant,
    ) -> Vec<Action> {
        // The badge counts rows that wait for the user, whatever the switches say.
        let count = if self.config.badge { rows.iter().filter(|row| row.attention).count() } else { 0 };
        // Nothing moved since the last frame: no transition, no badge change,
        // nothing buffered. Skip the diff (the usual frame).
        if self.primed
            && self.pending.is_empty()
            && self.badge == Some(count)
            && rows.len() == self.last.len()
            && rows.iter().all(|row| self.last.get(&row.tab) == Some(&row.state))
        {
            self.pending_since = None;
            return Vec::new();
        }
        let mut actions = Vec::new();
        let first = !self.primed;
        self.primed = true;
        let mut seen = std::mem::take(&mut self.scratch);
        seen.clear();
        for row in rows {
            let before = self.last.get(&row.tab).copied();
            seen.insert(row.tab, row.state);
            if first || before == Some(row.state) || !self.config.enabled || !self.config.wants(row.state) {
                continue;
            }
            // Looking at that very agent: nothing to tell.
            if focused_tab == Some(row.tab) && window_focused {
                continue;
            }
            let label = if row.handle.is_empty() { row.name.clone() } else { format!("{} {}", row.handle, row.name) };
            self.pending.push(Event { label, state: row.state, detail: row.detail.clone() });
        }
        self.scratch = std::mem::replace(&mut self.last, seen);

        // No badge yet counts as none: an idle start sets nothing.
        if self.badge.replace(count).unwrap_or(0) != count {
            actions.push(Action::Badge(count));
        }

        if self.pending.is_empty() {
            self.pending_since = None;
            return actions;
        }
        let since = *self.pending_since.get_or_insert(now);
        if self.config.group_bursts && now.duration_since(since) < BURST {
            return actions;
        }
        let events = std::mem::take(&mut self.pending);
        self.pending_since = None;
        // Away only: a focused window already shows it.
        if !(self.config.only_when_away && window_focused) {
            actions.extend(deliver(&events, &self.config));
        }
        actions
    }
}

fn state_text(state: State) -> &'static str {
    match state {
        State::NeedsInput => "needs input",
        State::Done => "is done",
        State::Error => "failed",
        State::Working => "is working",
    }
}

fn deliver(events: &[Event], config: &NotifyConfig) -> Vec<Action> {
    let (title, body) = match events {
        [] => return Vec::new(),
        [one] => {
            let body = if one.detail.is_empty() { one.label.clone() } else { one.detail.clone() };
            (format!("{} {}", one.label, state_text(one.state)), body)
        }
        many => {
            let lines: Vec<String> = many.iter().map(|e| format!("{} {}", e.label, state_text(e.state))).collect();
            (format!("{} agents need a look", many.len()), lines.join("\n"))
        }
    };
    let urgent = events.iter().any(|e| matches!(e.state, State::NeedsInput | State::Error));
    let failed = events.iter().any(|e| e.state == State::Error);
    let mut actions = vec![Action::Desktop { title: title.clone(), body: body.clone() }];
    if config.sound {
        actions.push(Action::Sound { error: failed });
    }
    if !config.ntfy_url.is_empty() {
        let tags = if failed {
            "x"
        } else if urgent {
            "raising_hand"
        } else {
            "white_check_mark"
        };
        actions.push(Action::Ntfy {
            url: config.ntfy_url.clone(),
            title,
            body,
            tags,
            priority: if urgent { "high" } else { "default" },
        });
    }
    actions
}

/// A header value on one line.
fn header(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// Does the work of `action`. Nothing here blocks the UI thread.
fn run(action: Action) {
    match action {
        Action::Badge(count) => crate::native::dock::set_badge(count),
        Action::Desktop { title, body } => {
            std::thread::spawn(move || {
                let _ = crate::plugin_host::notify(&title, &body);
            });
        }
        Action::Sound { error } => {
            std::thread::spawn(move || play(error));
        }
        Action::Ntfy { url, title, body, tags, priority } => {
            std::thread::spawn(move || {
                let title = format!("Title: {}", header(&title));
                let tags = format!("Tags: {tags}");
                let priority = format!("Priority: {priority}");
                let args = ["-fsS", "--max-time", "10", "-H", &title, "-H", &tags, "-H", &priority, "-d", &body, &url];
                match boo_plugin::process::run("curl", &args, None, Duration::from_secs(12)) {
                    Ok(out) if out.success() => {}
                    Ok(out) => eprintln!("boo: ntfy push failed: {}", out.stderr.trim()),
                    Err(error) => eprintln!("boo: ntfy push failed: {error}"),
                }
            });
        }
    }
}

/// Plays the sound and waits for it (on its own thread), so no zombie stays.
fn play(error: bool) {
    #[cfg(target_os = "macos")]
    {
        let file = if error { "Basso" } else { "Glass" };
        let _ = Command::new("afplay").arg(format!("/System/Library/Sounds/{file}.aiff")).status();
    }
    #[cfg(target_os = "windows")]
    let _ = error;
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let id = if error { "dialog-error" } else { "message" };
        if Command::new("canberra-gtk-play").args(["-i", id]).status().is_err() {
            let _ = Command::new("paplay").arg("/usr/share/sounds/freedesktop/stereo/message.oga").status();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(n: u32, state: State) -> AgentRow {
        AgentRow {
            tab: format!("{n:08x}-0000-0000-0000-000000000000").parse().unwrap(),
            handle: format!("t{n}"),
            name: format!("agent{n}"),
            state,
            attention: matches!(state, State::NeedsInput | State::Error),
            detail: String::new(),
        }
    }

    fn quiet() -> Notifier {
        let mut n = Notifier::default();
        n.set_config(NotifyConfig { group_bursts: false, badge: false, ..NotifyConfig::default() });
        n
    }

    fn desktop(actions: &[Action]) -> usize {
        actions.iter().filter(|a| matches!(a, Action::Desktop { .. })).count()
    }

    #[test]
    fn first_observation_is_silent() {
        let mut n = quiet();
        assert!(n.plan(&[row(1, State::NeedsInput)], None, false, Instant::now()).is_empty());
    }

    #[test]
    fn transition_into_needs_input_fires_once() {
        let mut n = quiet();
        let now = Instant::now();
        n.plan(&[row(1, State::Working)], None, false, now);
        let a = n.plan(&[row(1, State::NeedsInput)], None, false, now);
        assert_eq!(desktop(&a), 1);
        assert!(a.iter().any(|x| matches!(x, Action::Sound { error: false })));
        assert!(n.plan(&[row(1, State::NeedsInput)], None, false, now).is_empty());
    }

    #[test]
    fn working_never_fires_and_switches_gate_states() {
        let mut n = quiet();
        n.set_config(NotifyConfig { done: false, group_bursts: false, badge: false, ..NotifyConfig::default() });
        let now = Instant::now();
        n.plan(&[row(1, State::Working)], None, false, now);
        assert!(n.plan(&[row(1, State::Done)], None, false, now).is_empty());
        assert_eq!(desktop(&n.plan(&[row(1, State::Error)], None, false, now)), 1);
    }

    #[test]
    fn focused_tab_in_focused_window_is_skipped() {
        let mut n = quiet();
        let now = Instant::now();
        let r = row(1, State::Working);
        n.plan(std::slice::from_ref(&r), Some(r.tab), true, now);
        assert!(n.plan(&[row(1, State::Done)], Some(r.tab), true, now).is_empty());
        n.plan(&[row(2, State::Working)], Some(r.tab), true, now);
        assert_eq!(desktop(&n.plan(&[row(2, State::Done)], Some(r.tab), true, now)), 1);
    }

    #[test]
    fn only_when_away_stays_quiet_in_a_focused_window() {
        let mut n = quiet();
        n.set_config(NotifyConfig {
            only_when_away: true,
            group_bursts: false,
            badge: false,
            ..NotifyConfig::default()
        });
        let now = Instant::now();
        n.plan(&[row(1, State::Working)], None, true, now);
        assert!(n.plan(&[row(1, State::Done)], None, true, now).is_empty());
        n.plan(&[row(1, State::Working)], None, false, now);
        assert_eq!(desktop(&n.plan(&[row(1, State::Done)], None, false, now)), 1);
    }

    #[test]
    fn master_switch_off_is_silent() {
        let mut n = quiet();
        n.set_config(NotifyConfig { enabled: false, group_bursts: false, badge: false, ..NotifyConfig::default() });
        let now = Instant::now();
        n.plan(&[row(1, State::Working)], None, false, now);
        assert!(n.plan(&[row(1, State::Error)], None, false, now).is_empty());
    }

    #[test]
    fn bursts_merge_into_one_notification() {
        let mut n = Notifier::default();
        n.set_config(NotifyConfig { badge: false, ..NotifyConfig::default() });
        let t0 = Instant::now();
        n.plan(&[row(1, State::Working), row(2, State::Working)], None, false, t0);
        assert!(n.plan(&[row(1, State::Done), row(2, State::Working)], None, false, t0).is_empty());
        assert!(n.next_wake().is_some());
        let rows = [row(1, State::Done), row(2, State::NeedsInput)];
        assert!(n.plan(&rows, None, false, t0 + Duration::from_secs(1)).is_empty());
        let a = n.plan(&rows, None, false, t0 + Duration::from_secs(3));
        assert_eq!(desktop(&a), 1);
        match &a[0] {
            Action::Desktop { title, body } => {
                assert_eq!(title, "2 agents need a look");
                assert!(body.contains("t1 agent1 is done") && body.contains("t2 agent2 needs input"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(n.next_wake(), None);
    }

    #[test]
    fn ntfy_carries_priority_and_is_off_without_url() {
        let mut n = quiet();
        n.set_config(NotifyConfig {
            ntfy_url: "https://ntfy.sh/t".into(),
            group_bursts: false,
            badge: false,
            ..NotifyConfig::default()
        });
        let now = Instant::now();
        n.plan(&[row(1, State::Working)], None, false, now);
        let a = n.plan(&[row(1, State::Error)], None, false, now);
        assert!(a.iter().any(|x| matches!(x, Action::Ntfy { priority: "high", tags: "x", .. })));
        assert!(a.iter().any(|x| matches!(x, Action::Sound { error: true })));
        n.plan(&[row(1, State::Working)], None, false, now);
        let done = n.plan(&[row(1, State::Done)], None, false, now);
        assert!(done.iter().any(|x| matches!(x, Action::Ntfy { priority: "default", .. })));
    }

    #[test]
    fn badge_changes_only_when_the_count_does() {
        let mut n = Notifier::default();
        let now = Instant::now();
        let rows = [row(1, State::NeedsInput), row(2, State::Working)];
        assert_eq!(n.plan(&rows, None, false, now), vec![Action::Badge(1)]);
        assert!(n.plan(&rows, None, false, now).is_empty());
        assert_eq!(n.plan(&[row(2, State::Working)], None, false, now), vec![Action::Badge(0)]);
    }

    #[test]
    fn a_vanished_tab_notifies_again_when_it_returns() {
        let mut n = quiet();
        let now = Instant::now();
        n.plan(&[row(1, State::Working)], None, false, now);
        n.plan(&[], None, false, now);
        // Back as done: no earlier state to compare, so it counts as a change.
        assert_eq!(desktop(&n.plan(&[row(1, State::Done)], None, false, now)), 1);
    }
}
