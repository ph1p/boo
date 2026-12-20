//! `boo`: the agent crew from any shell or script in a Boo terminal
//! (`~/.boo/bin/boo`). Any process can join: a script can start a helper
//! agent and the helper's answer comes back to it.
//!
//! ```text
//! boo agents                          list agents with handles
//! boo run [--agent codex] [--name N] [--model M] "prompt"
//! boo run --crew <name> [goal]        start a crew's lead; no name lists crews
//! boo send t3 "text"                  message an agent (or `parent`)
//! boo inbox                           read messages waiting for this tab
//! boo wait t3                         block until t3 finishes its turn
//! boo read t3 [--lines N]             print t3's screen
//! boo close t3                        close a helper you started
//! boo card add|list|done|block ...    the crew's board of cards
//! boo status working|blocked|done|error [message]
//! boo recipe list|export|import      share workspace layouts as files or links
//! boo remote status|install|uninstall <host>   Boo Server on SSH hosts
//! ```
//!
//! Port of `Boo/Services/BooCLI.swift`; the two must answer alike.

use boo_ipc::{Failure, Message, MessageExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

mod card;
mod crews;
pub mod hook;
mod recipes;
mod remote;

/// What the command prints and its exit status. Status 0 prints to stdout,
/// anything else to stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub text: String,
    pub status: i32,
}

impl Output {
    pub fn new(text: impl Into<String>, status: i32) -> Self {
        Output { text: text.into(), status }
    }
}

/// The names `boo run --agent` accepts, as Boo's agent adapters define them.
pub use boo_ipc::AGENT_KINDS;

/// The values `boo tmux mode` accepts (`TmuxMode` in Swift).
pub const TMUX_MODES: &[&str] = &["always", "ask", "never"];

pub fn usage() -> String {
    format!(
        r#"usage: boo <command> [args]

Agents
  agents                       Agents in every Boo window, with handles (t1, t2, ...)
  run [options] <prompt>       Start a helper agent in a tab next to this one, in this
                               folder; it reports back to this tab
      --agent {}
      --name <name>            Name of its tab
      --model <model>
      --profile <name>         Profile for the helper's terminal (default: the usual rules)
  run --crew <name> [goal]     Start a crew's lead in a new tab, from .boo/crews/<name>.md
                               or ~/.boo/crews; without a name, list the crews
  send <to> <text>             Message an agent: a handle (t3), parent, or tab id.
                               Delivered when it finishes its current turn.
  wait <agent> [--timeout S]   Block until the agent finishes its turn, asks or exits;
                               prints its answer. Exit 0 done, 1 error/exited, 3 asks,
                               124 still working after S seconds (default 540,
                               0 waits forever): call it again
  read <agent> [--lines N]     Print the agent's screen (default 60 lines)
  close <agent>                Close a helper you started with run, once you are
                               done with it
  inbox                        Read and clear messages waiting for this tab (for
                               programs Boo does not know as agents)
  status <state> [message]     Report this tab's state: working, blocked, done, error
  card add <title> [options]   Add a card to your crew's board; prints its number
      --owner <handle>         Who works on it (none: the lead does)
      --after <n,n>            Cards that must be done first
      --criteria <text>        When it counts as done
      --accept                 The lead accepts it after the member is done
      --agent <kind>, --model <model>
  card list [--json]           The board: number, state, owner, title, after, member
  card show <n>                One card in full
  card take <n>                Work on a card: it is yours, in progress
  card done <n> [note]         Mark a card done (with --accept: ready for review)
  card block <n> <reason>      Mark a card blocked, with why
  card reopen <n> [note]       Back to todo
  card limit <n>               At most n members at once (default 4)
  card clear                   Drop the board

Workspace
  panel <name> [--direction D] [--focus]
                               Show a sidebar panel (Git, Agents, ...) as an island: a
                               tab of its own in a split beside this pane. D: right
                               (default), down, left, up or auto
  layout save|forget [--global]
                               New workspaces in this folder (--global: in any folder
                               without its own) open with this layout, islands included;
                               forget drops it
  recipe list|path             Saved workspace layouts (recipes) and where they live
  recipe export <name> [file]  Print a recipe or write it to a file, to share it
  recipe import <file|url> [--name N] [--force]
                               Save a recipe from a file, link or gist (- reads stdin)
  shortcuts [--json]           Keyboard shortcuts of the running Boo (menu, command, keys)
  tmux mode [always|ask|never] Print or set what a plain `tmux` in a Boo shell does

Remote
  remote status [host]         SSH hosts with a Boo Server tunnel and their state
  remote install <host>        Copy Boo Server to the host (~/.local/bin) and connect
  remote uninstall <host>      End the host's Boo terminals and remove Boo Server

MCP
  mcp                          Serve Boo's MCP tools on stdin and stdout, for an
                               agent's MCP config (same as boo-mcp)"#,
        AGENT_KINDS.join("|")
    )
}

/// The usage lines of one command (`boo help wait`), or None if it has none.
pub fn command_usage(name: &str) -> Option<String> {
    let mut lines = Vec::new();
    let mut inside = false;
    let text = usage();
    for line in text.lines() {
        let entry = line.strip_prefix("  ").filter(|rest| !rest.starts_with(' '));
        if let Some(entry) = entry {
            inside = entry == name || entry.starts_with(&format!("{name} "));
        } else if !line.starts_with("    ") {
            inside = false;
        }
        if inside {
            lines.push(line);
        }
    }
    (!lines.is_empty()).then(|| format!("usage: boo <command> [args]\n\n{}", lines.join("\n")))
}

/// `boo browser` without a valid action. Kept out of `usage`: Boo cannot
/// drive its browser for agents yet, and every Boo refuses these commands.
pub const BROWSER_USAGE: &str = r#"usage: boo browser <action> [args]

Not available yet: this Boo refuses browser commands.
  browser open <url> [--show] [--viewport V] [--mobile]
                               Open a page in a tab behind this one and wait for it
  browser go <url>|back|forward|reload
  browser read [selector] [--html] [--max N]
                               The page's text (or HTML)
  browser shot [file.png] [--full]
                               Save a screenshot (--full: the whole page); prints its path
  browser viewport [V] [--mobile]
                               Simulate a screen size: mobile, tablet, laptop, desktop,
                               WIDTHxHEIGHT or fill (default for open: 1280x800);
                               --mobile sends a phone user agent. No V prints it
  browser console [--clear]    Console output and uncaught errors since the page loaded
  browser click <selector>     Click an element; --text <label> clicks a link or button
  browser type [--selector S] [--submit] <text>
                               Fill an input (default: the focused one)
  browser eval <js>            Run JavaScript in the page; prints the value
  browser ls                   Browser tabs; * marks the ones you opened
  browser close                Close a tab you opened
  Each takes --tab <id> (default: the tab you used last)."#;

pub const BROWSER_PENDING: &str =
    "waiting for your approval in Boo; it runs once allowed (“Allow for this tab” skips the card next time)";

/// `boo wait` without `--timeout`: under the 10-minute cap of agent shell tools.
pub const DEFAULT_WAIT_TIMEOUT: f64 = 540.0;

/// Sends one request to Boo and returns its reply.
pub type Send<'a> = dyn FnMut(&Message) -> Result<Message, Failure> + 'a;

fn non_empty(env: &HashMap<String, String>, key: &str) -> Option<String> {
    env.get(key).filter(|v| !v.is_empty()).cloned()
}

/// The tab and pane Boo knows `token`'s terminal in (one `whoami` request);
/// None when Boo is older or the request fails, so callers keep the env ids.
fn whoami(send: &mut Send<'_>, token: &str) -> Option<(Option<String>, Option<String>)> {
    let reply = send(&boo_ipc::msg! {"cmd" => "whoami", "token" => token}).ok()?;
    if reply.bool("ok") != Some(true) {
        return None;
    }
    let id = |key: &str| reply.str(key).filter(|v| !v.is_empty()).map(str::to_string);
    Some((id("tab_id"), id("pane_id")))
}

/// Runs `boo <arguments>`. `send` reaches Boo's socket and `sleep` waits
/// between polls; tests replace both.
pub fn run(
    arguments: &[String],
    env: &HashMap<String, String>,
    cwd: &str,
    send: &mut Send<'_>,
    sleep: &mut dyn FnMut(f64),
) -> Output {
    let Some(command) = arguments.first() else { return Output::new(usage(), 2) };
    let mut rest: Vec<String> = arguments[1..].to_vec();
    let mut pane = non_empty(env, "BOO_PANE_ID");
    let mut tab = non_empty(env, "BOO_TAB_ID");
    let token = non_empty(env, "BOO_TOKEN");
    // A shell reattached through the PTY daemon keeps the ids of its first tab;
    // only the token is always right, so ask Boo which tab and pane it is in.
    if matches!(command.as_str(), "agents" | "ls" | "wait" | "status") {
        if let Some(token) = &token {
            if let Some((own_tab, own_pane)) = whoami(send, token) {
                tab = own_tab.or(tab);
                pane = own_pane.or(pane);
            }
        }
    }

    // `from_pane: false` for commands that target another tab, where the
    // caller's pane would route the command to the caller instead.
    let mut request = |message: Message, from_pane: bool| -> Result<Message, Failure> {
        let mut message = message;
        if from_pane {
            if let Some(pane) = &pane {
                message.entry("pane_id").or_insert_with(|| json!(pane));
            }
        }
        if let Some(token) = &token {
            message.insert("token".into(), json!(token));
        }
        let reply = send(&message)?;
        if reply.bool("ok") != Some(true) {
            let fallback = format!("Boo refused {}", message.get("cmd").and_then(Value::as_str).unwrap_or_default());
            return Err(Failure(reply.str("error").map(str::to_string).unwrap_or(fallback)));
        }
        Ok(reply)
    };

    let result: Result<Output, Failure> = (|| {
        Ok(match command.as_str() {
            "agents" | "ls" => {
                Output::new(agents_table(&request(boo_ipc::msg! {"cmd" => "agent_inbox"}, true)?, tab.as_deref()), 0)
            }
            "run" => {
                let mut message = boo_ipc::msg! {"cmd" => "new_agent_task", "cwd" => cwd};
                while let Some(flag) = rest.first().filter(|f| f.starts_with("--")).cloned() {
                    rest.remove(0);
                    match flag.as_str() {
                        // Kept for old scripts: every helper starts next to this tab.
                        "--here" => {}
                        "--agent" | "--name" | "--model" | "--profile" => {
                            if rest.is_empty() {
                                return Ok(Output::new(format!("{flag} needs a value"), 2));
                            }
                            message.insert(flag[2..].to_string(), json!(rest.remove(0)));
                        }
                        "--crew" => {
                            let Some(name) = rest.first().filter(|name| !name.starts_with("--")).cloned() else {
                                let reply = request(boo_ipc::msg! {"cmd" => "crews", "cwd" => cwd}, true)?;
                                return Ok(crews::crews_text(&json!(reply)));
                            };
                            rest.remove(0);
                            message.insert("crew".into(), json!(name));
                        }
                        "--" => break,
                        _ => return Ok(Output::new(format!("unknown option {flag}\n\n{}", usage()), 2)),
                    }
                }
                let prompt = rest.join(" ");
                if let Some(crew) = message.str("crew").map(str::to_string) {
                    message.insert("prompt".into(), json!(prompt));
                    let reply = request(message, true)?;
                    if reply.str("status") == Some("pending") {
                        return Ok(Output::new("waiting for your approval in Boo", 0));
                    }
                    let handle = reply.str("handle").unwrap_or("?");
                    return Ok(Output::new(format!("started crew {crew}: its lead is {handle}, in a new tab"), 0));
                }
                if prompt.is_empty() {
                    return Ok(Output::new(format!("missing prompt\n\n{}", usage()), 2));
                }
                message.insert("prompt".into(), json!(prompt));
                let reply = request(message, true)?;
                if reply.str("status") == Some("pending") {
                    return Ok(Output::new("waiting for your approval in Boo", 0));
                }
                let handle = reply.str("handle").unwrap_or("?");
                Output::new(format!("started {handle} next to this tab; it reports back here when done"), 0)
            }
            "send" => {
                if rest.len() < 2 {
                    return Ok(Output::new("usage: boo send <to> <text>", 2));
                }
                let to = rest.remove(0);
                let reply = request(boo_ipc::msg! {"cmd" => "agent_send", "to" => to, "text" => rest.join(" ")}, true)?;
                if reply.str("status") == Some("pending") {
                    return Ok(Output::new("waiting for your approval in Boo", 0));
                }
                let label = reply.str("to").unwrap_or(&to);
                Output::new(
                    if reply.str("status") == Some("queued") {
                        format!("queued for {label} (delivered when it finishes its turn)")
                    } else {
                        format!("sent to {label}")
                    },
                    0,
                )
            }
            "inbox" => {
                let reply = request(boo_ipc::msg! {"cmd" => "agent_messages"}, true)?;
                let messages: Vec<CrewMessage> = reply
                    .objects("messages")
                    .unwrap_or_default()
                    .into_iter()
                    .map(|m| CrewMessage {
                        from: m.str("from").unwrap_or("?").to_string(),
                        state: m.str("state").map(str::to_string),
                        text: m.str("text").unwrap_or_default().to_string(),
                    })
                    .collect();
                Output::new(envelope(&messages), 0)
            }
            "wait" => {
                let mut args = rest.clone();
                let Some(seconds) = take_value("--timeout", &mut args) else {
                    return Ok(Output::new("--timeout needs seconds", 2));
                };
                let Some(target) = args.first().cloned() else {
                    return Ok(Output::new("usage: boo wait <agent> [--timeout S]", 2));
                };
                // Bounded by default: an agent's shell tool kills a command after
                // at most 10 minutes and the agent then learns nothing.
                let mut timeout = Some(DEFAULT_WAIT_TIMEOUT);
                if let Some(seconds) = seconds {
                    match seconds.parse::<f64>() {
                        Ok(value) if value >= 0.0 && value.is_finite() => {
                            timeout = if value == 0.0 { None } else { Some(value) };
                        }
                        _ => return Ok(Output::new("--timeout needs seconds", 2)),
                    }
                }
                let output = wait(
                    &target,
                    tab.as_deref(),
                    timeout,
                    &mut || request(boo_ipc::msg! {"cmd" => "agent_inbox"}, true),
                    sleep,
                    WaitTiming::default(),
                )?;
                // The caller has the answer now; its queued report would repeat it.
                if output.status != 124 {
                    let _ = request(boo_ipc::msg! {"cmd" => "agent_collected", "tab_id" => target}, true);
                }
                output
            }
            "read" => {
                let mut args = rest.clone();
                let Some(count) = take_value("--lines", &mut args) else {
                    return Ok(Output::new("--lines needs a number", 2));
                };
                let Some(target) = args.first().cloned() else {
                    return Ok(Output::new("usage: boo read <agent> [--lines N]", 2));
                };
                let mut lines: i64 = 60;
                if let Some(count) = count {
                    match count.parse::<i64>() {
                        Ok(value) if value > 0 => lines = value,
                        _ => return Ok(Output::new("--lines needs a number", 2)),
                    }
                }
                let reply =
                    request(boo_ipc::msg! {"cmd" => "get_screen", "tab_id" => target, "lines" => lines}, false)?;
                Output::new(reply.str("text").unwrap_or_default(), 0)
            }
            "status" => {
                let event = match rest.first().map(String::as_str) {
                    Some("working") => "working",
                    Some("blocked") => "needs-input",
                    Some("done") => "done",
                    Some("error") => "error",
                    _ => return Ok(Output::new("usage: boo status working|blocked|done|error [message]", 2)),
                };
                if pane.is_none() {
                    return Ok(Output::new("run this inside a Boo terminal", 1));
                }
                let agent = env.get("BOO_AGENT").cloned().unwrap_or_else(|| "script".into());
                let mut message = boo_ipc::msg! {"cmd" => "agent_event", "event" => event, "agent" => agent};
                if let Some(tab) = &tab {
                    message.insert("tab_id".into(), json!(tab));
                }
                let text = rest[1..].join(" ");
                if !text.is_empty() {
                    message.insert(if event == "done" { "reply" } else { "message" }.into(), json!(text));
                }
                request(message, true)?;
                Output::new("", 0)
            }
            "close" => {
                if rest.len() != 1 {
                    return Ok(Output::new("usage: boo close <agent>", 2));
                }
                let target = rest[0].clone();
                let reply = request(boo_ipc::msg! {"cmd" => "agent_close", "tab_id" => target.clone()}, true)?;
                Output::new(format!("closed {}", reply.str("closed").unwrap_or(&target)), 0)
            }
            "card" => card::card(&rest, &mut |m| request(m.clone(), true))?,
            "browser" => browser(&rest, cwd, &mut |m| request(m.clone(), true))?,
            "tmux" => {
                let usage_line = "usage: boo tmux mode [always|ask|never]";
                if rest.first().map(String::as_str) != Some("mode") || rest.len() > 2 {
                    return Ok(Output::new(usage_line, 2));
                }
                let mut message = boo_ipc::msg! {"cmd" => "tmux_mode"};
                if rest.len() == 2 {
                    if !TMUX_MODES.contains(&rest[1].as_str()) {
                        return Ok(Output::new(usage_line, 2));
                    }
                    message.insert("mode".into(), json!(rest[1]));
                }
                let reply = request(message, false)?;
                Output::new(reply.str("mode").unwrap_or_default(), 0)
            }
            "shortcuts" => {
                let json = match rest.as_slice() {
                    [] => false,
                    [flag] if flag == "--json" => true,
                    _ => return Ok(Output::new("usage: boo shortcuts [--json]", 2)),
                };
                let reply = request(boo_ipc::msg! {"cmd" => "list_shortcuts"}, false)?;
                Output::new(shortcuts_text(&reply, json), 0)
            }
            "panel" => {
                let usage_line = "usage: boo panel <name> [--direction right|down|left|up|auto] [--focus]";
                let focus = recipes::take_flag("--focus", &mut rest);
                let Some(direction) = take_value("--direction", &mut rest) else {
                    return Ok(Output::new(usage_line, 2));
                };
                let [name] = &rest[..] else { return Ok(Output::new(usage_line, 2)) };
                if name.starts_with("--") {
                    return Ok(Output::new(usage_line, 2));
                }
                let mut message = boo_ipc::msg! {"cmd" => "open_panel", "focus" => focus, "panel" => name.as_str()};
                if let Some(direction) = direction {
                    message.insert("direction".into(), json!(direction));
                }
                let reply = request(message, true)?;
                let verb = if reply.bool("created") == Some(true) { "opened" } else { "focused" };
                Output::new(format!("{verb} {name} in pane {}", reply.str("pane_id").unwrap_or_default()), 0)
            }
            "layout" => {
                let usage_line = "usage: boo layout save|forget [--global]";
                let global = recipes::take_flag("--global", &mut rest);
                let action = match rest.iter().map(String::as_str).collect::<Vec<_>>()[..] {
                    ["save"] => "save_layout",
                    ["forget"] => "forget_layout",
                    _ => return Ok(Output::new(usage_line, 2)),
                };
                let reply = request(boo_ipc::msg! {"cmd" => action, "global" => global}, true)?;
                let text = match (action, reply.bool("forgot")) {
                    ("save_layout", _) => format!("saved {}", reply.str("path").unwrap_or_default()),
                    (_, Some(true)) => "forgot the layout".to_string(),
                    _ => "no saved layout".to_string(),
                };
                Output::new(text, 0)
            }
            "remote" => remote::run(&rest, &mut |message| request(message, false), sleep)?,
            "recipe" => recipes::run(&rest, env),
            "help" | "-h" | "--help" => match rest.first().map(String::as_str) {
                None => Output::new(usage(), 0),
                Some("browser") => Output::new(BROWSER_USAGE.to_string(), 0),
                Some(name) => match command_usage(name) {
                    Some(text) => Output::new(text, 0),
                    None => Output::new(format!("unknown command {name}\n\n{}", usage()), 2),
                },
            },
            _ => Output::new(format!("unknown command {command}\n\n{}", usage()), 2),
        })
    })();
    result.unwrap_or_else(|failure| Output::new(format!("boo: {failure}"), 1))
}

/// A message from another agent, as `boo inbox` prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrewMessage {
    pub from: String,
    pub state: Option<String>,
    pub text: String,
}

/// `<boo from="t2 docs" state="done">\ntext\n</boo>` blocks, blank-line separated.
pub fn envelope(messages: &[CrewMessage]) -> String {
    messages
        .iter()
        .map(|m| {
            let state = m.state.as_ref().map(|s| format!(" state=\"{s}\"")).unwrap_or_default();
            format!("<boo from=\"{}\"{state}>\n{}\n</boo>", m.from, m.text)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// `boo browser <action>`: one socket command per action.
pub fn browser(arguments: &[String], cwd: &str, request: &mut Send<'_>) -> Result<Output, Failure> {
    let mut args = arguments.to_vec();
    if args.is_empty() {
        return Ok(Output::new(BROWSER_USAGE, 2));
    }
    let action = args.remove(0);
    let mut message = Message::new();
    for (option, key) in
        [("--tab", "tab_id"), ("--selector", "selector"), ("--text", "text"), ("--viewport", "viewport")]
    {
        match take_value(option, &mut args) {
            None => return Ok(Output::new(format!("{option} needs a value"), 2)),
            Some(Some(value)) => {
                message.insert(key.into(), json!(value));
            }
            Some(None) => {}
        }
    }
    match take_value("--max", &mut args) {
        None => return Ok(Output::new("--max needs a value", 2)),
        Some(Some(max)) => match max.parse::<i64>() {
            Ok(number) if number > 0 => {
                message.insert("max_chars".into(), json!(number));
            }
            _ => return Ok(Output::new("--max needs a number", 2)),
        },
        Some(None) => {}
    }
    let flag = |args: &mut Vec<String>, name: &str| -> bool {
        match args.iter().position(|a| a == name) {
            Some(index) => {
                args.remove(index);
                true
            }
            None => false,
        }
    };
    let usage_error = |text: &str| Output::new(format!("usage: boo browser {text}"), 2);
    if flag(&mut args, "--mobile") {
        message.insert("mobile".into(), json!(true));
    }

    let set = |message: &mut Message, key: &str, value: Value| {
        message.insert(key.into(), value);
    };
    match action.as_str() {
        "open" => {
            let show = flag(&mut args, "--show");
            set(&mut message, "show", json!(show));
            let Some(url) = args.first() else {
                return Ok(usage_error("open <url> [--show] [--viewport V] [--mobile]"));
            };
            set(&mut message, "cmd", json!("browser_open"));
            set(&mut message, "url", json!(url));
        }
        "go" | "back" | "forward" | "reload" => {
            set(&mut message, "cmd", json!("browser_navigate"));
            if action == "go" {
                let Some(url) = args.first() else { return Ok(usage_error("go <url>")) };
                set(&mut message, "url", json!(url));
            } else {
                set(&mut message, "action", json!(action));
            }
        }
        "read" => {
            set(&mut message, "cmd", json!("browser_read"));
            if flag(&mut args, "--html") {
                set(&mut message, "format", json!("html"));
            }
            if let Some(selector) = args.first() {
                set(&mut message, "selector", json!(selector));
            }
        }
        "shot" | "screenshot" => {
            set(&mut message, "cmd", json!("browser_screenshot"));
            if flag(&mut args, "--full") {
                set(&mut message, "full_page", json!(true));
            }
            if let Some(path) = args.first() {
                let full = if Path::new(path).is_absolute() { path.clone() } else { join_path(cwd, path) };
                set(&mut message, "path", json!(full));
            }
        }
        "console" => {
            set(&mut message, "cmd", json!("browser_console"));
            let clear = flag(&mut args, "--clear");
            set(&mut message, "clear", json!(clear));
        }
        "click" => {
            set(&mut message, "cmd", json!("browser_click"));
            if let Some(selector) = args.first() {
                set(&mut message, "selector", json!(selector));
            }
            if !message.contains_key("selector") && !message.contains_key("text") {
                return Ok(usage_error("click <selector> | --text <label>"));
            }
        }
        "type" => {
            set(&mut message, "cmd", json!("browser_type"));
            let submit = flag(&mut args, "--submit");
            set(&mut message, "submit", json!(submit));
            if !message.contains_key("text") {
                if args.is_empty() {
                    return Ok(usage_error("type [--selector S] [--submit] <text>"));
                }
                set(&mut message, "text", json!(args.join(" ")));
            }
        }
        "eval" => {
            if args.is_empty() {
                return Ok(usage_error("eval <js>"));
            }
            set(&mut message, "cmd", json!("browser_eval"));
            set(&mut message, "js", json!(args.join(" ")));
        }
        "viewport" | "size" => {
            set(&mut message, "cmd", json!("browser_viewport"));
            if let Some(viewport) = args.first() {
                set(&mut message, "viewport", json!(viewport));
            }
        }
        "ls" | "list" => set(&mut message, "cmd", json!("browser_list")),
        "close" => {
            set(&mut message, "cmd", json!("browser_close"));
            if let Some(tab) = args.first() {
                set(&mut message, "tab_id", json!(tab));
            }
        }
        _ => return Ok(Output::new(format!("unknown browser command {action}\n\n{BROWSER_USAGE}"), 2)),
    }

    let reply = request(&message)?;
    if reply.str("status") == Some("pending") {
        return Ok(Output::new(BROWSER_PENDING, 0));
    }
    let short_id =
        |row: &Message| row.str("tab_id").unwrap_or_default().chars().take(8).collect::<String>().to_lowercase();
    let page = || {
        let title = reply.str("title").unwrap_or_default();
        let viewport = reply.object("viewport").and_then(|v| v.str("label")).map(|l| format!("[{l}]"));
        [
            Some(short_id(&reply)),
            (!title.is_empty()).then(|| title.to_string()),
            reply.str("url").map(str::to_string),
            viewport,
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("  ")
    };
    Ok(match message.str("cmd").unwrap_or_default() {
        "browser_read" => {
            let text = reply.str("text").unwrap_or_default();
            if reply.bool("truncated") == Some(true) {
                Output::new(format!("{text}\n[truncated]"), 0)
            } else {
                Output::new(text, 0)
            }
        }
        "browser_screenshot" => Output::new(reply.str("path").unwrap_or_default(), 0),
        "browser_console" => {
            let entries = reply.objects("entries").unwrap_or_default();
            if entries.is_empty() {
                return Ok(Output::new("no console messages", 0));
            }
            let lines: Vec<String> = entries
                .iter()
                .map(|e| format!("[{}] {}", e.str("level").unwrap_or("log"), e.str("text").unwrap_or_default()))
                .collect();
            Output::new(lines.join("\n"), 0)
        }
        "browser_eval" => Output::new(reply.str("result").unwrap_or_default(), 0),
        "browser_list" => {
            let tabs = reply.objects("tabs").unwrap_or_default();
            if tabs.is_empty() {
                return Ok(Output::new("no browser tabs", 0));
            }
            let lines: Vec<String> = tabs
                .iter()
                .map(|tab| {
                    let mark = if tab.bool("owned") == Some(true) { "*" } else { " " };
                    format!(
                        "{} {mark} {}  {}",
                        short_id(tab),
                        tab.str("title").unwrap_or_default(),
                        tab.str("url").unwrap_or_default()
                    )
                })
                .collect();
            Output::new(lines.join("\n"), 0)
        }
        "browser_close" => Output::new("closed", 0),
        "browser_click" => Output::new(format!("clicked {}\n{}", reply.str("clicked").unwrap_or_default(), page()), 0),
        _ => Output::new(page(), 0),
    })
}

fn join_path(base: &str, path: &str) -> String {
    Path::new(base).join(path).to_string_lossy().into_owned()
}

/// "45s", "9m", "9m 30s".
pub fn duration(seconds: f64) -> String {
    let total = seconds as i64;
    if total < 60 {
        return format!("{total}s");
    }
    if total % 60 == 0 {
        format!("{}m", total / 60)
    } else {
        format!("{}m {}s", total / 60, total % 60)
    }
}

/// Poll pacing for [`wait`], in seconds.
#[derive(Debug, Clone, Copy)]
pub struct WaitTiming {
    pub interval: f64,
    /// How long an idle agent must stay idle before its reply counts.
    pub settle: f64,
    /// The same for a helper that has not had a turn yet.
    pub fresh_settle: f64,
}

impl Default for WaitTiming {
    fn default() -> Self {
        WaitTiming { interval: 1.0, settle: 3.0, fresh_settle: 60.0 }
    }
}

fn same_tab(value: Option<&str>, id: &str) -> bool {
    value.is_some_and(|v| v.to_lowercase() == id.to_lowercase())
}

/// Polls `agent_inbox` until `target` stops working. A turn that ended before
/// the agent was seen working counts once it stays idle for `settle` seconds,
/// so `boo run` then `boo wait` does not return the previous turn's state.
pub fn wait(
    target: &str,
    caller: Option<&str>,
    timeout: Option<f64>,
    poll: &mut dyn FnMut() -> Result<Message, Failure>,
    sleep: &mut dyn FnMut(f64),
    timing: WaitTiming,
) -> Result<Output, Failure> {
    let reference = target.to_lowercase();
    let mut wanted = target.to_string();
    if reference.parse::<i64>().is_ok() {
        wanted = format!("t{reference}");
    } else if reference.starts_with('t') && reference[1..].parse::<i64>().is_ok() {
        wanted = reference.clone();
    }
    let mut waited = 0.0;
    let mut saw_working = false;
    let mut saw_agent = false;
    let mut queued_for = 0.0;
    loop {
        let reply = poll()?;
        let rows: Vec<Message> = reply.objects("items").unwrap_or_default().into_iter().cloned().collect();
        if reference == "parent" {
            // The caller's row names its parent's handle; once found, a parent
            // that disappears has exited.
            let parent = caller
                .and_then(|caller| rows.iter().find(|r| same_tab(r.str("tab_id"), caller)))
                .and_then(|own| own.str("parent"));
            if let Some(parent) = parent {
                wanted = parent.to_string();
            } else if !saw_agent {
                return Ok(Output::new("this tab has no parent agent", 1));
            }
        }
        let row = rows.iter().find(|r| r.str("handle") == Some(wanted.as_str()) || same_tab(r.str("tab_id"), target));
        if let Some(row) = row {
            saw_agent = true;
            if let Some(handle) = row.str("handle") {
                wanted = handle.to_string();
            }
            let state = row.str("state").unwrap_or_default();
            // A fresh row has not had a turn yet: a new helper still starting up.
            let fresh = row.bool("fresh") == Some(true);
            // A message still queued for it starts its next turn: the reply
            // on hand answers the previous one. Waits at most a minute for it.
            let queued = row.int("queued").unwrap_or(0) > 0 && state == "done" && queued_for < 60.0;
            queued_for = if queued { queued_for + timing.interval } else { 0.0 };
            if state == "working" || queued {
                saw_working = true;
            } else if saw_working || waited >= if fresh { timing.fresh_settle } else { timing.settle } {
                let text = |key: &str| row.str(key).unwrap_or_default().to_string();
                return Ok(match state {
                    "done" if fresh => Output::new(format!("{wanted} idles at its prompt"), 0),
                    "done" => Output::new(if text("reply").is_empty() { text("message") } else { text("reply") }, 0),
                    "needs-input" => Output::new(format!("{wanted} asks: {}", text("message")), 3),
                    _ => Output::new(format!("{wanted} stopped: {}", text("message")), 1),
                });
            }
        } else if saw_agent {
            return Ok(Output::new(format!("{wanted} exited"), 1));
        } else if waited >= 30.0 {
            return Ok(Output::new(format!("no agent {target} (boo agents lists handles)"), 1));
        }
        if let Some(timeout) = timeout {
            if waited >= timeout {
                let status = row
                    .and_then(|r| r.str("message"))
                    .map(|m| if m.is_empty() { String::new() } else { format!(" ({m})") })
                    .unwrap_or_default();
                return Ok(Output::new(
                    format!("{wanted} still working after {}{status}; run boo wait {wanted} again", duration(waited)),
                    124,
                ));
            }
        }
        sleep(timing.interval);
        waited += timing.interval;
    }
}

/// Removes `name value` (or `name=value`) from `args` wherever it appears.
/// `Some(None)` when the option is absent, `None` when it has no value.
pub fn take_value(name: &str, args: &mut Vec<String>) -> Option<Option<String>> {
    let prefix = format!("{name}=");
    if let Some(index) = args.iter().position(|a| a.starts_with(&prefix)) {
        let value = args.remove(index)[prefix.len()..].to_string();
        return if value.is_empty() { None } else { Some(Some(value)) };
    }
    let Some(index) = args.iter().position(|a| a == name) else { return Some(None) };
    if index + 1 >= args.len() {
        return None;
    }
    let value = args[index + 1].clone();
    args.drain(index..=index + 1);
    Some(Some(value))
}

/// Pads or cuts `text` to exactly `width` characters (Swift's `padding(toLength:)`).
fn pad(text: &str, width: usize) -> String {
    let mut out: String = text.chars().take(width).collect();
    let count = out.chars().count();
    out.extend(std::iter::repeat_n(' ', width - count));
    out
}

/// `t1  working      fix-tests      parent t0` rows, crew first. `you` is
/// the caller's tab: an agent does not know its own tab's title.
pub fn agents_table(reply: &Message, you: Option<&str>) -> String {
    let mut rows = reply.objects("items").or_else(|| reply.objects("agents")).unwrap_or_default();
    if rows.is_empty() {
        return "no agents".into();
    }
    let number = |row: &Message| -> i64 {
        let handle = row.str("handle").unwrap_or_default();
        handle.chars().skip(1).collect::<String>().parse().unwrap_or(0)
    };
    // A tab outside every window has no title: say which agent and where.
    let name = |row: &Message| -> String {
        if let Some(name) = row.str("name").filter(|n| !n.is_empty()) {
            return name.to_string();
        }
        let folder = row
            .str("cwd")
            .map(|cwd| {
                let last = Path::new(cwd).file_name().map(|f| f.to_string_lossy().into_owned());
                format!(" in {}", last.unwrap_or_else(|| cwd.to_string()))
            })
            .unwrap_or_default();
        format!("{}{folder}", row.str("agent").unwrap_or("agent"))
    };
    rows.sort_by_key(|row| number(row));
    rows.iter()
        .map(|row| {
            let mut line =
                [pad(row.str("handle").unwrap_or("?"), 4), pad(row.str("state").unwrap_or_default(), 12), name(row)]
                    .join(" ");
            if let Some(you) = you {
                if row.str("tab_id") == Some(you) {
                    line.push_str("  (you)");
                }
            }
            if let Some(parent) = row.str("parent") {
                line.push_str(&format!("  (from {parent})"));
            }
            if let Some(queued) = row.int("queued").filter(|q| *q > 0) {
                line.push_str(&format!("  [{queued} queued]"));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `boo shortcuts`: the bound commands as a table of menu, command and keys,
/// or all of them (unbound ones with an empty `label`) as a JSON array.
pub fn shortcuts_text(reply: &Message, json: bool) -> String {
    let rows = reply.objects("shortcuts").unwrap_or_default();
    if rows.is_empty() && !json {
        return "No keyboard shortcuts (headless Boo).".into();
    }
    if json {
        return Value::Array(rows.into_iter().cloned().map(Value::Object).collect()).to_string();
    }
    let bound: Vec<&Message> =
        rows.iter().copied().filter(|row| row.str("label").is_some_and(|l| !l.is_empty())).collect();
    if bound.is_empty() {
        return "no shortcuts".into();
    }
    let width = |key: &str| bound.iter().map(|row| row.str(key).unwrap_or_default().chars().count()).max().unwrap_or(0);
    let (menus, titles) = (width("menu"), width("title"));
    bound
        .iter()
        .map(|row| {
            let cell = |key: &str, to: usize| pad(row.str(key).unwrap_or_default(), to);
            format!("{} {} {}", cell("menu", menus), cell("title", titles), row.str("label").unwrap_or_default())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests;
