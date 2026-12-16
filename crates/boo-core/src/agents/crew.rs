//! Agents working together. Every agent tab gets a short handle (`t1`, `t2`,
//! …) that tools, the CLI and the user can type instead of a tab UUID. An
//! agent that starts another one (`new_agent_task`, `boo run`) becomes its
//! parent: when the helper finishes its turn, needs input or exits, Boo types
//! a short report into the parent's prompt, so nobody copies text between tabs.
//!
//! Messages wait in an outbox while the receiving agent is busy or blocked on
//! a prompt, and go out together once it finishes its turn: typing into a
//! working agent would interrupt it, and typing into a permission prompt
//! would answer it. Tabs without a known agent never get typed into (a shell
//! would run the text); their messages are read with `agent_messages`
//! (`boo inbox`).
//!
//! The crew reads the inbox it is handed and changes it only through it
//! (a delivery marks the receiver working, a quit agent is removed); after
//! each inbox change the app calls [`AgentCrew::inbox_changed`], which
//! [`super::Agents::sync`] does.

use super::inbox::{AgentInbox, Event, Item, Presence, State};
use super::kind::AgentKind;
use super::{json_id, parse_id, AgentHost};
use crate::Id;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// A helper's tie to the tab that started it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub parent: Id,
    pub name: String,
}

/// A message waiting for a tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The sender's label (`t3 docs`) or `user`.
    pub from: String,
    /// The state a report is about (`done`, `needs-input`, `error`,
    /// `exited`); None for a message sent on purpose.
    pub state: Option<String>,
    pub text: String,
    /// The sending tab, when it is one.
    pub from_tab: Option<Id>,
}

impl Message {
    pub fn new(from: &str, state: Option<&str>, text: &str) -> Message {
        Message { from: from.to_string(), state: state.map(str::to_string), text: text.to_string(), from_tab: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Delivery {
    Delivered,
    Queued,
}

impl Delivery {
    pub fn raw_value(self) -> &'static str {
        match self {
            Delivery::Delivered => "delivered",
            Delivery::Queued => "queued",
        }
    }
}

/// What happens to a helper's report before it reaches its parent. The
/// boards ([`super::Boards`]) read the card line in it; the crew itself
/// knows nothing of cards.
pub trait ReportGate {
    /// `child` reports `state` (`done`, `needs-input`, `error`, `exited`)
    /// with `text`.
    fn report(&mut self, child: Id, state: &str, text: &str) -> Gate;
}

/// A [`ReportGate`]'s answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// The report goes to the parent as it is.
    Send,
    /// Nobody is woken: the report is kept elsewhere.
    Quiet,
    /// The report is replaced by one `from` someone else (`board`), sent to
    /// the given tab with state `done`.
    Instead { to: Id, from: String, text: String },
}

/// Lets every report through.
impl ReportGate for () {
    fn report(&mut self, _child: Id, _state: &str, _text: &str) -> Gate {
        Gate::Send
    }
}

#[derive(Debug, Default, Clone)]
pub struct AgentCrew {
    handles: BTreeMap<Id, u32>,
    /// The last handle number issued.
    issued: u32,
    /// Child tab → the tab that started it.
    links: BTreeMap<Id, Link>,
    /// Messages for a tab that could not take them yet.
    outbox: BTreeMap<Id, Vec<Message>>,
    last_states: BTreeMap<Id, State>,
    /// Helpers whose turn ended without text → when. Claude Code reports a
    /// turn end twice: OSC 7501 without text, then the hook with the reply.
    /// The report waits for the reply, up to `QUIET_DONE_GRACE`.
    quiet_done: BTreeMap<Id, f64>,
    /// When each agent-to-agent message was sent, per pair of tabs.
    sent_at: BTreeMap<String, Vec<f64>>,
    /// Helpers that have not reported to the inbox yet → checks in a row
    /// that found their shell back in the foreground.
    unstarted: BTreeMap<Id, usize>,
    revision: u64,
}

impl AgentCrew {
    /// Checks in a row that must find a helper's shell back in its foreground.
    pub const START_CHECKS: usize = 3;
    /// How often the app runs `check_starts` while `wants_start_watch`.
    pub const START_CHECK_INTERVAL: f64 = 3.0;
    pub const MAX_REPORT_LENGTH: usize = 4000;
    /// Two agents may message each other this often per `MESSAGE_WINDOW`;
    /// more looks like a loop and needs the user.
    pub const MAX_MESSAGES: usize = 8;
    pub const MESSAGE_WINDOW: f64 = 600.0;
    /// Longest helper name `short_name` makes.
    pub const SHORT_NAME_LIMIT: usize = 40;
    /// Lines of a helper's terminal sent with an unreported exit.
    pub const SCREEN_TAIL_LINES: usize = 10;
    /// Seconds a turn end without text waits for its reply before the
    /// parent hears "Finished its turn.".
    pub const QUIET_DONE_GRACE: f64 = 5.0;

    pub fn new() -> Self {
        Self::default()
    }

    /// Bumped on every change, as the app's `agentCrewChanged` notification.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn changed(&mut self) {
        self.revision += 1;
    }

    pub fn handles(&self) -> &BTreeMap<Id, u32> {
        &self.handles
    }

    pub fn links(&self) -> &BTreeMap<Id, Link> {
        &self.links
    }

    pub fn outbox(&self) -> &BTreeMap<Id, Vec<Message>> {
        &self.outbox
    }

    /// The app runs `check_starts` every `START_CHECK_INTERVAL` while this is true.
    pub fn wants_start_watch(&self) -> bool {
        !self.unstarted.is_empty()
    }

    /// `t3`; issued on first use and never reused in this app session.
    pub fn handle(&mut self, tab: Id) -> String {
        let number = match self.handles.get(&tab) {
            Some(number) => *number,
            None => {
                self.issued += 1;
                self.handles.insert(tab, self.issued);
                self.issued
            }
        };
        format!("t{number}")
    }

    /// `t3 fix-tests`: handle plus task name (or tab title).
    pub fn label(&mut self, tab: Id, inbox: &AgentInbox, host: &dyn AgentHost) -> String {
        let handle = self.handle(tab);
        let name = self.name(tab, inbox, host);
        if name.is_empty() {
            handle
        } else {
            format!("{handle} {name}")
        }
    }

    /// A tab from `parent`, `t3`, `3` or a tab UUID; `caller` resolves `parent`.
    pub fn resolve(&self, reference: &str, caller: Option<Id>) -> Option<Id> {
        let lowered = reference.trim_matches([' ', '\t']).to_lowercase();
        if lowered == "parent" {
            return caller.and_then(|caller| self.links.get(&caller)).map(|link| link.parent);
        }
        if let Some(id) = parse_id(reference) {
            return Some(id);
        }
        let digits = lowered.strip_prefix('t').unwrap_or(&lowered);
        let number: u32 = digits.parse().ok()?;
        self.handles.iter().find(|(_, handle)| **handle == number).map(|(tab, _)| *tab)
    }

    /// Whether `tab` is a linked agent that runs: it reports to Boo, or it
    /// was just started and has not reported yet.
    pub fn is_running(&self, tab: Id, inbox: &AgentInbox) -> bool {
        self.links.contains_key(&tab) && (inbox.items.contains_key(&tab) || self.unstarted.contains_key(&tab))
    }

    pub fn link(&mut self, child: Id, parent: Id, name: &str, inbox: &AgentInbox) {
        self.relink(child, parent, name);
        if !inbox.items.contains_key(&child) {
            self.unstarted.insert(child, 0);
        }
    }

    /// Ties `child` to `parent` again after a restart, without watching for
    /// its start: a helper that is not resumed must not report as exited.
    /// The root of `tab`'s crew: the agent that started its chain of
    /// helpers, or `tab` itself when nothing started it.
    pub fn root(&self, tab: Id) -> Id {
        let mut current = tab;
        // Bounded: links never form a cycle, but a bad restore must not hang.
        for _ in 0..=self.links.len() {
            match self.links.get(&current) {
                Some(link) if link.parent != tab => current = link.parent,
                _ => break,
            }
        }
        current
    }

    /// The handle of a tab that has one (`t3`), without issuing a new one.
    pub fn known_handle(&self, tab: Id) -> Option<String> {
        self.handles.get(&tab).map(|number| format!("t{number}"))
    }

    pub fn relink(&mut self, child: Id, parent: Id, name: &str) {
        self.handle(parent);
        self.handle(child);
        self.links.insert(child, Link { parent, name: name.to_string() });
        self.changed();
    }

    /// The helpers `parent` started, in handle order.
    /// The helper of `lead` that a card's owner names: a handle (`t4`), or
    /// the name it was started with (`developer`), the newest first.
    pub fn member_named(&self, lead: Id, owner: &str) -> Option<Id> {
        let owner = owner.trim();
        if is_handle(owner) {
            return self.resolve(owner, None);
        }
        self.children(lead).into_iter().rev().find(|child| self.links.get(child).is_some_and(|link| link.name == owner))
    }

    pub fn children(&self, parent: Id) -> Vec<Id> {
        let mut children: Vec<Id> =
            self.links.iter().filter(|(_, link)| link.parent == parent).map(|(child, _)| *child).collect();
        children.sort_by_key(|child| self.handles.get(child).copied().unwrap_or(0));
        children
    }

    /// A tab title without the status glyphs agents put in front of it
    /// (Claude's `✳`, spinner frames), so names read the same in every state.
    pub fn display_name(title: &str) -> String {
        title.trim_start_matches(|character: char| !character.is_alphanumeric()).to_string()
    }

    /// Whether `title` is the command line that started the `agent` harness
    /// (`claude --resume 7f3a…`): a shell puts that in the tab title until
    /// the agent sets its own, and it names no task.
    pub fn is_launch_line(title: &str, agent: &str) -> bool {
        let title = title.trim();
        let (program, rest) = title.split_once(char::is_whitespace).unwrap_or((title, ""));
        let program = program.rsplit(['/', '\\']).next().unwrap_or(program);
        let rest = rest.trim_start();
        !agent.is_empty()
            && program.eq_ignore_ascii_case(agent)
            && (rest.is_empty() || rest.starts_with(['-', '"', '\'']))
    }

    /// A helper's name from its prompt: the first sentence of its first
    /// line, cut at a word after `limit` characters.
    pub fn short_name(prompt: &str, limit: usize) -> String {
        let mut line = prompt.split(is_newline).find(|line| !line.is_empty()).unwrap_or("");
        // The first sentence names the job; the rest is how to do it.
        // `calc.py` and `add()` keep their dots: a sentence ends at ". ".
        if let Some(end) = line.find(". ") {
            line = &line[..end];
        }
        let trimmed = line.trim_matches(is_space);
        if trimmed.chars().count() <= limit {
            return trimmed.to_string();
        }
        let cut_end = trimmed.char_indices().nth(limit).map(|(index, _)| index).unwrap_or(trimmed.len());
        let cut = &trimmed[..cut_end];
        let words = cut.rfind(' ').map(|space| &cut[..space]).unwrap_or(cut);
        format!("{}…", words.trim_matches(|character: char| is_space(character) || is_punctuation(character)))
    }

    /// What the crew calls a tab: the name it was started with, else its
    /// title without status glyphs. A plain shell
    /// (someone running `boo send`) is "shell": its title is the last command.
    pub fn name(&self, tab: Id, inbox: &AgentInbox, host: &dyn AgentHost) -> String {
        if let Some(name) = self.links.get(&tab).map(|link| link.name.clone()) {
            return name;
        }
        let title = host.locate(tab).map(|location| location.title);
        if !inbox.items.contains_key(&tab) {
            return if title.is_none() { String::new() } else { "shell".to_string() };
        }
        let agent = inbox.items.get(&tab).map(|item| item.agent.as_str()).unwrap_or_default();
        title
            .map(|title| Self::display_name(&title))
            .filter(|title| !Self::is_launch_line(title, agent))
            .unwrap_or_default()
    }

    /// Crew columns for `agent_inbox` rows.
    pub fn fields(&mut self, tab: Id, inbox: &AgentInbox, host: &dyn AgentHost) -> Map<String, Value> {
        let handle = self.handle(tab);
        let name = self.name(tab, inbox, host);
        let children: Vec<String> = self.children(tab).into_iter().map(|child| self.handle(child)).collect();
        let queued = self.outbox.get(&tab).map(Vec::len).unwrap_or(0);
        let parent = self.links.get(&tab).map(|link| link.parent).map(|parent| self.handle(parent));
        let mut fields = Map::new();
        fields.insert("handle".into(), json!(handle));
        fields.insert("name".into(), json!(name));
        fields.insert("children".into(), json!(children));
        fields.insert("queued".into(), json!(queued));
        fields.insert("parent".into(), json!(parent));
        fields
    }

    /// The text typed into the receiver's prompt.
    pub fn envelope(messages: &[Message]) -> String {
        messages
            .iter()
            .map(|message| {
                let state = message.state.as_ref().map(|state| format!(" state=\"{state}\"")).unwrap_or_default();
                format!("<boo from=\"{}\"{state}>\n{}\n</boo>", message.from, message.text)
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Sends `text` to `to`, now if it can take it, else when it next
    /// finishes a turn. `from` None is the user.
    pub fn send(
        &mut self,
        to: Id,
        from: Option<Id>,
        text: &str,
        state: Option<&str>,
        inbox: &mut AgentInbox,
        host: &mut dyn AgentHost,
    ) -> Delivery {
        let label = match from {
            Some(from) => self.label(from, inbox, host),
            None => "user".to_string(),
        };
        let message = Message { from: label, state: state.map(str::to_string), text: text.to_string(), from_tab: from };
        self.deliver(to, message, inbox, host)
    }

    /// Queues a message for `to` and delivers it if `to` can take it now.
    fn deliver(&mut self, to: Id, message: Message, inbox: &mut AgentInbox, host: &mut dyn AgentHost) -> Delivery {
        self.outbox.entry(to).or_default().push(message);
        self.changed();
        if self.flush(to, inbox, host) {
            Delivery::Delivered
        } else {
            Delivery::Queued
        }
    }

    /// Hands queued messages to `tab` when its agent waits at its prompt.
    fn flush(&mut self, tab: Id, inbox: &mut AgentInbox, host: &mut dyn AgentHost) -> bool {
        let Some(messages) = self.outbox.get(&tab).filter(|messages| !messages.is_empty()).cloned() else {
            return false;
        };
        let Some(item) = inbox.items.get(&tab) else { return false };
        if !matches!(item.state, State::Done | State::Error) || !Self::accepts_typing(item) {
            return false;
        }
        let agent = item.agent.clone();
        match inbox.presence(tab, host) {
            // The message would join what the user is writing, and go with it.
            Presence::Foreground if host.has_draft(tab) => return false,
            Presence::Foreground => {}
            // Suspended or running a program: typing would go to the wrong process.
            Presence::Background => return false,
            // Quit without a SessionEnd: the next inbox change reports it exited.
            Presence::Gone => {
                inbox.remove(tab);
                return false;
            }
        }
        if !host.type_text(tab, &Self::envelope(&messages)) {
            return false;
        }
        self.outbox.remove(&tab);
        for message in messages.iter().filter(|message| message.state.is_some()) {
            if let Some(from) = message.from_tab {
                inbox.mark_seen(from);
            }
        }
        // The receiver shows as working right away.
        let now = host.now();
        inbox.apply(tab, Event::new("working").agent(&agent), now, host);
        self.changed();
        true
    }

    /// Whether the tab runs a coding agent that reads typed messages; a
    /// script that reports its state with `boo status` gets them from `boo inbox`.
    fn accepts_typing(item: &Item) -> bool {
        AgentKind::from_ipc_name(&item.agent).is_some()
    }

    /// Drops the reports from `child` that wait for `caller`: `boo wait`
    /// already handed it that answer, and typing it in again costs the caller
    /// a turn. Messages the child sent on purpose stay. The number dropped.
    pub fn collected(&mut self, child: Id, caller: Id) -> usize {
        let Some(messages) = self.outbox.get(&caller) else { return 0 };
        let count = messages.len();
        let kept: Vec<Message> = messages
            .iter()
            .filter(|message| message.from_tab != Some(child) || message.state.is_none())
            .cloned()
            .collect();
        if kept.len() == count {
            return 0;
        }
        let dropped = count - kept.len();
        if kept.is_empty() {
            self.outbox.remove(&caller);
        } else {
            self.outbox.insert(caller, kept);
        }
        self.changed();
        dropped
    }

    /// Reads and clears messages that wait for `tab` (for tabs without an agent).
    pub fn take_messages(&mut self, tab: Id) -> Vec<Message> {
        let messages = self.outbox.remove(&tab).unwrap_or_default();
        if !messages.is_empty() {
            self.changed();
        }
        messages
    }

    /// Reports helpers' state changes to their parents and flushes outboxes
    /// of agents that just finished a turn. Call after every inbox change.
    pub fn inbox_changed(&mut self, inbox: &mut AgentInbox, host: &mut dyn AgentHost, gate: &mut dyn ReportGate) {
        let mut items: Vec<Item> = inbox.items.values().cloned().collect();
        items.sort_by(|a, b| a.updated_at.total_cmp(&b.updated_at));
        for item in &items {
            self.handle(item.tab_id);
            self.unstarted.remove(&item.tab_id);
        }
        let mut ready = false;
        for item in &items {
            let tab = item.tab_id;
            let previous = self.last_states.get(&tab).copied();
            let text = item.reply.as_deref().or(item.message.as_deref());
            if previous == Some(item.state) {
                // The reply to a quiet turn end arrived.
                if let (Some(text), true) = (text, item.state == State::Done && self.quiet_done.contains_key(&tab)) {
                    self.quiet_done.remove(&tab);
                    if self.links.contains_key(&tab) {
                        self.report(tab, "done", text, inbox, host, gate);
                    }
                }
                continue;
            }
            if item.state != State::Done {
                self.quiet_done.remove(&tab);
            }
            if matches!(item.state, State::Done | State::Error)
                && self.outbox.get(&tab).is_some_and(|messages| !messages.is_empty())
            {
                ready = true;
            }
            if !self.links.contains_key(&tab) {
                continue;
            }
            match item.state {
                // First seen idle: the session just started (`start` event), no turn to report.
                State::Done if previous.is_none() && text.is_none() => {}
                State::Done => match text {
                    Some(text) => {
                        self.quiet_done.remove(&tab);
                        self.report(tab, "done", text, inbox, host, gate);
                    }
                    None => {
                        self.quiet_done.insert(tab, host.now());
                    }
                },
                State::NeedsInput => {
                    let ask = item.message.as_deref().unwrap_or("Waiting for input.");
                    let text = format!("{ask}\nAnswer with send_message to {}, or ask the user.", self.handle(tab));
                    self.report(tab, "needs-input", &text, inbox, host, gate);
                }
                State::Error => {
                    let text = item.message.as_deref().unwrap_or("Stopped with an error.");
                    self.report(tab, "error", text, inbox, host, gate);
                }
                State::Working => {}
            }
        }
        let gone: Vec<Id> =
            self.last_states.keys().filter(|tab| !items.iter().any(|item| item.tab_id == **tab)).copied().collect();
        for tab in gone {
            self.ended(tab, inbox, host, gate);
        }
        self.last_states = items.iter().map(|item| (item.tab_id, item.state)).collect();
        if ready {
            // After this inbox update: a delivery marks the receiver working.
            self.flush_all(inbox, host);
        }
    }

    /// Reports the quiet turn ends whose reply did not come within
    /// `QUIET_DONE_GRACE`; a turn that started again drops its own.
    pub(super) fn report_quiet(&mut self, inbox: &mut AgentInbox, host: &mut dyn AgentHost, gate: &mut dyn ReportGate) {
        let now = host.now();
        let due: Vec<Id> = self
            .quiet_done
            .iter()
            .filter(|(_, since)| now - **since >= Self::QUIET_DONE_GRACE)
            .map(|(tab, _)| *tab)
            .collect();
        for tab in due {
            self.quiet_done.remove(&tab);
            let done = inbox.items.get(&tab).is_some_and(|item| item.state == State::Done);
            if done && self.links.contains_key(&tab) {
                self.report(tab, "done", "Finished its turn.", inbox, host, gate);
            }
        }
    }

    /// Delivers every waiting message whose receiver can take it now.
    pub(super) fn flush_all(&mut self, inbox: &mut AgentInbox, host: &mut dyn AgentHost) {
        let tabs: Vec<Id> = self.outbox.keys().copied().collect();
        for tab in tabs {
            self.flush(tab, inbox, host);
        }
    }

    /// Sends `child`'s report to its parent, through `gate`.
    fn report(
        &mut self,
        child: Id,
        state: &str,
        text: &str,
        inbox: &mut AgentInbox,
        host: &mut dyn AgentHost,
        gate: &mut dyn ReportGate,
    ) {
        let Some(parent) = self.links.get(&child).map(|link| link.parent) else { return };
        match gate.report(child, state, text) {
            Gate::Send => {
                self.send(parent, Some(child), &Self::trimmed(text), Some(state), inbox, host);
            }
            Gate::Quiet => {}
            Gate::Instead { to, from, text } => {
                let message = Message { from, state: Some("done".into()), text: Self::trimmed(&text), from_tab: None };
                self.deliver(to, message, inbox, host);
            }
        }
    }

    /// An agent quit or its tab closed.
    fn ended(&mut self, tab: Id, inbox: &mut AgentInbox, host: &mut dyn AgentHost, gate: &mut dyn ReportGate) {
        if let Some(parent) = self.links.get(&tab).map(|link| link.parent) {
            if host.locate(tab).is_some() || inbox.items.contains_key(&parent) {
                self.report(tab, "exited", "The agent exited.", inbox, host, gate);
            }
        }
        self.quiet_done.remove(&tab);
        // Messages for the exited agent would reach the next agent started in its tab.
        if self.outbox.remove(&tab).is_some() {
            self.changed();
        }
        if host.locate(tab).is_none() {
            self.tab_closed(tab, host);
        }
    }

    /// A tab closed: its helpers close with it.
    pub fn tab_closed(&mut self, tab: Id, host: &mut dyn AgentHost) {
        let helpers = self.children(tab);
        self.forget(tab);
        for helper in helpers {
            if host.locate(helper).is_some() {
                host.close_tab(helper);
            }
        }
    }

    /// Closes a helper `caller` started, once it is done with it.
    pub fn close_helper(&mut self, helper: Id, caller: Id, inbox: &AgentInbox, host: &mut dyn AgentHost) -> Value {
        if helper == caller {
            return json!({ "ok": false, "error": "that is your own tab" });
        }
        if host.locate(helper).is_none() {
            return json!({ "ok": false, "error": format!("no open tab {helper}") });
        }
        let name = self.label(helper, inbox, host);
        if self.links.get(&helper).map(|link| link.parent) != Some(caller) {
            return json!({ "ok": false, "error": format!("{name} was not started by you") });
        }
        host.close_tab(helper);
        // The caller closed it: no "exited" report back to the caller.
        self.tab_closed(helper, host);
        json!({ "ok": true, "closed": name })
    }

    /// Drops a closed tab: its links, its children's links to it and its outbox.
    pub fn forget(&mut self, tab: Id) {
        self.links.remove(&tab);
        for child in self.children(tab) {
            self.links.remove(&child);
        }
        self.outbox.remove(&tab);
        let key = tab.to_string();
        self.sent_at.retain(|pair, _| !pair.contains(&key));
        self.handles.remove(&tab);
        self.last_states.remove(&tab);
        self.quiet_done.remove(&tab);
        self.unstarted.remove(&tab);
        self.changed();
    }

    /// A helper whose agent ended before it ever reported to the inbox (it
    /// crashed at launch, a bad flag, a missing binary) sends no hook event,
    /// so it never ends in the inbox. Once its shell is back in the
    /// foreground for `START_CHECKS` checks in a row, the parent hears it
    /// exited, with the terminal's last lines to show why. The link stays: a
    /// later start reports as usual.
    pub fn check_starts(&mut self, inbox: &mut AgentInbox, host: &mut dyn AgentHost, gate: &mut dyn ReportGate) {
        let unstarted: Vec<(Id, usize)> = self.unstarted.iter().map(|(tab, count)| (*tab, *count)).collect();
        for (child, count) in unstarted {
            if !self.links.contains_key(&child) || inbox.items.contains_key(&child) {
                self.unstarted.remove(&child);
                continue;
            }
            // Not at its shell, or unknown (a tab moving between windows): start over.
            if host.locate(child).is_none() || host.at_shell(child) != Some(true) {
                self.unstarted.insert(child, 0);
                continue;
            }
            if count + 1 < Self::START_CHECKS {
                self.unstarted.insert(child, count + 1);
                continue;
            }
            self.unstarted.remove(&child);
            let screen = host.read_recent(child, Self::SCREEN_TAIL_LINES);
            let text = Self::exited_unreported(screen.as_deref());
            self.report(child, "exited", &text, inbox, host, gate);
        }
    }

    pub fn exited_unreported(screen: Option<&str>) -> String {
        let text = "The agent exited before it reported to Boo; it may not have started.";
        match screen.map(str::trim).filter(|screen| !screen.is_empty()) {
            Some(screen) => format!("{text}\nLast lines of its terminal:\n{screen}"),
            None => text.to_string(),
        }
    }

    /// Records a message from `from` to `to`; false when that pair is over the limit.
    fn allow_message(&mut self, from: Id, to: Id, now: f64) -> bool {
        let mut pair = [from.to_string(), to.to_string()];
        pair.sort();
        let key = pair.join("|");
        let cutoff = now - Self::MESSAGE_WINDOW;
        let mut times: Vec<f64> = self
            .sent_at
            .get(&key)
            .map(|times| times.iter().copied().filter(|at| *at > cutoff).collect())
            .unwrap_or_default();
        let allowed = times.len() < Self::MAX_MESSAGES;
        if allowed {
            times.push(now);
        }
        self.sent_at.insert(key, times);
        allowed
    }

    /// `text` trimmed, cut at `MAX_REPORT_LENGTH` characters.
    pub fn trimmed(text: &str) -> String {
        let text = text.trim();
        match text.char_indices().nth(Self::MAX_REPORT_LENGTH) {
            Some((end, _)) => format!("{}\n… (truncated; read_pane shows the rest)", &text[..end]),
            None => text.to_string(),
        }
    }

    /// `agent_send {tab_id, text}`, `agent_messages`, `agent_collected
    /// {tab_id}` and `agent_close {tab_id}`; None for other commands.
    /// `tab_id` is a tab UUID: the app resolves handles and `parent` with
    /// `resolve` first. `caller` is the tab the command came from.
    pub fn handle_socket_command(
        &mut self,
        cmd: &str,
        json: &Map<String, Value>,
        caller: Option<Id>,
        inbox: &mut AgentInbox,
        host: &mut dyn AgentHost,
    ) -> Option<Value> {
        let reply = match cmd {
            "agent_send" => self.agent_send(json, caller, inbox, host),
            "agent_collected" => {
                let (Some(caller), Some(child)) = (caller, json_id(json.get("tab_id"))) else {
                    return Some(json!({ "ok": false, "error": "needs tab_id, inside a Boo terminal" }));
                };
                inbox.mark_seen(child);
                json!({ "ok": true, "dropped": self.collected(child, caller) })
            }
            "agent_close" => {
                let Some(caller) = caller else {
                    return Some(json!({ "ok": false, "error": "run this inside a Boo terminal" }));
                };
                let Some(helper) = json_id(json.get("tab_id")) else {
                    return Some(json!({ "ok": false, "error": "missing tab_id (a handle like t3)" }));
                };
                self.close_helper(helper, caller, inbox, host)
            }
            "agent_messages" => {
                let Some(caller) = caller else {
                    return Some(json!({ "ok": false, "error": "run this inside a Boo terminal" }));
                };
                let messages: Vec<Value> = self
                    .take_messages(caller)
                    .into_iter()
                    .map(|message| json!({ "from": message.from, "state": message.state, "text": message.text }))
                    .collect();
                json!({ "ok": true, "handle": self.handle(caller), "messages": messages })
            }
            _ => return None,
        };
        Some(reply)
    }

    fn agent_send(
        &mut self,
        json: &Map<String, Value>,
        caller: Option<Id>,
        inbox: &mut AgentInbox,
        host: &mut dyn AgentHost,
    ) -> Value {
        let Some(to) = json_id(json.get("tab_id")) else {
            return json!({ "ok": false, "error": "missing tab_id (a handle like t3, parent, or a tab UUID)" });
        };
        if Some(to) == caller {
            return json!({ "ok": false, "error": "that is your own tab" });
        }
        if host.locate(to).is_none() {
            let shown = json.get("to").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| to.to_string());
            return json!({ "ok": false, "error": format!("no open tab {shown}") });
        }
        let Some(text) = json.get("text").and_then(Value::as_str).filter(|text| !text.trim().is_empty()) else {
            return json!({ "ok": false, "error": "text is empty" });
        };
        if let Some(caller) = caller {
            let now = host.now();
            if !self.allow_message(caller, to, now) {
                let label = self.label(to, inbox, host);
                let error = format!(
                    "{} messages between you and {label} in {} minutes; this looks like a loop. Stop and ask the user.",
                    Self::MAX_MESSAGES,
                    (Self::MESSAGE_WINDOW / 60.0) as i64
                );
                return json!({ "ok": false, "error": error });
            }
        }
        let delivery = self.send(to, caller, text, None, inbox, host);
        json!({ "ok": true, "status": delivery.raw_value(), "to": self.label(to, inbox, host) })
    }
}

fn is_newline(character: char) -> bool {
    matches!(character, '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// Foundation's `.whitespaces`: spaces and tabs, not newlines.
fn is_space(character: char) -> bool {
    character.is_whitespace() && !is_newline(character)
}

/// Unicode punctuation (category P), as Foundation's `.punctuationCharacters`;
/// ASCII symbols like `$` or `+` are not punctuation.
fn is_punctuation(character: char) -> bool {
    if character.is_ascii() {
        return character.is_ascii_punctuation() && !"$+<=>^`|~".contains(character);
    }
    matches!(
        character,
        '¡' | '§' | '«' | '¶' | '·' | '»' | '¿' | '‐'..='‧' | '‰'..='‾' | '、' | '。' | '「' | '」' | '『' | '』'
    )
}

/// Whether `owner` is an agent handle like `t4` rather than a member name.
pub fn is_handle(owner: &str) -> bool {
    owner
        .trim()
        .strip_prefix(['t', 'T'])
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
#[path = "crew_tests.rs"]
mod tests;
