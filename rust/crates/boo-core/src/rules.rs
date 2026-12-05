//! `~/.boo/rules.json`: when a tab's context (and optionally its output)
//! matches, switch its profile or fire trigger actions. Parsing, matching,
//! and the loose-JSON document the Settings form edits.

use crate::settings::json;
use regex::{Regex, RegexBuilder};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

/// One entry of `rules.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub id: String,
    pub when: RuleCondition,
    pub then: RuleConsequence,
    /// Minimum seconds between two firings of an output rule in one tab.
    pub cooldown: Option<f64>,
    /// Output rules also match on the alternate screen (TUIs).
    pub alt_screen: bool,
    pub enabled: bool,
    /// Stable across reloads as long as the rule's text is unchanged.
    pub fingerprint: String,
}

impl Rule {
    pub fn is_output_rule(&self) -> bool {
        self.when.output.is_some()
    }

    /// Whether `line` matches the rule's `output` regex; false without one.
    pub fn output_matches(&self, line: &str) -> bool {
        self.when.output.as_deref().and_then(output_regex).is_some_and(|re| re.is_match(line))
    }

    /// The `output` regex's match in `line`: `$0` (the whole match) then
    /// each group, an unmatched group as `""`. `None` without a match.
    pub fn output_captures(&self, line: &str) -> Option<Vec<String>> {
        let re = output_regex(self.when.output.as_deref()?)?;
        let caps = re.captures(line)?;
        Some(caps.iter().map(|group| group.map_or_else(String::new, |m| m.as_str().to_string())).collect())
    }
}

/// All set fields must match (AND). Globs: `*` and `?`; in `cwd` and
/// `workspaceFolder`, `*` stops at `/`, `**` crosses it, and a leading `~` is
/// the home directory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuleCondition {
    pub host: Option<String>,
    pub cwd: Option<String>,
    pub container: Option<String>,
    pub kube_context: Option<String>,
    pub process: Option<String>,
    /// Regular expression matched against each line of output.
    pub output: Option<String>,
    pub workspace: Option<String>,
    pub workspace_folder: Option<String>,
    pub git_branch: Option<String>,
    pub user: Option<String>,
    pub time: Option<TimeRange>,
}

impl RuleCondition {
    /// The keys a `when` object may hold, in the order the docs and the form list them.
    pub const ORDERED_KEYS: [&'static str; 11] = [
        "host",
        "cwd",
        "container",
        "kubeContext",
        "process",
        "workspace",
        "workspaceFolder",
        "gitBranch",
        "user",
        "time",
        "output",
    ];

    pub fn is_empty(&self) -> bool {
        self.host.is_none()
            && self.cwd.is_none()
            && self.container.is_none()
            && self.kube_context.is_none()
            && self.process.is_none()
            && self.output.is_none()
            && self.workspace.is_none()
            && self.workspace_folder.is_none()
            && self.git_branch.is_none()
            && self.user.is_none()
            && self.time.is_none()
    }
}

/// A daily window in minutes since midnight. `end` is exclusive; a window
/// whose start is after its end crosses midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeRange {
    pub start: u32,
    pub end: u32,
}

impl TimeRange {
    /// Parses `HH:MM-HH:MM`; None when malformed or empty (start equals end).
    pub fn parse(text: &str) -> Option<Self> {
        let parts: Vec<&str> = text.split('-').collect();
        if parts.len() != 2 {
            return None;
        }
        let start = Self::minutes(parts[0])?;
        let end = Self::minutes(parts[1])?;
        (start != end).then_some(Self { start, end })
    }

    pub fn contains(&self, minute: u32) -> bool {
        if self.start < self.end {
            (self.start..self.end).contains(&minute)
        } else {
            minute >= self.start || minute < self.end
        }
    }

    fn minutes(text: &str) -> Option<u32> {
        let parts: Vec<&str> = text.trim_matches([' ', '\t']).split(':').collect();
        if parts.len() != 2 || parts[1].chars().count() != 2 {
            return None;
        }
        let hour: i64 = parts[0].parse().ok()?;
        let minute: i64 = parts[1].parse().ok()?;
        if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
            return None;
        }
        Some((hour * 60 + minute) as u32)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RuleConsequence {
    Profile(String),
    Actions(Vec<TriggerAction>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TriggerAction {
    Notify { title: Option<String>, body: Option<String> },
    MarkTab,
    Run(String),
    SendText(String),
    OpenLink(String),
}

/// The context a tab is in, as the rules see it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuleContext {
    pub host: Option<String>,
    /// The ssh config alias the host was reached through, if any.
    pub host_alias: Option<String>,
    pub cwd: String,
    pub container: Option<String>,
    pub kube_context: Option<String>,
    pub process: String,
    pub workspace: Option<String>,
    pub workspace_folder: Option<String>,
    pub git_branch: Option<String>,
    pub user: Option<String>,
    /// Minutes since midnight; set only while a rule has a `time` condition.
    pub minute_of_day: Option<u32>,
}

// MARK: - Parsing

/// Why `rules.json` could not be read at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ParseError {}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuleSet {
    pub rules: Vec<Rule>,
}

impl RuleSet {
    pub fn context_rules(&self) -> impl Iterator<Item = &Rule> {
        self.rules.iter().filter(|rule| rule.enabled && !rule.is_output_rule())
    }

    pub fn output_rules(&self) -> impl Iterator<Item = &Rule> {
        self.rules.iter().filter(|rule| rule.enabled && rule.is_output_rule())
    }

    pub fn uses_kube_context(&self) -> bool {
        self.rules.iter().any(|rule| rule.enabled && rule.when.kube_context.is_some())
    }

    pub fn uses_git_branch(&self) -> bool {
        self.rules.iter().any(|rule| rule.enabled && rule.when.git_branch.is_some())
    }

    pub fn uses_time(&self) -> bool {
        self.rules.iter().any(|rule| rule.enabled && rule.when.time.is_some())
    }

    /// One warning per enabled rule that names a profile not in `known`.
    pub fn unknown_profile_problems(&self, known: &HashSet<String>) -> Vec<String> {
        self.rules
            .iter()
            .filter_map(|rule| match &rule.then {
                RuleConsequence::Profile(name) if rule.enabled && !known.contains(name) => {
                    Some(format!("rule \"{}\": profile \"{name}\" does not exist, the rule is skipped", rule.id))
                }
                _ => None,
            })
            .collect()
    }

    /// Parses `{"rules": [...]}` (or a bare array). Bad rules are skipped and
    /// reported; text that isn't a JSON object or array is an error.
    pub fn parse(text: &str) -> Result<(RuleSet, Vec<String>), ParseError> {
        let not_json = || ParseError { message: "the file is not valid JSON".into() };
        let value: Value = serde_json::from_str(text).map_err(|_| not_json())?;
        if !value.is_object() && !value.is_array() {
            // JSONSerialization rejects a top-level fragment.
            return Err(not_json());
        }
        Self::parse_value(&value)
    }

    /// `parse` for an already decoded document.
    pub fn parse_value(value: &Value) -> Result<(RuleSet, Vec<String>), ParseError> {
        let list = match value {
            Value::Object(map) => match map.get("rules").and_then(Value::as_array) {
                Some(rules) => rules,
                None => return Err(ParseError { message: "expected a \"rules\" array".into() }),
            },
            Value::Array(items) => items,
            _ => return Err(ParseError { message: "expected a JSON object with a \"rules\" array".into() }),
        };
        let mut rules = Vec::new();
        let mut problems = Vec::new();
        let mut seen = HashSet::new();
        for (index, item) in list.iter().enumerate() {
            match parse_rule(item, index) {
                Ok((mut rule, warnings)) => {
                    problems.extend(warnings);
                    if seen.contains(&rule.id) {
                        problems
                            .push(format!("rule \"{}\": duplicate id, renamed to \"{}#{index}\"", rule.id, rule.id));
                        rule.id = format!("{}#{index}", rule.id);
                    }
                    seen.insert(rule.id.clone());
                    rules.push(rule);
                }
                Err(message) => problems.push(message),
            }
        }
        Ok((RuleSet { rules }, problems))
    }
}

/// Errors are the full problem message.
fn parse_rule(item: &Value, index: usize) -> Result<(Rule, Vec<String>), String> {
    let Some(dict) = item.as_object() else {
        return Err(format!("rule #{}: not an object", index + 1));
    };
    let id =
        dict.get("id").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("rule-{}", index + 1));
    let fail = |message: &str| format!("rule \"{id}\": {message}");

    let Some(when_dict) = dict.get("when").and_then(Value::as_object) else {
        return Err(fail("missing \"when\" object"));
    };
    let string = |key: &str| -> Result<Option<String>, String> {
        match when_dict.get(key) {
            None => Ok(None),
            Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
            Some(_) => Err(fail(&format!("\"when.{key}\" must be a non-empty string"))),
        }
    };
    let mut when = RuleCondition {
        host: string("host")?,
        cwd: string("cwd")?,
        container: string("container")?,
        kube_context: string("kubeContext")?,
        process: string("process")?,
        output: string("output")?,
        workspace: string("workspace")?,
        workspace_folder: string("workspaceFolder")?,
        git_branch: string("gitBranch")?,
        user: string("user")?,
        time: None,
    };
    if let Some(time) = string("time")? {
        when.time = Some(TimeRange::parse(&time).ok_or_else(|| fail("\"when.time\" must look like \"09:00-18:00\""))?);
    }
    // A misspelled key would otherwise widen the rule without a word.
    let unknown: BTreeSet<&String> =
        when_dict.keys().filter(|key| !RuleCondition::ORDERED_KEYS.contains(&key.as_str())).collect();
    let warnings: Vec<String> =
        unknown.into_iter().map(|key| fail(&format!("unknown condition \"when.{key}\" is ignored"))).collect();
    if when.is_empty() {
        return Err(fail("\"when\" has no conditions"));
    }
    if let Some(output) = &when.output {
        if Regex::new(output).is_err() {
            return Err(fail("\"when.output\" is not a valid regular expression"));
        }
    }

    let then_value = dict.get("then");
    let then = match then_value {
        Some(Value::Object(then)) if then.get("profile").is_some_and(Value::is_string) => {
            if when.output.is_some() {
                return Err(fail("output rules can't switch profiles"));
            }
            RuleConsequence::Profile(then["profile"].as_str().unwrap_or_default().to_string())
        }
        Some(Value::Array(list)) => {
            RuleConsequence::Actions(list.iter().map(|item| parse_action(item, &fail)).collect::<Result<_, _>>()?)
        }
        Some(single @ Value::Object(_)) => RuleConsequence::Actions(vec![parse_action(single, &fail)?]),
        _ => return Err(fail("missing \"then\" (a {\"profile\": …} object or a list of actions)")),
    };
    if matches!(&then, RuleConsequence::Actions(actions) if actions.is_empty()) {
        return Err(fail("\"then\" has no actions"));
    }

    let cooldown = match dict.get("cooldown") {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::Bool(b)) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    };
    if cooldown.is_some_and(|c| c < 0.0) {
        return Err(fail("\"cooldown\" must not be negative"));
    }

    let rule = Rule {
        fingerprint: hash(&json::compact(item, true, true)),
        id: id.clone(),
        when,
        then,
        cooldown,
        alt_screen: dict.get("altScreen").and_then(json::swift_bool).unwrap_or(false),
        enabled: dict.get("enabled").and_then(json::swift_bool).unwrap_or(true),
    };
    Ok((rule, warnings))
}

fn parse_action(item: &Value, fail: &dyn Fn(&str) -> String) -> Result<TriggerAction, String> {
    let entry = item.as_object().filter(|dict| dict.len() == 1).and_then(|dict| dict.iter().next());
    let Some((key, value)) = entry else {
        return Err(fail("each action must be an object with exactly one key"));
    };
    let non_empty = |value: &Value| value.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    match key.as_str() {
        "notify" => {
            if let Some(body) = value.as_str() {
                return Ok(TriggerAction::Notify { title: None, body: Some(body.to_string()) });
            }
            let field = |name: &str| value.get(name).and_then(Value::as_str).map(str::to_string);
            Ok(TriggerAction::Notify { title: field("title"), body: field("body") })
        }
        "markTab" => Ok(TriggerAction::MarkTab),
        "run" => non_empty(value).map(TriggerAction::Run).ok_or_else(|| fail("\"run\" needs a command string")),
        "sendText" => non_empty(value).map(TriggerAction::SendText).ok_or_else(|| fail("\"sendText\" needs a string")),
        "openLink" => non_empty(value).map(TriggerAction::OpenLink).ok_or_else(|| fail("\"openLink\" needs a string")),
        _ => Err(fail(&format!("unknown action \"{key}\""))),
    }
}

/// FNV-1a 64, lowercase hex. Only needs to be stable, not secure.
pub fn hash(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    format!("{h:x}")
}

// MARK: - Matching

/// The first profile rule that matched, and which rule it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileMatch {
    pub name: String,
    pub rule_id: String,
}

/// Whether the context fields of `condition` match `context`. The output
/// regex is not checked here.
pub fn context_matches(condition: &RuleCondition, context: &RuleContext) -> bool {
    let optional = |pattern: &Option<String>, value: &Option<String>, path: bool| match pattern {
        None => true,
        Some(pattern) => value.as_deref().is_some_and(|value| glob_matches(pattern, value, path)),
    };
    if let Some(host) = &condition.host {
        // Either the real host or the ssh alias it was reached through.
        let candidates = [&context.host, &context.host_alias];
        if !candidates.iter().filter_map(|c| c.as_deref()).any(|value| glob_matches(host, value, false)) {
            return false;
        }
    }
    if !optional(&condition.container, &context.container, false)
        || !optional(&condition.kube_context, &context.kube_context, false)
    {
        return false;
    }
    if let Some(process) = &condition.process {
        if context.process.is_empty() || !glob_matches(process, &context.process, false) {
            return false;
        }
    }
    if let Some(cwd) = &condition.cwd {
        if context.cwd.is_empty() || !glob_matches(cwd, &context.cwd, true) {
            return false;
        }
    }
    if !optional(&condition.workspace, &context.workspace, false)
        || !optional(&condition.workspace_folder, &context.workspace_folder, true)
        || !optional(&condition.git_branch, &context.git_branch, false)
        || !optional(&condition.user, &context.user, false)
    {
        return false;
    }
    if let Some(time) = &condition.time {
        if !context.minute_of_day.is_some_and(|minute| time.contains(minute)) {
            return false;
        }
    }
    true
}

/// The profile name of the first enabled context rule that matches.
pub fn profile(context: &RuleContext, set: &RuleSet) -> Option<String> {
    profile_matches(context, set).into_iter().next().map(|m| m.name)
}

/// Every enabled profile rule that matches, in file order.
pub fn profile_matches(context: &RuleContext, set: &RuleSet) -> Vec<ProfileMatch> {
    set.context_rules()
        .filter_map(|rule| match &rule.then {
            RuleConsequence::Profile(name) if context_matches(&rule.when, context) => {
                Some(ProfileMatch { name: name.clone(), rule_id: rule.id.clone() })
            }
            _ => None,
        })
        .collect()
}

/// Context rules with actions that match `context`.
pub fn matching_action_rules<'a>(context: &RuleContext, set: &'a RuleSet) -> Vec<&'a Rule> {
    set.context_rules()
        .filter(|rule| matches!(rule.then, RuleConsequence::Actions(_)) && context_matches(&rule.when, context))
        .collect()
}

// MARK: - Glob

fn regex_cache() -> &'static Mutex<HashMap<String, Option<Regex>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Regex>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cached(key: String, build: impl FnOnce() -> Option<Regex>) -> Option<Regex> {
    let mut cache = regex_cache().lock().unwrap_or_else(|e| e.into_inner());
    cache.entry(key).or_insert_with(build).clone()
}

fn output_regex(pattern: &str) -> Option<Regex> {
    cached(format!("o:{pattern}"), || Regex::new(pattern).ok())
}

/// Shell-style glob matching. With `path`, `*` stops at `/`, `**` crosses it,
/// a leading `~` is `$HOME`, and a directory also matches everything below it.
/// Plain globs ignore case.
pub fn glob_matches(pattern: &str, value: &str, path: bool) -> bool {
    glob_regex(pattern, path).is_some_and(|re| re.is_match(value))
}

/// The anchored regex for a glob (cached).
pub fn glob_regex(pattern: &str, path: bool) -> Option<Regex> {
    let key = format!("{}{pattern}", if path { "p:" } else { "s:" });
    cached(key, || {
        let home = std::env::var("HOME").unwrap_or_default();
        RegexBuilder::new(&glob_to_regex(pattern, path, &home)).case_insensitive(!path).build().ok()
    })
}

/// The regex source for a glob, `home` standing in for a leading `~` in a path glob.
pub fn glob_to_regex(pattern: &str, path: bool, home: &str) -> String {
    let expanded;
    let p = match pattern.strip_prefix('~') {
        Some(rest) if path => {
            expanded = format!("{home}{rest}");
            expanded.as_str()
        }
        _ => pattern,
    };
    let chars: Vec<char> = p.chars().collect();
    let mut out = String::from("^");
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' if path && chars.get(i + 1) == Some(&'*') => {
                out.push_str(".*");
                i += 1;
            }
            '*' => out.push_str(if path { "[^/]*" } else { ".*" }),
            '?' => out.push_str(if path { "[^/]" } else { "." }),
            // The characters `NSRegularExpression.escapedPattern` escapes.
            c => {
                if "\\*?+[](){}^$|.".contains(c) {
                    out.push('\\');
                }
                out.push(c);
            }
        }
        i += 1;
    }
    // A directory pattern also matches everything below it.
    if path {
        if out.ends_with('/') {
            out.pop();
        }
        out.push_str("(/.*)?");
    }
    out.push('$');
    out
}

// MARK: - Document

/// `rules.json` as loose JSON, for the form editor. Keys the form doesn't know
/// and entries it can't read survive an edit, so an untouched rule keeps its
/// fingerprint.
#[derive(Clone, Debug, PartialEq)]
pub struct RulesDocument {
    /// The root object of a `{"rules": [...]}` file; None for a bare array.
    root: Option<Map<String, Value>>,
    /// Every entry of the rules array, as written.
    pub items: Vec<Value>,
}

impl RulesDocument {
    /// None when the text is not JSON or not a rules file. Blank text is an
    /// empty document.
    pub fn new(text: &str) -> Option<Self> {
        if text.trim().is_empty() {
            return Some(Self { root: Some(Map::new()), items: Vec::new() });
        }
        match serde_json::from_str::<Value>(text).ok()? {
            Value::Object(dict) => {
                let items = match dict.get("rules") {
                    Some(Value::Array(list)) => list.clone(),
                    Some(_) => return None,
                    None => Vec::new(),
                };
                Some(Self { root: Some(dict), items })
            }
            Value::Array(list) => Some(Self { root: None, items: list }),
            _ => None,
        }
    }

    /// The rule at `index`; None when the entry is not an object.
    pub fn rule(&self, index: usize) -> Option<&Map<String, Value>> {
        self.items.get(index)?.as_object()
    }

    /// The ids of all rules except the one at `index`.
    pub fn ids(&self, except: Option<usize>) -> HashSet<String> {
        self.items
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != except)
            .filter_map(|(_, item)| item.get("id")?.as_str().map(str::to_string))
            .collect()
    }

    pub fn replace(&mut self, index: usize, rule: Map<String, Value>) {
        if let Some(item) = self.items.get_mut(index) {
            *item = Value::Object(rule);
        }
    }

    pub fn append(&mut self, rule: Map<String, Value>) {
        self.items.push(Value::Object(rule));
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.items.len() {
            self.items.remove(index);
        }
    }

    /// Moves the entry at `index` one place up (`-1`) or down (`1`).
    pub fn move_at(&mut self, index: usize, offset: isize) {
        let Some(target) = index.checked_add_signed(offset) else { return };
        if index < self.items.len() && target < self.items.len() {
            self.items.swap(index, target);
        }
    }

    pub fn set_enabled(&mut self, enabled: bool, index: usize) {
        if let Some(Value::Object(rule)) = self.items.get_mut(index) {
            rule.insert("enabled".into(), Value::Bool(enabled));
        }
    }

    /// The file text: the same root shape as the source, two-space indent.
    pub fn text(&self) -> String {
        let value = match &self.root {
            Some(root) => {
                let mut root = root.clone();
                root.insert("rules".into(), Value::Array(self.items.clone()));
                Value::Object(root)
            }
            None => Value::Array(self.items.clone()),
        };
        render(&value, "") + "\n"
    }
}

/// Keys written first, in this order, wherever they occur.
fn key_rank(key: &str) -> Option<usize> {
    const HEAD: [&str; 7] = ["rules", "id", "enabled", "when", "then", "cooldown", "altScreen"];
    const TAIL: [&str; 3] = ["profile", "title", "body"];
    HEAD.iter().chain(RuleCondition::ORDERED_KEYS.iter()).chain(TAIL.iter()).position(|k| *k == key)
}

fn render(value: &Value, indent: &str) -> String {
    let inner = format!("{indent}  ");
    match value {
        Value::Object(dict) if dict.is_empty() => "{}".into(),
        Value::Object(dict) => {
            let mut keys: Vec<&String> = dict.keys().collect();
            keys.sort_by(|a, b| match (key_rank(a), key_rank(b)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.cmp(b),
            });
            let lines: Vec<String> = keys
                .into_iter()
                .map(|key| format!("{inner}{}: {}", json::string_literal(key, false), render(&dict[key], &inner)))
                .collect();
            format!("{{\n{}\n{indent}}}", lines.join(",\n"))
        }
        Value::Array(list) if list.is_empty() => "[]".into(),
        Value::Array(list) => {
            let lines: Vec<String> = list.iter().map(|item| format!("{inner}{}", render(item, &inner))).collect();
            format!("[\n{}\n{indent}]", lines.join(",\n"))
        }
        scalar => json::compact(scalar, false, false),
    }
}

// MARK: - Draft

/// What a rule does, as the form offers it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DraftKind {
    #[default]
    Profile,
    Actions,
}

impl DraftKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Profile => "Use a profile",
            Self::Actions => "Run actions",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    Notify,
    MarkTab,
    Run,
    SendText,
    OpenLink,
}

impl ActionKind {
    pub const ALL: [Self; 5] = [Self::Notify, Self::MarkTab, Self::Run, Self::SendText, Self::OpenLink];

    pub fn raw(self) -> &'static str {
        match self {
            Self::Notify => "notify",
            Self::MarkTab => "markTab",
            Self::Run => "run",
            Self::SendText => "sendText",
            Self::OpenLink => "openLink",
        }
    }

    pub fn from_raw(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.raw() == raw)
    }
}

/// One action as the form shows it.
#[derive(Clone, Debug, Default)]
pub struct DraftAction {
    /// None for an action the form has no fields for; `raw` is written back.
    pub kind: Option<ActionKind>,
    /// The notification body, command, text to type, or link text.
    pub text: String,
    /// `notify` only.
    pub title: String,
    pub raw: Option<Value>,
}

impl DraftAction {
    pub fn new(kind: ActionKind) -> Self {
        Self { kind: Some(kind), ..Self::default() }
    }

    pub fn from_json(json: &Value) -> Self {
        let mut action = Self { raw: Some(json.clone()), ..Self::default() };
        let entry = json.as_object().filter(|dict| dict.len() == 1).and_then(|dict| dict.iter().next());
        let Some((key, value)) = entry else { return action };
        let Some(kind) = ActionKind::from_raw(key) else { return action };
        match kind {
            ActionKind::Notify => {
                if let Some(body) = value.as_str() {
                    action.text = body.to_string();
                } else if let Some(fields) = value.as_object().filter(|f| f.keys().all(|k| k == "title" || k == "body"))
                {
                    action.title = fields.get("title").and_then(Value::as_str).unwrap_or_default().to_string();
                    action.text = fields.get("body").and_then(Value::as_str).unwrap_or_default().to_string();
                } else {
                    return action;
                }
            }
            ActionKind::MarkTab => {}
            ActionKind::Run | ActionKind::SendText | ActionKind::OpenLink => {
                let Some(text) = value.as_str() else { return action };
                action.text = text.to_string();
            }
        }
        action.kind = Some(kind);
        action
    }

    pub fn json(&self) -> Value {
        let single = |key: &str, value: Value| {
            let mut map = Map::new();
            map.insert(key.to_string(), value);
            Value::Object(map)
        };
        let Some(kind) = self.kind else {
            return self.raw.clone().unwrap_or_else(|| Value::Object(Map::new()));
        };
        match kind {
            ActionKind::Notify => {
                if self.title.is_empty() {
                    return if self.text.is_empty() {
                        single("notify", Value::Object(Map::new()))
                    } else {
                        single("notify", Value::from(self.text.clone()))
                    };
                }
                let mut fields = Map::new();
                fields.insert("title".into(), Value::from(self.title.clone()));
                if !self.text.is_empty() {
                    fields.insert("body".into(), Value::from(self.text.clone()));
                }
                single("notify", Value::Object(fields))
            }
            ActionKind::MarkTab => single("markTab", Value::Object(Map::new())),
            ActionKind::Run | ActionKind::SendText | ActionKind::OpenLink => {
                single(kind.raw(), Value::from(self.text.clone()))
            }
        }
    }
}

impl PartialEq for DraftAction {
    fn eq(&self, other: &Self) -> bool {
        if self.kind != other.kind {
            return false;
        }
        if self.kind.is_none() {
            return self.json() == other.json();
        }
        self.text == other.text && self.title == other.title
    }
}

/// One rule as the form shows it. Built from a rule's JSON object and applied
/// back onto it, so everything the form has no field for stays as written.
#[derive(Clone, Debug, PartialEq)]
pub struct RuleDraft {
    pub id: String,
    pub enabled: bool,
    /// The `when` values by key; an empty string means "not set".
    pub conditions: HashMap<String, String>,
    pub kind: DraftKind,
    pub profile: String,
    pub actions: Vec<DraftAction>,
    /// Seconds, as typed; empty uses the default.
    pub cooldown: String,
    pub alt_screen: bool,
}

impl Default for RuleDraft {
    fn default() -> Self {
        Self {
            id: String::new(),
            enabled: true,
            conditions: HashMap::new(),
            kind: DraftKind::Profile,
            profile: String::new(),
            actions: Vec::new(),
            cooldown: String::new(),
            alt_screen: false,
        }
    }
}

impl RuleDraft {
    pub fn new(rule: &Map<String, Value>) -> Self {
        let mut draft = Self {
            id: rule.get("id").and_then(Value::as_str).unwrap_or_default().to_string(),
            enabled: rule.get("enabled").and_then(json::swift_bool).unwrap_or(true),
            ..Self::default()
        };
        if let Some(when) = rule.get("when").and_then(Value::as_object) {
            for key in RuleCondition::ORDERED_KEYS {
                if let Some(value) = when.get(key).and_then(Value::as_str) {
                    draft.conditions.insert(key.to_string(), value.to_string());
                }
            }
        }
        match rule.get("then") {
            Some(Value::Object(then)) if then.get("profile").is_some_and(Value::is_string) => {
                draft.kind = DraftKind::Profile;
                draft.profile = then["profile"].as_str().unwrap_or_default().to_string();
            }
            Some(Value::Array(list)) => {
                draft.kind = DraftKind::Actions;
                draft.actions = list.iter().map(DraftAction::from_json).collect();
            }
            Some(single @ Value::Object(_)) => {
                draft.kind = DraftKind::Actions;
                draft.actions = vec![DraftAction::from_json(single)];
            }
            _ => {}
        }
        draft.cooldown = match rule.get("cooldown") {
            Some(Value::Number(n)) => json::number_string(n),
            Some(Value::Bool(b)) => (if *b { "1" } else { "0" }).to_string(),
            _ => String::new(),
        };
        draft.alt_screen = rule.get("altScreen").and_then(json::swift_bool).unwrap_or(false);
        draft
    }

    pub fn has_output(&self) -> bool {
        self.conditions.get("output").is_some_and(|s| !s.is_empty())
    }

    /// What stops this draft from being written; None when it can be.
    pub fn problem(&self) -> Option<&'static str> {
        let seconds = self.cooldown.trim_matches([' ', '\t']);
        if !seconds.is_empty() && seconds.parse::<f64>().is_err() {
            return Some("Cooldown must be a number of seconds.");
        }
        if self.kind == DraftKind::Profile && self.profile.is_empty() {
            return Some("Choose a profile.");
        }
        None
    }

    /// `rule` with the form's fields written over it. Keys the form doesn't
    /// know stay, and a default is only written where the key was already there.
    pub fn applied(&self, rule: &Map<String, Value>) -> Map<String, Value> {
        let mut out = rule.clone();
        let name = self.id.trim_matches([' ', '\t']);
        if name.is_empty() {
            out.remove("id");
        } else {
            out.insert("id".into(), Value::from(name));
        }
        if !self.enabled || rule.contains_key("enabled") {
            out.insert("enabled".into(), Value::Bool(self.enabled));
        }

        let mut when = rule.get("when").and_then(Value::as_object).cloned().unwrap_or_default();
        for key in RuleCondition::ORDERED_KEYS {
            let value = self.conditions.get(key).map(|s| s.trim_matches([' ', '\t'])).unwrap_or_default();
            if value.is_empty() {
                when.remove(key);
            } else {
                when.insert(key.into(), Value::from(value));
            }
        }
        out.insert("when".into(), Value::Object(when));

        match self.kind {
            DraftKind::Profile => {
                let mut then = rule.get("then").and_then(Value::as_object).cloned().unwrap_or_default();
                if !then.contains_key("profile") {
                    then = Map::new();
                }
                then.insert("profile".into(), Value::from(self.profile.clone()));
                out.insert("then".into(), Value::Object(then));
            }
            DraftKind::Actions => {
                let mut list: Vec<Value> = self.actions.iter().map(DraftAction::json).collect();
                let was_single =
                    rule.get("then").and_then(Value::as_object).is_some_and(|then| !then.contains_key("profile"));
                let then = if was_single && list.len() == 1 { list.remove(0) } else { Value::Array(list) };
                out.insert("then".into(), then);
            }
        }

        match self.cooldown.trim_matches([' ', '\t']).parse::<f64>() {
            Ok(value) if value == value.round() && value.abs() < 1e9 => {
                out.insert("cooldown".into(), Value::from(value as i64));
            }
            Ok(value) => {
                out.insert("cooldown".into(), json::num(value));
            }
            Err(_) => {
                out.remove("cooldown");
            }
        }
        if self.alt_screen || rule.contains_key("altScreen") {
            out.insert("altScreen".into(), Value::Bool(self.alt_screen));
        }
        out
    }

    /// Why the parser would skip this rule; None when it loads.
    pub fn parse_problem(rule: &Map<String, Value>) -> Option<String> {
        let list = Value::Array(vec![Value::Object(rule.clone())]);
        match RuleSet::parse_value(&list) {
            Ok((set, problems)) if set.rules.is_empty() => {
                Some(problems.into_iter().next().unwrap_or_else(|| "The rule is not valid.".into()))
            }
            Ok(_) => None,
            Err(_) => Some("The rule can't be written as JSON.".into()),
        }
    }

    /// One line for the rule list, for example `host *.prod → profile Production`.
    pub fn summary(rule: &Map<String, Value>) -> String {
        let draft = Self::new(rule);
        let when: Vec<String> = RuleCondition::ORDERED_KEYS
            .iter()
            .filter_map(|key| draft.conditions.get(*key).map(|value| format!("{key} {value}")))
            .collect();
        let then = match draft.kind {
            DraftKind::Profile if draft.profile.is_empty() => "nothing".to_string(),
            DraftKind::Profile => format!("profile {}", draft.profile),
            DraftKind::Actions => draft
                .actions
                .iter()
                .map(|action| action.kind.map_or("custom action", ActionKind::raw))
                .collect::<Vec<_>>()
                .join(", "),
        };
        let when = if when.is_empty() { "no condition".to_string() } else { when.join(", ") };
        format!("{when} → {then}")
    }
}

#[cfg(test)]
mod tests;
