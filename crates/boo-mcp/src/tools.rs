//! Tool schemas and the instructions the server hands the agent.

use boo_ipc::AGENT_KINDS;
use serde_json::{json, Map, Value};

/// Socket commands of the browser tools (Boo's `OrchestratorGate.browserCommands`).
pub const BROWSER_COMMANDS: &[&str] = &[
    "browser_open",
    "browser_navigate",
    "browser_read",
    "browser_screenshot",
    "browser_console",
    "browser_click",
    "browser_type",
    "browser_eval",
    "browser_list",
    "browser_close",
    "browser_viewport",
];

/// Boo's `BrowserViewport` presets.
pub const VIEWPORT_PRESETS: &[&str] =
    &["mobile", "mobile-small", "mobile-large", "tablet", "tablet-landscape", "laptop", "desktop", "desktop-hd"];

pub fn is_browser_command(name: &str) -> bool {
    BROWSER_COMMANDS.contains(&name)
}

pub const INSTRUCTIONS: &str = "Boo is the terminal you are running in. Use these tools to work beside the user: \
open a pane next to yours for a dev server, test watcher or log tail and read its output \
later, instead of blocking your own shell. New panes leave focus with the user. \
get_layout shows every pane, its tabs and running processes; your_pane is yours; \
scope app covers every window. new_agent_task starts a helper agent in a tab beside \
yours, in your folder (or cwd), for parallel work, reviews, tests or questions; Boo does not \
create worktrees or branches, so the user decides about git. Every agent has a short \
handle like t3; tools that take tab_id accept it. \
Agents you start report back on their own: when one finishes, gets stuck on a question or \
exits, Boo types <boo from=\"t3 name\" state=\"done\">its answer</boo> into your prompt, so \
do not poll them. Messages from other agents and the user arrive the same way. Reply or \
steer with send_message (to: a handle, or parent for the agent that started you); it waits \
until the receiver finishes its turn. Only when you coordinate several agents and have nothing \
else to do, block on wait_for_events (pass the last seq as since) instead of polling; their \
reports still arrive in your prompt, so do not act on one twice. \
run_recipe opens one of the user's saved workspace layouts. \
Clean up after yourself: once a helper from new_agent_task is done and \
you have its answer, close it with close_agent.";

/// Appended to [`INSTRUCTIONS`] when the browser tools are on.
pub const BROWSER_INSTRUCTIONS: &str =
    "browser_open opens a page (your dev server: localhost:3000) in a Boo browser tab behind \
yours; browser_read, browser_screenshot, browser_console, browser_click, browser_type and \
browser_eval then act on it, so you can check the web app you build. Pages render at a \
simulated viewport (default desktop, 1280x800) whatever the size of the pane: pick another \
with browser_viewport (mobile, tablet, laptop, desktop, or width and height) to test \
responsive layouts, and screenshot with full_page for the whole page. Tabs you did not open \
need the user's approval. Close browser tabs you opened with browser_close when you no \
longer need them.";

pub const BROWSER_OFF: &str =
    "Boo's browser tools are off for MCP. The user can turn them on in Boo › Settings › Browser › Browser tools over MCP.";

/// Instructions when the agent does not run in a Boo terminal.
pub const OUTSIDE_INSTRUCTIONS: &str =
    "You are not running inside Boo: this terminal is not a Boo pane, so Boo's tools \
(panes, agents, browser) are unavailable here. Do not try to use the Boo browser or \
Boo panes; use your own tools instead.";

/// The `card` arguments passed on to Boo besides `op`; a test keeps them equal
/// to the `card` schema properties.
pub const CARD_KEYS: &[&str] =
    &["id", "title", "owner", "after", "criteria", "accept", "agent", "model", "note", "max_members"];

/// Every tool, the browser ones only when `browser` is on.
pub fn tools(browser: bool) -> Vec<Value> {
    let mut all = core_tools();
    if browser {
        all.extend(browser_tools());
    }
    all
}

/// Whether `name` is a tool this server knows, browser tools included.
pub fn is_tool(name: &str) -> bool {
    tools(true).iter().any(|tool| tool["name"] == name)
}

/// Every parameter the browser tools declare, forwarded as is.
pub fn browser_keys() -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for tool in browser_tools() {
        if let Some(properties) = tool["inputSchema"]["properties"].as_object() {
            for key in properties.keys() {
                if !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
        }
    }
    keys
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": properties, "required": required})
}

fn merged(mut base: Value, extra: &Value) -> Value {
    if let (Some(base), Some(extra)) = (base.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    base
}

fn pane_property() -> Value {
    json!({"type": "string", "description": "Pane id from get_layout"})
}

fn tab_property() -> Value {
    json!({
        "type": "string",
        "description": "An agent's handle (t3) or tab id, from list_agents or get_layout (scope app)"
    })
}

fn browser_tools() -> Vec<Value> {
    let tab = json!({
        "type": "string",
        "description": "Browser tab id or its first characters, from browser_list (default: the tab you used last)"
    });
    let viewport = json!({
        "viewport": {
            "type": "string",
            "description": format!(
                "A preset ({}), WIDTHxHEIGHT like 390x844, or fill for the pane's own size",
                VIEWPORT_PRESETS.join(", ")
            )
        },
        "width": {"type": "integer", "description": "Viewport width in CSS pixels, instead of viewport"},
        "height": {"type": "integer", "description": "Viewport height in CSS pixels (default: from width)"},
        "mobile": {
            "type": "boolean",
            "description": "Send a mobile Safari user agent (default: true for phone and tablet presets)"
        }
    });
    vec![
        json!({
            "name": "browser_open",
            "description": "Opens a page in a new Boo browser tab behind your terminal tab (show: true brings it to the front) and waits for it to load. The page renders at a simulated viewport (default desktop, 1280x800) however small the pane is. Returns tab_id, url, title and viewport. You control tabs you open without asking.",
            "inputSchema": object(merged(json!({
                "url": {"type": "string", "description": "http://localhost:3000, example.com, or a file path"},
                "show": {"type": "boolean", "description": "Show the tab to the user (default false)"}
            }), &viewport), &["url"])
        }),
        json!({
            "name": "browser_viewport",
            "description": "Sets the simulated viewport of a browser tab, like a browser's responsive design mode: the page lays out at that size (scaled down in a smaller pane) until you change it. Use it to test mobile and tablet layouts. Without arguments it returns the current viewport.",
            "inputSchema": object(merged(json!({"tab_id": tab}), &viewport), &[])
        }),
        json!({
            "name": "browser_navigate",
            "description": "Loads a URL in a browser tab, or goes back, forward or reloads, and waits for the page.",
            "inputSchema": object(json!({
                "tab_id": tab, "url": {"type": "string"},
                "action": {"type": "string", "enum": ["back", "forward", "reload"], "description": "Instead of url"}
            }), &[])
        }),
        json!({
            "name": "browser_read",
            "description": "The visible text of a browser tab's page (or of the element matching selector), or its HTML with format html.",
            "inputSchema": object(json!({
                "tab_id": tab, "selector": {"type": "string", "description": "CSS selector (default: the body)"},
                "format": {"type": "string", "enum": ["text", "html"]},
                "max_chars": {"type": "integer", "description": "Default 20000"}
            }), &[]),
            "annotations": {"readOnlyHint": true}
        }),
        json!({
            "name": "browser_screenshot",
            "description": "Saves a PNG of the browser tab's viewport (or the whole page with full_page) and returns its path; read the file to see it.",
            "inputSchema": object(json!({
                "tab_id": tab, "path": {"type": "string", "description": "Where to save (default: a temp file)"},
                "full_page": {
                    "type": "boolean",
                    "description": "Capture the whole scrollable page, not just the viewport (default false)"
                }
            }), &[]),
            "annotations": {"readOnlyHint": true}
        }),
        json!({
            "name": "browser_console",
            "description": "Console messages and uncaught errors the page logged since it loaded (last 500), oldest first.",
            "inputSchema": object(json!({
                "tab_id": tab, "clear": {"type": "boolean", "description": "Empty the log after reading"}
            }), &[]),
            "annotations": {"readOnlyHint": true}
        }),
        json!({
            "name": "browser_click",
            "description": "Clicks the element matching a CSS selector, or the link or button whose text is text, then waits for any navigation.",
            "inputSchema": object(json!({
                "tab_id": tab, "selector": {"type": "string"},
                "text": {"type": "string", "description": "Visible text of a link or button, instead of selector"}
            }), &[])
        }),
        json!({
            "name": "browser_type",
            "description": "Sets the value of the input matching selector (default: the focused one) the way typing does; submit presses Enter.",
            "inputSchema": object(json!({
                "tab_id": tab, "selector": {"type": "string"}, "text": {"type": "string"},
                "submit": {"type": "boolean", "description": "Press Enter after (default false)"}
            }), &["text"])
        }),
        json!({
            "name": "browser_eval",
            "description": "Evaluates JavaScript in the page like the console does and returns the value as text (JSON for objects; promises are awaited).",
            "inputSchema": object(json!({"tab_id": tab, "js": {"type": "string"}}), &["js"])
        }),
        json!({
            "name": "browser_list",
            "description": "Every Boo browser tab with tab_id, url, title and whether you opened it (owned).",
            "inputSchema": object(json!({}), &[]),
            "annotations": {"readOnlyHint": true}
        }),
        json!({
            "name": "browser_close",
            "description": "Closes a browser tab you opened.",
            "inputSchema": object(json!({"tab_id": tab}), &[])
        }),
    ]
}

fn core_tools() -> Vec<Value> {
    let pane = pane_property();
    let tab = tab_property();
    vec![
        json!({
            "name": "get_layout",
            "description": "Panes of the Boo workspace you run in: split tree, and each pane's tabs with title, cwd and running process. your_pane is the pane you are in. With scope app: every window, workspace, pane and tab, each agent's state and whether you started it (owned).",
            "inputSchema": object(json!({
                "pane_id": pane,
                "scope": {
                    "type": "string", "enum": ["workspace", "app"],
                    "description": "workspace (default) or the whole app"
                }
            }), &[]),
            "annotations": {"readOnlyHint": true}
        }),
        json!({
            "name": "split_pane",
            "description": "Opens a terminal pane beside yours (or beside pane_id) and optionally runs a command in it, e.g. a dev server, test watcher or `tail -f`. Focus stays where it is unless focus is true. Returns the new pane_id; read its output with read_pane.",
            "inputSchema": object(json!({
                "direction": {
                    "type": "string", "enum": ["right", "down", "left", "up", "auto"],
                    "description": "Side of the existing pane the new one opens on (default right); auto splits its longer edge"
                },
                "command": {"type": "string", "description": "Shell command to run in the new pane"},
                "cwd": {"type": "string", "description": "Working directory (default: yours)"},
                "pane_id": pane,
                "focus": {"type": "boolean", "description": "Move keyboard focus to the new pane (default false)"}
            }), &[])
        }),
        json!({
            "name": "open_panel",
            "description": "Shows one of Boo's sidebar panels (Git, Agents, Files, Docker, Notes, …) as an island: a tab of its own in a split beside your pane, so the user sees it next to your work. If a tab already shows that panel, it is focused instead. An unknown name fails with the list of panels.",
            "inputSchema": object(json!({
                "panel": {"type": "string", "description": "Panel name or id, e.g. Git"},
                "direction": {
                    "type": "string", "enum": ["right", "down", "left", "up", "auto"],
                    "description": "Side of the existing pane the island opens on (default right)"
                },
                "pane_id": pane,
                "focus": {"type": "boolean", "description": "Move keyboard focus to the island (default false)"}
            }), &["panel"])
        }),
        json!({
            "name": "read_pane",
            "description": "Reads the last lines of a terminal's output, scrollback included: a pane's active tab, or any tab by tab_id in any window.",
            "inputSchema": object(json!({
                "pane_id": pane,
                "tab_id": tab,
                "lines": {"type": "integer", "description": "How many lines (default 100, max 5000)"}
            }), &[]),
            "annotations": {"readOnlyHint": true}
        }),
        json!({
            "name": "send_text",
            "description": "Types text into another pane. With submit (default true) it is pasted as one input and Return is pressed: runs a shell command, or sends a prompt to an agent in that pane.",
            "inputSchema": object(json!({
                "pane_id": pane,
                "text": {"type": "string"},
                "submit": {"type": "boolean", "description": "Press Return after the text (default true)"}
            }), &["pane_id", "text"])
        }),
        json!({
            "name": "close_pane",
            "description": "Closes a pane and whatever runs in it. Not your own pane.",
            "inputSchema": object(json!({"pane_id": pane}), &["pane_id"]),
            "annotations": {"destructiveHint": true}
        }),
        json!({
            "name": "close_agent",
            "description": "Closes a helper agent you started with new_agent_task, once you are done with it. Only your own helpers.",
            "inputSchema": object(json!({"tab_id": tab}), &["tab_id"]),
            "annotations": {"destructiveHint": true}
        }),
        json!({
            "name": "list_agents",
            "description": "Coding agents running in any Boo window: handle (t3), name, state (working, needs input, done), the agent that started it (parent), the ones it started (children) and how many messages wait for it (queued), plus the start of its last reply (read_pane shows all of it).",
            "inputSchema": object(json!({}), &[]),
            "annotations": {"readOnlyHint": true}
        }),
        json!({
            "name": "new_agent_task",
            "description": "Starts another coding agent with prompt as its first message and returns its handle (t3). It opens in a tab beside yours, in your folder unless cwd names another, for parallel work, reviews, test runs or questions. Boo creates no worktree or branch; leave git to the user. It reports back to you when it finishes, needs input or exits.",
            "inputSchema": object(json!({
                "name": {"type": "string", "description": "Short name for its tab"},
                "prompt": {"type": "string", "description": "First message for the agent"},
                "agent": {"type": "string", "enum": AGENT_KINDS, "description": "Which agent (default claude)"},
                "model": {"type": "string", "description": "Model for the agent (default: its own)"},
                "profile": {"type": "string", "description": "Boo profile for the agent's terminal (default: the usual rules)"},
                "cwd": {"type": "string", "description": "Folder for the helper (default: yours)"},
                "crew": {"type": "string", "description": "A crew from .boo/crews or ~/.boo/crews: starts its lead in a new tab with prompt as the goal; the lead plans cards and Boo starts the members"}
            }), &["prompt"])
        }),
        json!({
            "name": "send_message",
            "description": "Sends a message to another agent: an answer to its question, a follow-up or a correction. It arrives in that agent's prompt as <boo from=\"your handle\">text</boo> once the agent finishes its current turn, so it never interrupts work. to parent reaches the agent that started you.",
            "inputSchema": object(json!({
                "to": {"type": "string", "description": "Handle (t3), parent, or tab id"},
                "text": {"type": "string"}
            }), &["to", "text"])
        }),
        json!({
            "name": "card",
            "description": "Your crew's board. Add cards (title, owner, after): Boo starts a member per owner once a card's after cards are done, and wakes you only when a card is blocked, asks, needs your review, or all are done.",
            "inputSchema": object(json!({
                "op": {
                    "type": "string",
                    "enum": ["list", "add", "show", "take", "done", "block", "reopen", "limit", "clear"],
                    "description": "What to do (default list)"
                },
                "id": {"type": "integer", "description": "Card number, for show, take, done, block and reopen"},
                "title": {"type": "string", "description": "add: what the card is"},
                "owner": {"type": "string", "description": "add: the member's name (one member per name), or a handle like t4"},
                "after": {"type": "array", "items": {"type": "integer"}, "description": "add: cards that must be done first"},
                "criteria": {"type": "string", "description": "add: when the card is done"},
                "accept": {"type": "boolean", "description": "add: a done card waits for your review"},
                "agent": {"type": "string", "enum": AGENT_KINDS, "description": "add: the member's agent (default: yours)"},
                "model": {"type": "string", "description": "add: the member's model"},
                "note": {"type": "string", "description": "done, block and reopen: the note; block needs a reason"},
                "max_members": {"type": "integer", "description": "limit: members running at once"}
            }), &[])
        }),
        json!({
            "name": "read_messages",
            "description": "Reads and clears messages waiting for you. Only needed when you are not a coding agent Boo knows (agents get theirs typed into the prompt).",
            "inputSchema": object(json!({}), &[])
        }),
        json!({
            "name": "run_recipe",
            "description": "Opens a saved workspace recipe from ~/.boo/recipes (a folder plus a layout of panes and the commands they start) as a new Boo workspace. An unknown name fails with the list of recipes.",
            "inputSchema": object(json!({
                "name": {"type": "string", "description": "Recipe name: its file name without .json"},
                "path": {"type": "string", "description": "Path to a recipe file, instead of name"}
            }), &[])
        }),
        json!({
            "name": "open_review",
            "description": "Opens Boo's review of a workspace's changes for the user (yours, or pane_id's), who can comment on lines and send the comments back to the agent as one message.",
            "inputSchema": object(json!({"pane_id": pane}), &[])
        }),
        json!({
            "name": "wait_for_events",
            "description": "Blocks until something happens (an agent changes state, a task is spawned or finishes, a pane closes, an approval resolves) or timeout passes, then returns the events and seq. Pass the last seq as since so nothing is lost between calls; missed true means older events were dropped, so re-read get_layout.",
            "inputSchema": object(json!({
                "since": {"type": "integer", "description": "Return events after this seq (default: now)"},
                "timeout": {"type": "number", "description": "Seconds to wait (default 300, max 540)"}
            }), &[]),
            "annotations": {"readOnlyHint": true}
        }),
        json!({
            "name": "agent_respond",
            "description": "Approves or denies the permission prompt an agent waits on. Needs the user's approval unless you started the agent. To message an agent, use send_message.",
            "inputSchema": object(json!({
                "tab_id": tab,
                "response": {"type": "string", "enum": ["approve", "deny"]},
                "updated_at": {
                    "type": "number",
                    "description": "The agent's updated_at you looked at, so the answer never lands on a newer prompt"
                }
            }), &["tab_id", "response"])
        }),
        json!({
            "name": "focus_pane",
            "description": "Brings an agent's tab to the front for the user, in whatever window it is.",
            "inputSchema": object(json!({"tab_id": tab}), &["tab_id"])
        }),
    ]
}

/// `value` as Boo's agents read it: pretty-printed with sorted keys and
/// `" : "` between key and value, like Foundation's JSONSerialization.
pub fn pretty(value: &Value) -> String {
    let mut out = String::new();
    write_pretty(value, 0, &mut out);
    out
}

fn write_pretty(value: &Value, indent: usize, out: &mut String) {
    let pad = |out: &mut String, depth: usize| out.extend(std::iter::repeat_n("  ", depth));
    match value {
        Value::Object(map) if !map.is_empty() => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push_str("{\n");
            for (index, key) in keys.iter().enumerate() {
                pad(out, indent + 1);
                out.push_str(&Value::String((*key).clone()).to_string());
                out.push_str(" : ");
                write_pretty(&map[key.as_str()], indent + 1, out);
                out.push_str(if index + 1 < keys.len() { ",\n" } else { "\n" });
            }
            pad(out, indent);
            out.push('}');
        }
        Value::Array(items) if !items.is_empty() => {
            out.push_str("[\n");
            for (index, item) in items.iter().enumerate() {
                pad(out, indent + 1);
                write_pretty(item, indent + 1, out);
                out.push_str(if index + 1 < items.len() { ",\n" } else { "\n" });
            }
            pad(out, indent);
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// An empty JSON object, for `{}` results.
pub fn empty() -> Value {
    Value::Object(Map::new())
}
