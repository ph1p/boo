//! `~/.boo/rules.json`: when a tab's context (and optionally its output)
//! matches, switch its profile or fire trigger actions. Parsing, matching,
//! and the loose-JSON document the Settings form edits.

mod document;
mod draft;
mod matching;

pub use document::*;
pub use draft::*;
pub use matching::*;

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

#[cfg(test)]
mod tests;
