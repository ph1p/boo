//! The rules at run time (Swift's `RuleEngine`, `OutputRuleMatcher`,
//! `OutputLineSplitter` and `CaptureTemplate`): which context rules a tab
//! entered, which output lines matched, cooldowns, the loop guard and the
//! `sendText` approvals. Pure: the caller passes the time and the bytes, and
//! performs the [`Firing`]s it gets back.

use crate::pane::TabState;
use crate::remote::RemoteSessionType;
use crate::rules::{matching_action_rules, profile_matches, ProfileMatch, Rule, RuleContext, RuleSet, TriggerAction};
use crate::Id;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::SystemTime;

/// Seconds between two firings of one output rule in one tab, unless the rule sets `cooldown`.
pub const DEFAULT_COOLDOWN: f64 = 5.0;
/// More firings than this within [`LOOP_WINDOW`] suspend the rule.
pub const LOOP_LIMIT: usize = 10;
pub const LOOP_WINDOW: f64 = 10.0;
/// A tab's context must hold still this long before the rules see it.
pub const CONTEXT_DEBOUNCE: f64 = 0.3;
/// An unfinished line (a prompt) is matched once output paused this long.
pub const PARTIAL_LINE_DELAY: f64 = 0.15;
/// Raw output waiting to be split, per tab; beyond it bytes are dropped up
/// to the next newline.
pub const OUTPUT_BUDGET: usize = 256 * 1024;
/// How long a `run` action may take.
pub const RUN_TIMEOUT_SECS: u64 = 30;
/// How much of a `run` action's output is logged.
pub const RUN_LOG_LIMIT: usize = 4096;
/// Programs `sendText` never types into: they read passwords or open sessions.
pub const SEND_TEXT_BLOCKLIST: [&str; 7] = ["sudo", "su", "doas", "ssh", "gpg", "passwd", "pinentry"];

// MARK: - Output lines

/// What [`LineSplitter::feed`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputLine {
    pub text: String,
    /// The line was written on the alternate screen (a full-screen program).
    pub alt_screen: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SplitState {
    #[default]
    Ground,
    Escape,
    EscapeIntermediate,
    Csi,
    Osc,
    OscEscape,
    /// DCS, SOS, PM, APC: skipped up to ST.
    Str,
    StrEscape,
}

/// Turns a raw pty byte stream into plain-text lines: drops escape
/// sequences, applies carriage-return overwrite and backspace, and tracks
/// whether the alternate screen is active.
#[derive(Clone, Debug, Default)]
pub struct LineSplitter {
    alt_screen: bool,
    current: Vec<u8>,
    state: SplitState,
    csi_params: Vec<u8>,
    pending_cr: bool,
}

impl LineSplitter {
    /// Longest line kept; the rest of a longer line is dropped.
    pub const MAX_LINE_BYTES: usize = 4096;

    pub fn alt_screen(&self) -> bool {
        self.alt_screen
    }

    /// The unfinished line, for prompts that wait without a newline.
    pub fn partial_line(&self) -> Option<String> {
        (!self.current.is_empty()).then(|| String::from_utf8_lossy(&self.current).into_owned())
    }

    /// Splits `bytes`, appending each finished line to `lines`.
    pub fn feed(&mut self, bytes: &[u8], lines: &mut Vec<OutputLine>) {
        for &b in bytes {
            self.step(b, lines);
        }
    }

    /// Forgets the unfinished line (bytes were dropped mid-line).
    pub fn discard_line(&mut self) {
        self.current.clear();
        self.state = SplitState::Ground;
    }

    fn step(&mut self, b: u8, lines: &mut Vec<OutputLine>) {
        use SplitState as S;
        match self.state {
            S::Ground => self.ground(b, lines),
            S::Escape => {
                self.state = match b {
                    b'[' => {
                        self.csi_params.clear();
                        S::Csi
                    }
                    b']' => S::Osc,
                    b'P' | b'X' | b'^' | b'_' => S::Str,
                    0x20..=0x2F => S::EscapeIntermediate,
                    0x1B => S::Escape,
                    _ => S::Ground,
                }
            }
            S::EscapeIntermediate => {
                if !(0x20..=0x2F).contains(&b) {
                    self.state = S::Ground;
                }
            }
            S::Csi => match b {
                0x20..=0x3F => {
                    if self.csi_params.len() < 64 {
                        self.csi_params.push(b);
                    }
                }
                0x40..=0x7E => {
                    self.state = S::Ground;
                    self.finish_csi(b, lines);
                }
                0x1B => self.state = S::Escape,
                // C0 controls inside CSI execute normally.
                _ => self.ground(b, lines),
            },
            S::Osc => {
                if b == 0x07 {
                    self.state = S::Ground;
                } else if b == 0x1B {
                    self.state = S::OscEscape;
                }
            }
            S::OscEscape => self.state = if b == b'\\' { S::Ground } else { S::Osc },
            S::Str => {
                if b == 0x1B {
                    self.state = S::StrEscape;
                }
            }
            S::StrEscape => self.state = if b == b'\\' { S::Ground } else { S::Str },
        }
    }

    fn ground(&mut self, b: u8, lines: &mut Vec<OutputLine>) {
        match b {
            0x1B => self.state = SplitState::Escape,
            0x0A..=0x0C => {
                self.pending_cr = false;
                self.emit(lines);
            }
            0x0D => self.pending_cr = true,
            0x08 => self.remove_last_scalar(),
            0x09 => self.append(b' '),
            0x00..=0x1F | 0x7F => {}
            _ => self.append(b),
        }
    }

    fn append(&mut self, b: u8) {
        // A CR not followed by LF means the line is being redrawn (progress
        // bars, spinners): the new text replaces the old.
        if self.pending_cr {
            self.pending_cr = false;
            self.current.clear();
        }
        if self.current.len() < Self::MAX_LINE_BYTES {
            self.current.push(b);
        }
    }

    fn remove_last_scalar(&mut self) {
        // Drop UTF-8 continuation bytes along with their lead byte.
        while let Some(last) = self.current.pop() {
            if last & 0xC0 != 0x80 || self.current.is_empty() {
                break;
            }
        }
    }

    fn finish_csi(&mut self, final_byte: u8, lines: &mut Vec<OutputLine>) {
        match final_byte {
            b'h' | b'l' => {
                let Some((b'?', modes)) = self.csi_params.split_first() else { return };
                let modes = String::from_utf8_lossy(modes);
                if modes.split(';').any(|mode| matches!(mode, "1049" | "1047" | "47")) {
                    self.emit(lines);
                    self.alt_screen = final_byte == b'h';
                }
            }
            // The cursor leaves the row.
            b'H' | b'f' | b'd' | b'A' | b'B' | b'E' | b'F' => self.emit(lines),
            // Cursor forward reads as a gap.
            b'C' => self.append(b' '),
            b'J' => {
                if matches!(self.csi_params.first(), Some(b'2' | b'3')) {
                    self.current.clear();
                }
            }
            _ => {}
        }
    }

    fn emit(&mut self, lines: &mut Vec<OutputLine>) {
        if self.current.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(&self.current).into_owned();
        lines.push(OutputLine { text, alt_screen: self.alt_screen });
        self.current.clear();
    }
}

/// Raw output between the terminal's reader thread and the matcher: the
/// reader only copies bytes in. Over [`OUTPUT_BUDGET`] the rest of the
/// current line is dropped, up to the next newline.
#[derive(Clone, Debug, Default)]
pub struct OutputBuffer {
    bytes: Vec<u8>,
    dropping: bool,
    /// Bytes were dropped mid-line since the last [`take`](Self::take).
    dropped: bool,
}

impl OutputBuffer {
    pub fn push(&mut self, mut bytes: &[u8]) {
        loop {
            if self.dropping {
                let Some(newline) = bytes.iter().position(|&b| b == b'\n') else { return };
                bytes = &bytes[newline + 1..];
                self.dropping = false;
            }
            if self.bytes.len() + bytes.len() <= OUTPUT_BUDGET {
                self.bytes.extend_from_slice(bytes);
                return;
            }
            self.dropping = true;
            self.dropped = true;
        }
    }

    /// The bytes so far, and whether some were dropped mid-line.
    pub fn take(&mut self) -> (Vec<u8>, bool) {
        (std::mem::take(&mut self.bytes), std::mem::take(&mut self.dropped))
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty() && !self.dropped
    }
}

// MARK: - Templates and helpers

/// `$0`…`$9` in `template` become the regex captures (`""` when missing),
/// `$$` a `$`; any other `$` stays as written.
pub fn expand(template: &str, captures: &[String]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('$') => {
                chars.next();
                out.push('$');
            }
            Some(d @ '0'..='9') => {
                chars.next();
                let index = d as usize - '0' as usize;
                out.push_str(captures.get(index).map_or("", String::as_str));
            }
            _ => out.push('$'),
        }
    }
    out
}

/// The environment of a `run` action: `BOO_MATCH_0`…`BOO_MATCH_9` (empty
/// when missing), `BOO_RULE_ID` and `BOO_TAB_ID`. Captures reach the command
/// only through these, never spliced into its text.
pub fn run_env(captures: &[String], rule_id: &str, tab: &str) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> =
        (0..10).map(|i| (format!("BOO_MATCH_{i}"), captures.get(i).cloned().unwrap_or_default())).collect();
    env.push(("BOO_RULE_ID".into(), rule_id.into()));
    env.push(("BOO_TAB_ID".into(), tab.into()));
    env
}

/// Whether `sendText` must not type into `process` (a path or a name).
pub fn send_text_blocked(process: &str) -> bool {
    let name = process.rsplit('/').next().unwrap_or(process);
    SEND_TEXT_BLOCKLIST.contains(&name)
}

/// The first link in `text`: an `http(s)://` or `file://` URL, or an
/// absolute or `~/` path. Trailing punctuation is not part of it.
pub fn first_link(text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '(' | '[')).find_map(|word| {
        let word = word.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '>', '"', '\'']);
        let url = ["http://", "https://", "file://"]
            .iter()
            .any(|scheme| word.len() > scheme.len() && word.to_ascii_lowercase().starts_with(scheme));
        let path = (word.starts_with('/') && word.len() > 1) || (word.starts_with("~/") && word.len() > 2);
        (url || path).then(|| word.to_string())
    })
}

/// `current-context:` of a kubeconfig (top level only, quotes stripped).
pub fn kube_current_context(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let value = line.strip_prefix("current-context:")?.trim();
        let value = value.trim_matches(|c| c == '"' || c == '\'');
        (!value.is_empty()).then(|| value.to_string())
    })
}

/// The kubeconfig the rules read: the first file of `$KUBECONFIG`, else
/// `~/.kube/config`.
pub fn kubeconfig_path(kubeconfig_env: Option<&str>, home: &str) -> String {
    let separator = if cfg!(windows) { ';' } else { ':' };
    kubeconfig_env
        .and_then(|value| value.split(separator).find(|part| !part.is_empty()))
        .map_or_else(|| format!("{home}/.kube/config"), str::to_string)
}

/// The user the rules see: the local user in a local tab, the `user@` part
/// of an ssh or mosh host, none in a container.
pub fn user_of(session: Option<&RemoteSessionType>, local_user: &str) -> Option<String> {
    match session {
        None => (!local_user.is_empty()).then(|| local_user.to_string()),
        Some(RemoteSessionType::Ssh { host, .. } | RemoteSessionType::Mosh { host }) => {
            let at = host.find('@')?;
            (at > 0).then(|| host[..at].to_string())
        }
        Some(RemoteSessionType::Container { .. }) => None,
    }
}

/// What the rules read from outside the tab; each field is filled only
/// while a rule uses it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ambient {
    pub kube_context: Option<String>,
    /// The branch of the tab's folder; ignored in a remote tab.
    pub git_branch: Option<String>,
    pub minute_of_day: Option<u32>,
    /// The local user name.
    pub user: String,
}

/// The workspace a tab is in, as the rules see it.
#[derive(Clone, Copy, Debug, Default)]
pub struct WorkspaceInfo<'a> {
    pub name: &'a str,
    pub folder: &'a str,
}

/// The context of a running tab (Swift's `RuleEngine.context(of:)`): the
/// remote host or container, the remote folder in a remote tab, the
/// foreground process, and the git branch only in a local tab.
pub fn tab_context(tab: &TabState, workspace: Option<WorkspaceInfo<'_>>, ambient: &Ambient) -> RuleContext {
    let (mut host, mut alias, mut container) = (None, None, None);
    match &tab.remote_session {
        Some(RemoteSessionType::Ssh { host: h, alias: a }) => {
            host = Some(h.clone());
            alias = a.clone();
        }
        Some(RemoteSessionType::Mosh { host: h }) => host = Some(h.clone()),
        Some(RemoteSessionType::Container { target, .. }) => container = Some(target.clone()),
        None => {}
    }
    let remote = tab.remote_session.is_some();
    let cwd =
        if remote { tab.remote_working_directory.clone().unwrap_or_default() } else { tab.working_directory.clone() };
    RuleContext {
        host,
        host_alias: alias,
        cwd,
        container,
        kube_context: ambient.kube_context.clone(),
        process: tab.foreground_process.clone(),
        workspace: workspace.map(|w| w.name.to_string()),
        workspace_folder: workspace.map(|w| w.folder.to_string()),
        git_branch: if remote { None } else { ambient.git_branch.clone() },
        user: user_of(tab.remote_session.as_ref(), &ambient.user),
        minute_of_day: ambient.minute_of_day,
    }
}

/// The context a new tab's profile is picked in before its shell starts
/// (Swift's `launchProfile`): no process yet, the local user. A tab already
/// in a remote session gets its full context without the process.
pub fn launch_context(
    cwd: &str,
    tab: Option<&TabState>,
    workspace: Option<WorkspaceInfo<'_>>,
    ambient: &Ambient,
) -> RuleContext {
    if let Some(tab) = tab.filter(|tab| tab.remote_session.is_some()) {
        let mut context = tab_context(tab, workspace, ambient);
        context.process.clear();
        return context;
    }
    RuleContext {
        cwd: cwd.to_string(),
        kube_context: ambient.kube_context.clone(),
        workspace: workspace.map(|w| w.name.to_string()),
        workspace_folder: workspace.map(|w| w.folder.to_string()),
        git_branch: ambient.git_branch.clone(),
        user: (!ambient.user.is_empty()).then(|| ambient.user.clone()),
        minute_of_day: ambient.minute_of_day,
        ..RuleContext::default()
    }
}

/// A file's modification time and size, to notice when it changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileStamp(Option<(SystemTime, u64)>);

impl FileStamp {
    pub fn of(path: &Path) -> Self {
        Self(std::fs::metadata(path).ok().map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len())))
    }

    /// Re-reads the stamp; true when it differs from the last one.
    pub fn refresh(&mut self, path: &Path) -> bool {
        let now = Self::of(path);
        let changed = now != *self;
        *self = now;
        changed
    }
}

// MARK: - Approvals

/// Rules (by fingerprint) allowed to type into terminals. A rule asks on its
/// first `sendText`; editing it changes its fingerprint, so it asks again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Approvals {
    fingerprints: BTreeSet<String>,
}

impl Approvals {
    /// Reads a JSON array of fingerprints; anything else is no approvals.
    pub fn parse(text: &str) -> Self {
        let fingerprints = serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|value| value.as_array().cloned())
            .map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        Self { fingerprints }
    }

    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(&self.fingerprints).unwrap_or_else(|_| "[]".into())
    }

    pub fn is_approved(&self, fingerprint: &str) -> bool {
        self.fingerprints.contains(fingerprint)
    }

    /// True when it was not approved before.
    pub fn approve(&mut self, fingerprint: &str) -> bool {
        self.fingerprints.insert(fingerprint.to_string())
    }

    pub fn reset(&mut self) {
        self.fingerprints.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.fingerprints.is_empty()
    }
}

// MARK: - Engine

/// A rule that fired in a tab: its actions are due.
#[derive(Clone, Debug, PartialEq)]
pub struct Firing {
    pub tab: Id,
    pub rule_id: String,
    pub fingerprint: String,
    pub actions: Vec<TriggerAction>,
    /// `$0` (the whole match) and the regex groups; empty for context rules.
    pub captures: Vec<String>,
    /// The output line that matched; `None` for context rules.
    pub line: Option<String>,
}

impl Firing {
    /// `notify`'s title and body: the rule id and the line unless the action sets them.
    pub fn notification(&self, title: Option<&str>, body: Option<&str>) -> (String, String) {
        let title = title.map_or_else(|| self.rule_id.clone(), |t| expand(t, &self.captures));
        let body = body.map_or_else(|| self.line.clone().unwrap_or_default(), |b| expand(b, &self.captures));
        (title, body)
    }
}

/// What the engine asks of its caller.
#[derive(Clone, Debug, PartialEq)]
pub enum RuleEvent {
    Fire(Firing),
    /// The rule fired too often and is paused until resumed or the rules reload.
    Suspended(String),
}

/// A tab's context after it held still: the profile rules that match it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextChange {
    pub tab: Id,
    pub profile_matches: Vec<ProfileMatch>,
}

#[derive(Debug, Default)]
struct TabRules {
    /// The context last evaluated.
    evaluated: Option<RuleContext>,
    /// A newer context and when it was first seen.
    pending: Option<(RuleContext, f64)>,
    /// Action rules whose context the tab is in: they fired on entering.
    active: HashSet<String>,
    last_fire: HashMap<String, f64>,
    /// The command block each output rule last typed into.
    last_sent_block: HashMap<String, u64>,
    splitter: LineSplitter,
    last_output: f64,
    /// The unfinished line was matched already.
    partial_checked: bool,
    /// Rules that fired on the unfinished line; they skip it once it ends.
    fired_on_line: HashSet<String>,
}

/// The rules' state for every tab.
#[derive(Debug, Default)]
pub struct RuleEngine {
    tabs: HashMap<Id, TabRules>,
    recent: HashMap<String, VecDeque<f64>>,
    suspended: HashSet<String>,
}

impl RuleEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// The rules changed: suspensions end and every tab is evaluated again
    /// (rules it is still inside do not fire again).
    pub fn rules_reloaded(&mut self) {
        self.suspended.clear();
        self.recent.clear();
        for tab in self.tabs.values_mut() {
            tab.evaluated = None;
        }
    }

    pub fn forget_tab(&mut self, tab: Id) {
        self.tabs.remove(&tab);
    }

    pub fn tabs(&self) -> impl Iterator<Item = Id> + '_ {
        self.tabs.keys().copied()
    }

    pub fn is_suspended(&self, rule_id: &str) -> bool {
        self.suspended.contains(rule_id)
    }

    pub fn resume(&mut self, rule_id: &str) {
        self.suspended.remove(rule_id);
    }

    /// Tells the engine `tab`'s context now. Once it held still for
    /// [`CONTEXT_DEBOUNCE`] it is evaluated: the profile rules that match
    /// come back, and action rules the tab just entered fire.
    pub fn observe_context(
        &mut self,
        tab: Id,
        context: RuleContext,
        set: &RuleSet,
        now: f64,
        events: &mut Vec<RuleEvent>,
    ) -> Option<ContextChange> {
        let state = self.tabs.entry(tab).or_default();
        if state.evaluated.as_ref() == Some(&context) {
            state.pending = None;
            return None;
        }
        match &state.pending {
            Some((pending, since)) if *pending == context => {
                if now - since < CONTEXT_DEBOUNCE {
                    return None;
                }
            }
            _ => {
                state.pending = Some((context, now));
                return None;
            }
        }
        state.pending = None;
        let entered = self.evaluate(tab, &context, set);
        let change = ContextChange { tab, profile_matches: profile_matches(&context, set) };
        if let Some(state) = self.tabs.get_mut(&tab) {
            state.evaluated = Some(context);
        }
        for rule in entered {
            self.fire(tab, rule, Vec::new(), None, now, None, events);
        }
        Some(change)
    }

    /// The action rules `tab` entered with `context`; updates its active set.
    fn evaluate<'a>(&mut self, tab: Id, context: &RuleContext, set: &'a RuleSet) -> Vec<&'a Rule> {
        let matching = matching_action_rules(context, set);
        let state = self.tabs.entry(tab).or_default();
        let ids: HashSet<String> = matching.iter().map(|rule| rule.id.clone()).collect();
        let entered = matching.into_iter().filter(|rule| !state.active.contains(&rule.id)).collect();
        state.active = ids;
        entered
    }

    /// New output of `tab`. `block` counts the tab's commands, so `sendText`
    /// answers a prompt once per command.
    #[allow(clippy::too_many_arguments)]
    pub fn output(
        &mut self,
        tab: Id,
        bytes: &[u8],
        dropped: bool,
        set: &RuleSet,
        now: f64,
        block: u64,
        events: &mut Vec<RuleEvent>,
    ) {
        let state = self.tabs.entry(tab).or_default();
        if dropped {
            state.splitter.discard_line();
            state.fired_on_line.clear();
        }
        if bytes.is_empty() {
            return;
        }
        let mut lines = Vec::new();
        state.splitter.feed(bytes, &mut lines);
        state.last_output = now;
        state.partial_checked = false;
        for line in lines {
            let skip = std::mem::take(&mut self.tabs.entry(tab).or_default().fired_on_line);
            self.match_line(tab, &line, &skip, set, now, block, events);
        }
    }

    /// Matches `tab`'s unfinished line once its output paused for
    /// [`PARTIAL_LINE_DELAY`] (prompts wait without a newline).
    pub fn idle(&mut self, tab: Id, set: &RuleSet, now: f64, block: u64, events: &mut Vec<RuleEvent>) {
        let Some(state) = self.tabs.get_mut(&tab) else { return };
        if state.partial_checked || now - state.last_output < PARTIAL_LINE_DELAY {
            return;
        }
        state.partial_checked = true;
        let Some(text) = state.splitter.partial_line() else { return };
        let line = OutputLine { text, alt_screen: state.splitter.alt_screen() };
        let skip = state.fired_on_line.clone();
        let fired = self.match_line(tab, &line, &skip, set, now, block, events);
        if let Some(state) = self.tabs.get_mut(&tab) {
            state.fired_on_line.extend(fired);
        }
    }

    /// Fires the output rules `line` matches; returns their ids.
    #[allow(clippy::too_many_arguments)]
    fn match_line(
        &mut self,
        tab: Id,
        line: &OutputLine,
        skip: &HashSet<String>,
        set: &RuleSet,
        now: f64,
        block: u64,
        events: &mut Vec<RuleEvent>,
    ) -> Vec<String> {
        let mut fired = Vec::new();
        for rule in set.output_rules() {
            if (line.alt_screen && !rule.alt_screen) || skip.contains(&rule.id) {
                continue;
            }
            let Some(captures) = rule.output_captures(&line.text) else { continue };
            fired.push(rule.id.clone());
            let state = self.tabs.entry(tab).or_default();
            let cooldown = rule.cooldown.unwrap_or(DEFAULT_COOLDOWN);
            if state.last_fire.get(&rule.id).is_some_and(|last| now - last < cooldown) {
                continue;
            }
            state.last_fire.insert(rule.id.clone(), now);
            self.fire(tab, rule, captures, Some(line.text.clone()), now, Some(block), events);
        }
        fired
    }

    /// Fires `rule` unless it is suspended or the loop guard trips.
    /// `block` is set for output rules.
    #[allow(clippy::too_many_arguments)]
    fn fire(
        &mut self,
        tab: Id,
        rule: &Rule,
        captures: Vec<String>,
        line: Option<String>,
        now: f64,
        block: Option<u64>,
        events: &mut Vec<RuleEvent>,
    ) {
        let crate::rules::RuleConsequence::Actions(actions) = &rule.then else { return };
        if self.suspended.contains(&rule.id) {
            return;
        }
        let times = self.recent.entry(rule.id.clone()).or_default();
        times.retain(|time| now - time < LOOP_WINDOW);
        times.push_back(now);
        if times.len() > LOOP_LIMIT {
            self.recent.remove(&rule.id);
            self.suspended.insert(rule.id.clone());
            events.push(RuleEvent::Suspended(rule.id.clone()));
            return;
        }
        let mut actions = actions.clone();
        if let Some(block) = block {
            let state = self.tabs.entry(tab).or_default();
            if actions.iter().any(|action| matches!(action, TriggerAction::SendText(_))) {
                // Once per command: a prompt that repeats inside one command is answered once.
                if state.last_sent_block.get(&rule.id) == Some(&block) {
                    actions.retain(|action| !matches!(action, TriggerAction::SendText(_)));
                } else {
                    state.last_sent_block.insert(rule.id.clone(), block);
                }
            }
        }
        if actions.is_empty() {
            return;
        }
        events.push(RuleEvent::Fire(Firing {
            tab,
            rule_id: rule.id.clone(),
            fingerprint: rule.fingerprint.clone(),
            actions,
            captures,
            line,
        }));
    }
}

#[cfg(test)]
mod tests;
