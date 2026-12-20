//! Agent notifications when an agent starts waiting, finishes or fails.
//!
//! - Away (no Boo window focused): a desktop notification. Where the system
//!   plays its sound (the macOS notification center), Boo plays none of its own.
//! - Focused: no banner. Boo plays its sound and toasts which agent it was for.
//! - The dock badge counts waiting agents either way.
//!
//! The GUI already reads the agent rows each frame. [`Notifier::observe`] diffs
//! their states per tab and plans [`Action`]s; planning is pure, and only
//! [`run`] touches the system (off the UI thread, except the dock badge).

use std::collections::HashMap;
#[cfg(not(windows))]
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
        }
    }

    /// Reads the settings into `self`.
    pub fn update_from(&mut self, s: &AppSettings<MemoryStore>) {
        self.enabled = s.activity_notifications_enabled();
        self.needs_input = s.notify_agent_needs_input();
        self.done = s.notify_agent_done();
        self.error = s.notify_agent_error();
        self.sound = s.notify_sound();
        self.badge = s.notify_dock_badge();
        self.only_when_away = s.notify_only_when_away();
        self.group_bursts = s.notification_group_bursts();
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
    pub tab: Id,
    pub name: String,
    pub handle: String,
    pub state: State,
    pub detail: String,
}

impl Event {
    /// Handle and name, for a line in a burst.
    fn label(&self) -> String {
        if self.handle.is_empty() {
            self.name.clone()
        } else {
            format!("{} {}", self.handle, self.name)
        }
    }
}

/// Something to do for the user.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// A desktop notification; `sound` asks for its sound (`error` picks
    /// which, where Boo plays it itself).
    Desktop {
        title: String,
        body: String,
        sound: bool,
        error: bool,
    },
    /// Boo's own sound, while a window is focused.
    Sound {
        error: bool,
    },
    /// The in-app notice that names the agent a sound is for.
    Indicator(Notice),
    Badge(usize),
}

/// What the in-app indicator says, and the tab its Show button opens.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub text: String,
    pub error: bool,
    pub tab: Id,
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
    /// Returns the in-app indicator to show: the caller toasts it.
    pub fn observe(&mut self, rows: &[AgentRow], focused_tab: Option<Id>, window_focused: bool) -> Option<Notice> {
        let mut indicator = None;
        for action in self.plan(rows, focused_tab, window_focused, Instant::now()) {
            match action {
                Action::Indicator(notice) => indicator = Some(notice),
                action => run(action),
            }
        }
        indicator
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
            let (name, handle) = (row.name.clone(), row.handle.clone());
            self.pending.push(Event { tab: row.tab, name, handle, state: row.state, detail: row.detail.clone() });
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
            actions.extend(deliver(&events, &self.config, window_focused));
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

/// The body of a lone notification whose agent said nothing: its handle
/// and what it wants.
fn next_step(handle: &str, state: State) -> String {
    let who = if handle.is_empty() { "The agent".to_string() } else { format!("Agent {handle}") };
    match state {
        State::NeedsInput => format!("{who} waits for your answer."),
        State::Done => format!("{who} finished its turn."),
        State::Error => format!("{who} stopped with an error."),
        State::Working => format!("{who} is working."),
    }
}

/// One notice per batch of events: a banner while away, or a sound and an
/// indicator while a window is focused. Never both, so one sound plays.
fn deliver(events: &[Event], config: &NotifyConfig, window_focused: bool) -> Vec<Action> {
    let (title, body) = match events {
        [] => return Vec::new(),
        // The title names the agent and what happened; the body adds what
        // it said, or else who it is and what to do: never the title again.
        [one] => {
            let said = !one.detail.is_empty() && !one.detail.eq_ignore_ascii_case(&one.name);
            let body = if said { one.detail.clone() } else { next_step(&one.handle, one.state) };
            (format!("{} {}", one.name, state_text(one.state)), body)
        }
        many => {
            let lines: Vec<String> = many.iter().map(|e| format!("{} {}", e.label(), state_text(e.state))).collect();
            (format!("{} agents need a look", many.len()), lines.join("\n"))
        }
    };
    let error = events.iter().any(|e| e.state == State::Error);
    if !window_focused {
        return vec![Action::Desktop { title, body, sound: config.sound, error }];
    }
    let text = match events {
        [one] => format!("{} {}", one.label(), state_text(one.state)),
        many => format!("{}: {}", title, many.iter().map(Event::label).collect::<Vec<_>>().join(", ")),
    };
    // Show opens the first agent that waits or failed, else the first one.
    let first = events.iter().find(|e| e.state != State::Done).unwrap_or(&events[0]);
    let mut actions = vec![Action::Indicator(Notice { text, error, tab: first.tab })];
    if config.sound {
        actions.push(Action::Sound { error });
    }
    actions
}

/// Does the work of `action`. Nothing here blocks the UI thread.
fn run(action: Action) {
    match action {
        Action::Badge(count) => crate::native::dock::set_badge(count),
        Action::Desktop { title, body, sound, error } => {
            std::thread::spawn(move || {
                // The system plays the banner's sound where it can: then Boo plays none.
                let system = crate::native::notify::send_with_sound(&title, &body, sound).unwrap_or(false);
                if sound && !system {
                    play(error);
                }
            });
        }
        Action::Sound { error } => {
            std::thread::spawn(move || play(error));
        }
        // The app toasts it: see [`Notifier::observe`].
        Action::Indicator(_) => {}
    }
}

/// Plays the sound and waits for it (on its own thread), so no zombie stays.
fn play(error: bool) {
    #[cfg(target_os = "macos")]
    {
        let file = if error { "Basso" } else { "Glass" };
        let _ = boo_core::process::command("afplay").arg(format!("/System/Library/Sounds/{file}.aiff")).status();
    }
    #[cfg(target_os = "windows")]
    let _ = error;
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let id = if error { "dialog-error" } else { "message" };
        if boo_core::process::command("canberra-gtk-play").args(["-i", id]).status().is_err() {
            let _ =
                boo_core::process::command("paplay").arg("/usr/share/sounds/freedesktop/stereo/message.oga").status();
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
        assert!(a.iter().any(|x| matches!(x, Action::Desktop { sound: true, error: false, .. })));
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
        let a = n.plan(&[row(2, State::Done)], Some(r.tab), true, now);
        assert!(a.iter().any(|x| matches!(x, Action::Indicator(_))));
    }

    #[test]
    fn one_sound_per_notice_banner_away_and_toast_when_focused() {
        let mut n = quiet();
        let now = Instant::now();
        // Away: the banner alone, and it asks for the sound.
        n.plan(&[row(1, State::Working)], None, false, now);
        let away = n.plan(&[row(1, State::NeedsInput)], None, false, now);
        assert_eq!(
            away,
            vec![Action::Desktop {
                title: "agent1 needs input".into(),
                body: "Agent t1 waits for your answer.".into(),
                sound: true,
                error: false,
            }]
        );
        // Focused: no banner; Boo's sound and an indicator naming the agent.
        n.plan(&[row(1, State::Working)], None, true, now);
        let focused = n.plan(&[row(1, State::Error)], None, true, now);
        assert_eq!(
            focused,
            vec![
                Action::Indicator(Notice {
                    text: "t1 agent1 failed".into(),
                    error: true,
                    tab: row(1, State::Error).tab
                }),
                Action::Sound { error: true },
            ]
        );
        // Sound off: the indicator stays.
        n.set_config(NotifyConfig { sound: false, group_bursts: false, badge: false, ..NotifyConfig::default() });
        n.plan(&[row(1, State::Working)], None, true, now);
        let silent = n.plan(&[row(1, State::Done)], None, true, now);
        let tab = row(1, State::Done).tab;
        assert_eq!(silent, vec![Action::Indicator(Notice { text: "t1 agent1 is done".into(), error: false, tab })]);
    }

    #[test]
    fn a_burst_shows_the_agent_that_waits() {
        let mut n = Notifier::default();
        n.set_config(NotifyConfig { badge: false, sound: false, ..NotifyConfig::default() });
        let t0 = Instant::now();
        n.plan(&[row(1, State::Working), row(2, State::Working)], None, true, t0);
        let rows = [row(1, State::Done), row(2, State::NeedsInput)];
        n.plan(&rows, None, true, t0);
        match n.plan(&rows, None, true, t0 + Duration::from_secs(3)).as_slice() {
            [Action::Indicator(notice)] => {
                assert_eq!(notice.text, "2 agents need a look: t1 agent1, t2 agent2");
                assert_eq!(notice.tab, rows[1].tab);
            }
            other => panic!("{other:?}"),
        }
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
            Action::Desktop { title, body, .. } => {
                assert_eq!(title, "2 agents need a look");
                assert!(body.contains("t1 agent1 is done") && body.contains("t2 agent2 needs input"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(n.next_wake(), None);
    }

    #[test]
    fn a_failure_plays_the_error_sound() {
        let mut n = quiet();
        n.set_config(NotifyConfig { group_bursts: false, badge: false, ..NotifyConfig::default() });
        let now = Instant::now();
        n.plan(&[row(1, State::Working)], None, false, now);
        let a = n.plan(&[row(1, State::Error)], None, true, now);
        assert!(a.iter().any(|x| matches!(x, Action::Sound { error: true })));
        n.plan(&[row(1, State::Working)], None, true, now);
        let done = n.plan(&[row(1, State::Done)], None, true, now);
        assert!(done.iter().any(|x| matches!(x, Action::Sound { error: false })));
        // Away, the banner carries the error.
        n.plan(&[row(1, State::Working)], None, false, now);
        let away = n.plan(&[row(1, State::Error)], None, false, now);
        assert!(away.iter().any(|x| matches!(x, Action::Desktop { error: true, .. })));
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

    #[test]
    fn a_lone_notification_never_repeats_its_title() {
        let lone = |row: AgentRow| {
            let mut n = quiet();
            let mut before = row.clone();
            before.state = State::Working;
            n.plan(&[before], None, false, Instant::now());
            match n.plan(&[row], None, false, Instant::now()).into_iter().next() {
                Some(Action::Desktop { title, body, .. }) => (title, body),
                other => panic!("{other:?}"),
            }
        };
        // Silent: the body says who it is.
        let (title, body) = lone(row(1, State::Done));
        assert_eq!((title.as_str(), body.as_str()), ("agent1 is done", "Agent t1 finished its turn."));
        // A reply that only repeats the name counts as silent.
        let mut echo = row(1, State::Done);
        echo.detail = "Agent1".into();
        assert_eq!(lone(echo).1, "Agent t1 finished its turn.");
        // A reply is the body.
        let mut said = row(2, State::NeedsInput);
        said.detail = "Which branch?".into();
        assert_eq!(lone(said), ("agent2 needs input".into(), "Which branch?".into()));
    }
}
