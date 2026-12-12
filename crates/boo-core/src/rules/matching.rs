//! Matching rules against a tab's context, and the glob patterns they use.

use super::*;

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

fn regex_cache() -> &'static Mutex<HashMap<String, Option<Regex>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Regex>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cached(key: String, build: impl FnOnce() -> Option<Regex>) -> Option<Regex> {
    let mut cache = regex_cache().lock().unwrap_or_else(|e| e.into_inner());
    cache.entry(key).or_insert_with(build).clone()
}

pub(super) fn output_regex(pattern: &str) -> Option<Regex> {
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
