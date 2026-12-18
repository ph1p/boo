//! Typed view of the requests Boo's socket server answers
//! (`BooSocketServer.processCommand` and `BooSocketServer+Commands.swift`).
//!
//! [`Command::decode`] reads a request line's JSON object the way the Swift
//! server does, including its `as? T` leniency and its error strings, so a
//! Rust server answers malformed requests word for word like the app.
//! [`Command::to_message`] writes the same keys back for clients.

use crate::{Message, MessageExt};
use serde_json::Value;
use std::collections::BTreeMap;

/// Events a client may subscribe to (`BooSocketServer.availableEvents`).
pub const AVAILABLE_EVENTS: &[&str] = &[
    "cwd_changed",
    "title_changed",
    "process_changed",
    "remote_session_changed",
    "focus_changed",
    "workspace_switched",
    "theme_changed",
    "settings_changed",
    "cmd_started",
    "cmd_ended",
    "agent_state_changed",
];

/// Commands the Swift server forwards to the main actor (`onControlCommand`)
/// and answers whenever the app replies, possibly much later.
pub const CONTROL_COMMANDS: &[&str] = &[
    "get_workspaces",
    "set_theme",
    "toggle_sidebar",
    "switch_workspace",
    "new_tab",
    "new_workspace",
    "new_window",
    "send_text",
    "agent_idle",
    "get_state",
    "get_screen",
    "send_key",
    "select_pane",
    "select_tab",
    "split_pane",
    "open_panel",
    "save_layout",
    "forget_layout",
    "revert_layout",
    "close_pane",
    "focus_pane",
    "resize_pane",
    "swap_pane",
    "zoom_pane",
    "equalize_splits",
    "get_layout",
    "move_workspace_to_new_window",
    "move_tab_to_new_window",
    "move_workspace_to_window",
    "merge_all_windows",
    "agent_event",
    "agent_inbox",
    "agent_jump",
    "agent_respond",
    "agent_timeline",
    "wait_for_events",
    "new_agent_task",
    "agent_send",
    "agent_messages",
    "agent_collected",
    "agent_close",
    "card",
    "review_changes",
    "run_recipe",
    "list_recipes",
    "crews",
    "list_shortcuts",
];

/// Browser commands (`OrchestratorGate.browserCommands`), also forwarded.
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

/// The user's answer to the shell's `tmux` wrapper prompt (`TmuxMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TmuxMode {
    Always,
    Ask,
    Never,
}

impl TmuxMode {
    pub fn as_str(self) -> &'static str {
        match self {
            TmuxMode::Always => "always",
            TmuxMode::Ask => "ask",
            TmuxMode::Never => "never",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "always" => Some(TmuxMode::Always),
            "ask" => Some(TmuxMode::Ask),
            "never" => Some(TmuxMode::Never),
            _ => None,
        }
    }
}

/// Side of the status bar an external segment sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusBarPosition {
    Left,
    Right,
}

impl StatusBarPosition {
    pub fn as_str(self) -> &'static str {
        match self {
            StatusBarPosition::Left => "left",
            StatusBarPosition::Right => "right",
        }
    }
}

/// One decoded request.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// `set_status`: register `pid` with a name and category. Liveness of the
    /// pid (`process N not found`) is the handler's check.
    SetStatus { pid: i32, name: String, category: String, metadata: BTreeMap<String, String> },
    /// `clear_status`: unregister `pid`.
    ClearStatus { pid: i32 },
    /// `list_status`.
    ListStatus,
    /// `get_context`: the focused terminal's context snapshot.
    GetContext,
    /// `get_theme`.
    GetTheme,
    /// `get_settings`.
    GetSettings,
    /// `list_themes`.
    ListThemes,
    /// `tmux_mode`: store `mode` when given, else report the current one.
    TmuxMode { mode: Option<TmuxMode> },
    /// `subscribe`: `events` is non-empty; may hold `*` and unknown names,
    /// which the server resolves against [`AVAILABLE_EVENTS`].
    Subscribe { events: Vec<String> },
    /// `unsubscribe`: `*` drops every subscription.
    Unsubscribe { events: Vec<String> },
    /// `statusbar.set`: push an external status bar segment.
    StatusBarSet {
        id: String,
        text: String,
        icon: Option<String>,
        tint: Option<String>,
        position: StatusBarPosition,
        priority: i64,
    },
    /// `statusbar.clear`.
    StatusBarClear { id: String },
    /// `statusbar.list`.
    StatusBarList,
    /// A [`CONTROL_COMMANDS`] or [`BROWSER_COMMANDS`] entry, passed through
    /// whole: its arguments are the app's business.
    Control { cmd: String, message: Message },
    /// A `debug_*` command; Swift answers these only in DEBUG builds.
    Debug { cmd: String, message: Message },
}

/// A request that decoded to no [`Command`]; the server replies
/// `{"ok":false,"error":<message>}` and keeps the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError(pub String);

impl DecodeError {
    fn new(message: impl Into<String>) -> Self {
        DecodeError(message.into())
    }
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DecodeError {}

/// `json[key] as? [String]`: all-or-nothing.
fn strings(message: &Message, key: &str) -> Option<Vec<String>> {
    message.get(key)?.as_array()?.iter().map(|v| v.as_str().map(str::to_string)).collect()
}

/// `json[key] as? [String: String]`: all-or-nothing.
fn string_map(message: &Message, key: &str) -> Option<BTreeMap<String, String>> {
    message.get(key)?.as_object()?.iter().map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()
}

impl Command {
    /// The request's `cmd` name.
    pub fn name(&self) -> &str {
        match self {
            Command::SetStatus { .. } => "set_status",
            Command::ClearStatus { .. } => "clear_status",
            Command::ListStatus => "list_status",
            Command::GetContext => "get_context",
            Command::GetTheme => "get_theme",
            Command::GetSettings => "get_settings",
            Command::ListThemes => "list_themes",
            Command::TmuxMode { .. } => "tmux_mode",
            Command::Subscribe { .. } => "subscribe",
            Command::Unsubscribe { .. } => "unsubscribe",
            Command::StatusBarSet { .. } => "statusbar.set",
            Command::StatusBarClear { .. } => "statusbar.clear",
            Command::StatusBarList => "statusbar.list",
            Command::Control { cmd, .. } | Command::Debug { cmd, .. } => cmd,
        }
    }

    /// Parses one request line (without its `\n`), as `processCommand` does.
    pub fn decode_line(line: &[u8]) -> Result<Command, DecodeError> {
        match serde_json::from_slice::<Value>(line) {
            Ok(Value::Object(message)) => Command::decode(&message),
            _ => Err(DecodeError::new("invalid json")),
        }
    }

    /// Decodes a request object, mirroring Swift's dispatch order and errors.
    pub fn decode(message: &Message) -> Result<Command, DecodeError> {
        let Some(cmd) = message.str("cmd") else {
            return Err(DecodeError::new("invalid json"));
        };
        let command = match cmd {
            "set_status" => {
                let (Some(pid), Some(name)) = (message.int("pid"), message.str("name").filter(|n| !n.is_empty()))
                else {
                    return Err(DecodeError::new("missing pid or name"));
                };
                let pid = i32::try_from(pid).ok().filter(|p| *p > 0).ok_or_else(|| DecodeError::new("invalid pid"))?;
                Command::SetStatus {
                    pid,
                    name: name.to_string(),
                    category: message.str("category").unwrap_or("unknown").to_string(),
                    metadata: string_map(message, "metadata").unwrap_or_default(),
                }
            }
            "clear_status" => {
                let pid = message.int("pid").ok_or_else(|| DecodeError::new("missing pid"))?;
                let pid = i32::try_from(pid).map_err(|_| DecodeError::new("invalid pid"))?;
                Command::ClearStatus { pid }
            }
            "list_status" => Command::ListStatus,
            "get_context" => Command::GetContext,
            "get_theme" => Command::GetTheme,
            "get_settings" => Command::GetSettings,
            "list_themes" => Command::ListThemes,
            "tmux_mode" => match message.str("mode") {
                Some(raw) => Command::TmuxMode {
                    mode: Some(TmuxMode::parse(raw).ok_or_else(|| DecodeError::new("mode is always, ask or never"))?),
                },
                None => Command::TmuxMode { mode: None },
            },
            "subscribe" => match strings(message, "events") {
                Some(events) if !events.is_empty() => Command::Subscribe { events },
                _ => return Err(DecodeError::new("missing events array")),
            },
            "unsubscribe" => match strings(message, "events") {
                Some(events) => Command::Unsubscribe { events },
                None => return Err(DecodeError::new("missing events array")),
            },
            _ if CONTROL_COMMANDS.contains(&cmd) || BROWSER_COMMANDS.contains(&cmd) => {
                Command::Control { cmd: cmd.to_string(), message: message.clone() }
            }
            _ if cmd.starts_with("debug_") => Command::Debug { cmd: cmd.to_string(), message: message.clone() },
            "statusbar.set" => {
                let (Some(id), Some(text)) = (message.str("id").filter(|i| !i.is_empty()), message.str("text")) else {
                    return Err(DecodeError::new("missing id or text"));
                };
                Command::StatusBarSet {
                    id: id.to_string(),
                    text: text.to_string(),
                    icon: message.str("icon").map(str::to_string),
                    tint: message.str("tint").map(str::to_string),
                    position: if message.str("position") == Some("left") {
                        StatusBarPosition::Left
                    } else {
                        StatusBarPosition::Right
                    },
                    priority: message.int("priority").unwrap_or(50),
                }
            }
            "statusbar.clear" => {
                Command::StatusBarClear { id: message.str("id").ok_or_else(|| DecodeError::new("missing id"))?.into() }
            }
            "statusbar.list" => Command::StatusBarList,
            _ if cmd.starts_with("statusbar.") => {
                return Err(DecodeError(format!("unknown statusbar command: {cmd}")));
            }
            _ => return Err(DecodeError(format!("unknown command: {cmd}"))),
        };
        Ok(command)
    }

    /// The request object a client sends for this command.
    pub fn to_message(&self) -> Message {
        let mut message = match self {
            Command::Control { message, .. } | Command::Debug { message, .. } => message.clone(),
            _ => Message::new(),
        };
        message.insert("cmd".into(), Value::from(self.name()));
        match self {
            Command::SetStatus { pid, name, category, metadata } => {
                message.insert("pid".into(), Value::from(*pid));
                message.insert("name".into(), Value::from(name.as_str()));
                message.insert("category".into(), Value::from(category.as_str()));
                if !metadata.is_empty() {
                    let map = metadata.iter().map(|(k, v)| (k.clone(), Value::from(v.as_str()))).collect();
                    message.insert("metadata".into(), Value::Object(map));
                }
            }
            Command::ClearStatus { pid } => {
                message.insert("pid".into(), Value::from(*pid));
            }
            Command::TmuxMode { mode: Some(mode) } => {
                message.insert("mode".into(), Value::from(mode.as_str()));
            }
            Command::Subscribe { events } | Command::Unsubscribe { events } => {
                message.insert("events".into(), Value::from(events.clone()));
            }
            Command::StatusBarSet { id, text, icon, tint, position, priority } => {
                message.insert("id".into(), Value::from(id.as_str()));
                message.insert("text".into(), Value::from(text.as_str()));
                if let Some(icon) = icon {
                    message.insert("icon".into(), Value::from(icon.as_str()));
                }
                if let Some(tint) = tint {
                    message.insert("tint".into(), Value::from(tint.as_str()));
                }
                message.insert("position".into(), Value::from(position.as_str()));
                message.insert("priority".into(), Value::from(*priority));
            }
            Command::StatusBarClear { id } => {
                message.insert("id".into(), Value::from(id.as_str()));
            }
            _ => {}
        }
        message
    }
}
