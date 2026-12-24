//! Handing terminal context to a coding agent: a selection or the output of
//! the last command, composed as a fenced block for the agent's prompt.
//! Pasting it and bringing the agent's tab forward is the app's part.

use std::borrow::Cow;

use super::inbox::{AgentInbox, Item};
use super::AgentHost;
use crate::path::last_path_component;
use crate::Id;

/// Where the handed-over text comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Selection,
    /// The output of `command`; `exit_code` None while it still runs.
    Output {
        command: String,
        exit_code: Option<i32>,
    },
}

/// Longest text handed over; longer output keeps its end, where errors are.
pub const MAX_CHARACTERS: usize = 60_000;

/// Agents that can receive context from `source_tab`: those in the source's
/// workspace first, then the most recently active.
pub fn targets<'a>(source_tab: Option<Id>, inbox: &'a AgentInbox, host: &dyn AgentHost) -> Vec<&'a Item> {
    let source_workspace = source_tab.and_then(|tab| host.locate(tab)).map(|location| location.workspace_id);
    let mut targets: Vec<(&Item, bool)> = inbox
        .items
        .values()
        .filter(|item| Some(item.tab_id) != source_tab)
        .filter_map(|item| {
            host.locate(item.tab_id).map(|location| (item, Some(location.workspace_id) == source_workspace))
        })
        .collect();
    targets.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.updated_at.total_cmp(&a.0.updated_at)));
    targets.into_iter().map(|(item, _)| item).collect()
}

/// "Claude — boo" or "Claude — api (monorepo)": agent, folder and workspace.
pub fn label(item: &Item, host: &dyn AgentHost) -> String {
    let agent = AgentInbox::display_name(&item.agent);
    let Some(location) = host.locate(item.tab_id) else { return agent };
    let folder = item.cwd.as_deref().map(last_path_component).unwrap_or("");
    let workspace = location.workspace_name;
    if folder.is_empty() || folder == workspace {
        format!("{agent} — {workspace}")
    } else {
        format!("{agent} — {folder} ({workspace})")
    }
}

/// First message for an agent started from a failed command.
pub fn fix_request(composed: &str) -> String {
    format!("This command failed. Find out why and fix it.\n\n{composed}")
}

/// The block pasted into the agent: a one-line header and the text fenced.
/// `redact` masks the secrets in both.
pub fn compose(text: &str, source: &Source, cwd: Option<&str>, redact: bool) -> String {
    let clean = |text| if redact { crate::redact::redact(text) } else { Cow::Borrowed(text) };
    let text = &*clean(text);
    let mut body = text;
    let mut truncated = false;
    let count = text.chars().count();
    if count > MAX_CHARACTERS {
        let start = text.char_indices().nth(count - MAX_CHARACTERS).map(|(index, _)| index).unwrap_or(0);
        body = &text[start..];
        if let Some(newline) = body.find('\n') {
            body = &body[newline + 1..];
        }
        truncated = true;
    }
    let place = cwd.map(|cwd| format!(" in {}", abbreviating_with_tilde(cwd, home().as_deref()))).unwrap_or_default();
    let mut header = match source {
        Source::Selection => format!("From my terminal{place}:"),
        Source::Output { command, exit_code } => {
            let first_line = command.split('\n').next().unwrap_or(command);
            let status = match exit_code {
                Some(0) => String::new(),
                Some(code) => format!(" (exit code {code})"),
                None => " (still running)".to_string(),
            };
            format!("Output of `{}`{status}{place}:", clean(first_line))
        }
    };
    if truncated {
        header.push_str(" (end only, it was longer)");
    }
    format!("{header}\n{}", fenced(body))
}

/// `text` in a markdown code block whose fence is longer than any backtick
/// run inside, so pasted terminal text can't close it early.
pub fn fenced(text: &str) -> String {
    let fence = "`".repeat(longest_backtick_run(text).saturating_add(1).max(3));
    format!("{fence}\n{text}\n{fence}\n")
}

fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0;
    let mut run = 0;
    for character in text.chars() {
        run = if character == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    longest
}

fn home() -> Option<String> {
    std::env::var("HOME").ok().filter(|home| !home.is_empty())
}

/// `path` with the home folder written as `~`.
pub fn abbreviating_with_tilde(path: &str, home: Option<&str>) -> String {
    let Some(home) = home.map(|home| home.trim_end_matches('/')).filter(|home| !home.is_empty()) else {
        return path.to_string();
    };
    if path == home {
        return "~".to_string();
    }
    match path.strip_prefix(home) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// The output of `command` at the end of `screen` (terminal text, scrollback
/// included). Finds the last line where the command was typed and takes
/// what follows, minus the prompt drawn after it. Prompt lines are found by
/// matching the lines above the command line against the screen's last
/// lines, so multi-line prompts work. `finished` false: the command still
/// runs, so there is no prompt after it.
pub fn output(command: &str, screen: &str, finished: bool) -> Option<String> {
    let command_lines: Vec<&str> = command.trim().split('\n').collect();
    let first = command_lines.first().map(|line| line.trim_matches([' ', '\t'])).filter(|line| !line.is_empty())?;
    let mut lines: Vec<&str> = screen.split('\n').map(|line| line.trim_end_matches([' ', '\t', '\r'])).collect();
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    let end = if finished { lines.len().checked_sub(1)? } else { lines.len() };
    if end == 0 {
        return None;
    }
    let command_line = (0..end)
        .rev()
        .find(|&index| lines[index].ends_with(first))
        .or_else(|| (0..end).rev().find(|&index| lines[index].contains(first)))?;
    let output_start = command_line + command_lines.len();
    let mut output_end = end;
    if finished {
        // Prompt lines above the current prompt's last line repeat the ones
        // above the command line (blank separator, path, git branch...).
        let mut offset = 1;
        while offset <= command_line
            && end - offset >= output_start
            && lines[command_line - offset] == lines[end - offset]
        {
            offset += 1;
        }
        output_end = end - (offset - 1);
    }
    if output_start >= output_end {
        return Some(String::new());
    }
    let mut output = &lines[output_start..output_end];
    while output.first().is_some_and(|line| line.trim_matches([' ', '\t']).is_empty()) {
        output = &output[1..];
    }
    while output.last().is_some_and(|line| line.trim_matches([' ', '\t']).is_empty()) {
        output = &output[..output.len() - 1];
    }
    Some(output.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_between_multi_line_prompts() {
        let screen = "(ctx)\n~/app on main\n➜ ls\nold\n(ctx)\n~/app on main\n➜ pnpm test\nFAIL a.test.ts\n  expected 1, got 2\n\n(ctx)\n~/app on main\n➜  \n\n\n";
        assert_eq!(output("pnpm test", screen, true).as_deref(), Some("FAIL a.test.ts\n  expected 1, got 2"));
    }

    #[test]
    fn output_with_single_line_prompt_and_blank_separator() {
        let screen = "\n$ make\ncc main.c\nmain.c:3: error: x\n\n$ ";
        assert_eq!(output("make", screen, true).as_deref(), Some("cc main.c\nmain.c:3: error: x"));
    }

    #[test]
    fn picks_last_run_and_handles_no_output() {
        assert_eq!(output("date", "$ date\nMon\n$ date\nTue\n$", true).as_deref(), Some("Tue"));
        let screen = "$ date\nMon\n$ true\n$";
        assert_eq!(output("true", screen, true).as_deref(), Some(""));
        assert_eq!(output("cargo build", screen, true), None);
        assert_eq!(output("  ", screen, true), None);
        assert_eq!(output("x", "", true), None);
    }

    #[test]
    fn running_command_keeps_last_lines() {
        let screen = "$ pnpm dev\nready on :3000\nerror: port in use";
        assert_eq!(output("pnpm dev", screen, false).as_deref(), Some("ready on :3000\nerror: port in use"));
    }

    #[test]
    fn multi_line_command_skips_its_continuation_lines() {
        let screen = "$ for f in a b; do\n> echo $f\n> done\na\nb\n$";
        assert_eq!(output("for f in a b; do\necho $f\ndone", screen, true).as_deref(), Some("a\nb"));
    }

    #[test]
    fn compose_headers_and_fences() {
        let source = Source::Output { command: "pnpm test\n--watch".into(), exit_code: Some(1) };
        assert_eq!(
            compose("boom", &source, Some("/tmp/app"), true),
            "Output of `pnpm test` (exit code 1) in /tmp/app:\n```\nboom\n```\n"
        );
        let source = Source::Output { command: "make".into(), exit_code: Some(0) };
        assert_eq!(compose("ok", &source, None, true), "Output of `make`:\n```\nok\n```\n");
        let source = Source::Output { command: "dev".into(), exit_code: None };
        assert!(compose("x", &source, None, true).starts_with("Output of `dev` (still running):"));
        assert_eq!(
            compose("use ```js``` here", &Source::Selection, None, true),
            "From my terminal:\n````\nuse ```js``` here\n````\n",
            "fence outlasts backticks in the text"
        );
        assert_eq!(fix_request("x"), "This command failed. Find out why and fix it.\n\nx");
        assert_eq!(abbreviating_with_tilde("/Users/a/app", Some("/Users/a")), "~/app");
        assert_eq!(abbreviating_with_tilde("/Users/ab", Some("/Users/a")), "/Users/ab");
    }

    #[test]
    fn compose_masks_secrets_when_asked() {
        let source = Source::Output { command: "API_KEY=abcdefgh make".into(), exit_code: Some(1) };
        let masked = compose("API_KEY=abcdefgh", &source, None, true);
        assert_eq!(masked, "Output of `API_KEY=******** make` (exit code 1):\n```\nAPI_KEY=********\n```\n");
        assert!(!compose("API_KEY=abcdefgh", &source, None, false).contains('*'));
    }

    #[test]
    fn compose_keeps_the_end_of_long_output() {
        let long = (1..=20_000).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
        let message = compose(&long, &Source::Selection, None, true);
        assert!(message.starts_with("From my terminal: (end only, it was longer)\n```\nline "));
        assert!(message.ends_with("line 20000\n```\n"));
        assert!(message.chars().count() < MAX_CHARACTERS + 200);
    }
}
