//! What plugins may ask of the app. The terminal actions default to the Boo
//! control protocol, so a host only implements `control`, the clipboard, files and settings.

use std::collections::HashMap;

use boo_ipc::Message;
use serde_json::{json, Value};

use boo_core::content::{ContentState, ContentType};
use boo_core::id::Id;

use crate::files;
use crate::plugin::{Command, Manifest, StatusEntry};

/// What a toast reports, which sets its icon and color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToastKind {
    /// Neutral news: "Opened in a new tab".
    #[default]
    Info,
    /// Something finished: "Copied", "Saved".
    Success,
    /// Nothing went wrong, but nothing happened either: "Nothing to send".
    Warning,
    /// Something failed: "Push failed: ...".
    Error,
}

pub trait Host {
    /// One Boo control command, as the `boo` socket serves it (`send_text`,
    /// `new_tab`, `split_pane`, `get_layout`, ...). The reply carries `ok`.
    fn control(&mut self, cmd: &str, args: Value) -> Message;

    /// Puts `text` on the clipboard.
    fn copy(&mut self, text: &str);

    /// Opens a `kind` tab in the focused pane showing `target` (a file path,
    /// or a URL for a browser tab), or focuses the tab already showing it.
    fn open_tab(&mut self, kind: ContentType, target: &str);

    /// Opens `target` (a path or URL) with the system's default app.
    fn open_external(&mut self, target: &str);

    /// Shows `path` in the system file manager.
    fn reveal(&mut self, path: &str);

    /// Opens `path` in the external editor setting's editor.
    fn open_in_editor(&mut self, path: &str);

    /// A desktop notification.
    fn notify(&mut self, title: &str, body: &str);

    /// A setting of plugin `plugin` (`pluginSettings.<plugin>.<key>`).
    fn plugin_setting(&self, plugin: &str, key: &str) -> Option<Value>;
    fn set_plugin_setting(&mut self, plugin: &str, key: &str, value: Value);

    /// An app setting by its `settings.json` key.
    fn app_setting(&self, key: &str) -> Option<Value>;
    fn set_app_setting(&mut self, key: &str, value: Value);

    /// Every item the status bar can show, built-ins included, in default
    /// visual order: each one the bar showed this session stays listed when
    /// it shows nothing now. Keys are the ones the saved layout uses.
    fn status_items(&self) -> Vec<StatusEntry> {
        Vec::new()
    }

    /// Every registered plugin, enabled or not.
    fn plugins(&self) -> Vec<Manifest>;
    fn is_plugin_enabled(&self, id: &str) -> bool;
    fn set_plugin_enabled(&mut self, id: &str, enabled: bool);

    /// Shows the registered window `id` (`settings`, `palette`, ...).
    fn open_window(&mut self, id: &str);
    /// Shows `panel` (a plugin's sidebar panel or an island window, by id)
    /// as a tab of its own in a new split beside the focused pane, or focuses
    /// the tab already showing it. `direction`: `left`, `right`, `up` or
    /// `down`; `None` picks the roomier side.
    fn open_island(&mut self, panel: &str, direction: Option<&str>) -> Message {
        self.control("open_panel", json!({ "panel": panel, "direction": direction.unwrap_or("auto") }))
    }
    /// Shows the sidebar with plugin `id`'s panel selected.
    fn show_sidebar_panel(&mut self, id: &str);
    /// Runs the command `id` of any plugin, as the palette does.
    fn run_command(&mut self, id: &str);
    /// Every command of the enabled plugins and the windows, for the palette.
    fn commands(&self) -> Vec<Command>;

    /// Asks for another frame soon, from a plugin whose state changed off
    /// the UI thread. [`crate::poll`] does this on its own.
    fn request_repaint(&self) {}

    /// A waker for [`crate::Task`] and [`crate::Poller`] jobs started outside
    /// `sidebar()` (in `update()` or `on_event()`), so their results show at
    /// once even while the panel is hidden. `None` in tests.
    fn waker(&self) -> Option<crate::poll::Waker> {
        None
    }

    /// The terminal colors of theme `name` (built-in, custom or catalog),
    /// for a preview. `None` when the host has no themes (tests).
    fn theme_preview(&self, _name: &str) -> Option<crate::ThemePreview> {
        None
    }

    /// A short message shown over the window for a few seconds:
    /// "Copied path", "Push failed: ...". Hosts without one ignore it.
    fn toast(&mut self, _text: &str) {}

    /// [`Host::toast`] of a [`ToastKind`]: an error stays up longer and
    /// shows red. Hosts without kinds show a plain toast.
    fn toast_kind(&mut self, text: &str, _kind: ToastKind) {
        self.toast(text);
    }

    /// Stores `state` as tab `tab`'s content (a viewer's zoom, page, cursor,
    /// title, url, ...), so it is saved with the session and the tab title
    /// follows. Applied after the frame; a state of another type is ignored.
    fn set_content(&mut self, _tab: Id, _state: ContentState) {}

    /// Opens `path` in an editor tab with the cursor on `line` (1-based).
    fn open_file_at(&mut self, path: &str, _line: usize) {
        self.open_tab(ContentType::Editor, path);
    }

    /// Shows tab `tab` wherever it is: its window, workspace and pane.
    /// Returns false when no tab has that id.
    fn focus_tab(&mut self, _tab: Id) -> bool {
        false
    }

    /// Asks the user, in a dialog, before a destructive action; runs
    /// `confirm.command` only on yes. Hosts without dialogs never run it.
    fn confirm(&mut self, _confirm: Confirm) {}

    /// Shows the system's open panel for `pick` and waits for it: the
    /// chosen path, or `None` when cancelled. Hosts without one return `None`.
    fn pick_path(&mut self, _pick: crate::FilePick) -> Option<std::path::PathBuf> {
        None
    }

    /// The files copied in the system's file manager, as paths; empty when
    /// the clipboard holds none, or the host cannot read it.
    fn clipboard_files(&self) -> Vec<String> {
        Vec::new()
    }

    /// What "Send to Agent" and "Append Selection to Note" take from
    /// terminal `tab`: its selection, else the last command's output.
    /// `None` when there is neither, or the host has no terminals.
    fn capture(&self, _tab: Id) -> Option<Capture> {
        None
    }

    /// Quits the app the way its Quit command does (it may still ask about
    /// running processes). Hosts that cannot quit ignore it.
    fn quit(&mut self) {}

    /// Opens `path` the default way: its viewer tab by extension, the editor
    /// for text, the system's app for everything else.
    fn open_file(&mut self, path: &str) {
        match files::content_type_for(path) {
            Some(kind) => self.open_tab(kind, path),
            None if files::looks_like_text(path) => self.open_tab(ContentType::Editor, path),
            None => self.open_external(path),
        }
    }

    /// Types `text` into the focused terminal.
    fn send_text(&mut self, text: &str) {
        self.control("send_text", json!({ "text": text }));
    }

    /// Types `command` into the focused terminal and presses return.
    fn exec(&mut self, command: &str) {
        self.send_text(&format!("{command}\r"));
    }

    /// `cd`s the focused terminal to `path`.
    fn cd(&mut self, path: &str) {
        self.exec(&format!("cd {}", shell_quote(path)));
    }

    /// Types `path`, quoted for the shell, at the prompt.
    fn paste_path(&mut self, path: &str) {
        self.send_text(&format!("{} ", shell_quote(path)));
    }

    /// Opens a terminal tab in `cwd`, running `command` once the shell is up.
    fn new_tab(&mut self, cwd: Option<&str>, command: Option<&str>) {
        let mut args = serde_json::Map::new();
        if let Some(cwd) = cwd {
            args.insert("cwd".into(), Value::from(cwd));
        }
        if let Some(command) = command {
            args.insert("command".into(), Value::from(command));
        }
        self.control("new_tab", Value::Object(args));
    }
}

/// `value` in single quotes for a POSIX shell.
pub fn shell_quote(value: &str) -> String {
    if !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+:@%~=,".contains(c)) {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Text taken from a terminal for a handoff (see [`Host::capture`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    pub text: String,
    /// The command whose output `text` is; `None` for a selection.
    pub command: Option<String>,
    /// The command's exit code, once it ended with one.
    pub exit_code: Option<i32>,
    /// Whether the command ended; true for a selection.
    pub finished: bool,
}

impl Capture {
    pub fn selection(text: impl Into<String>) -> Self {
        Self { text: text.into(), command: None, exit_code: None, finished: true }
    }

    /// The arguments of the `agent_handoff` control command for this
    /// capture, taken in `cwd` of tab `tab`.
    pub fn handoff_args(&self, tab: Option<Id>, cwd: &str) -> Value {
        let mut args = serde_json::Map::new();
        args.insert("text".into(), Value::from(self.text.as_str()));
        if let Some(command) = &self.command {
            args.insert("command".into(), Value::from(command.as_str()));
            if let Some(code) = self.exit_code.filter(|_| self.finished) {
                args.insert("exit_code".into(), Value::from(code));
            }
        }
        if let Some(tab) = tab {
            args.insert("tab_id".into(), Value::from(tab.to_string()));
        }
        if !cwd.is_empty() {
            args.insert("cwd".into(), Value::from(cwd));
        }
        Value::Object(args)
    }
}

/// A host that records every call and keeps settings in memory, for plugin
/// tests.
#[derive(Debug, Default)]
pub struct RecordingHost {
    /// Every call as `name arg...`, in order.
    pub calls: Vec<String>,
    /// Replies `control` returns per command; others reply `{"ok": true}`.
    pub replies: HashMap<String, Message>,
    pub plugin_settings: HashMap<(String, String), Value>,
    pub app_settings: HashMap<String, Value>,
    pub manifests: Vec<Manifest>,
    pub commands: Vec<Command>,
    pub disabled: Vec<String>,
    /// What `theme_preview` returns, by theme name.
    pub theme_previews: HashMap<String, crate::ThemePreview>,
    /// What `pick_path` returns.
    pub picked: Option<std::path::PathBuf>,
    /// What `capture` returns, for any tab.
    pub captured: Option<Capture>,
    /// What `clipboard_files` returns.
    pub clipboard_files: Vec<String>,
}

impl RecordingHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// The calls that start with `prefix`.
    pub fn calls_to(&self, prefix: &str) -> Vec<&str> {
        self.calls.iter().filter(|c| c.starts_with(prefix)).map(String::as_str).collect()
    }
}

impl Host for RecordingHost {
    fn theme_preview(&self, name: &str) -> Option<crate::ThemePreview> {
        self.theme_previews.get(name).cloned()
    }

    fn control(&mut self, cmd: &str, args: Value) -> Message {
        self.calls.push(format!("control {cmd} {args}"));
        self.replies.get(cmd).cloned().unwrap_or_else(|| {
            let mut ok = Message::new();
            ok.insert("ok".into(), Value::Bool(true));
            ok
        })
    }
    fn copy(&mut self, text: &str) {
        self.calls.push(format!("copy {text}"));
    }
    fn open_tab(&mut self, kind: ContentType, target: &str) {
        self.calls.push(format!("open_tab {} {target}", kind.raw()));
    }
    fn open_external(&mut self, target: &str) {
        self.calls.push(format!("open_external {target}"));
    }
    fn reveal(&mut self, path: &str) {
        self.calls.push(format!("reveal {path}"));
    }
    fn open_in_editor(&mut self, path: &str) {
        self.calls.push(format!("open_in_editor {path}"));
    }
    fn notify(&mut self, title: &str, body: &str) {
        self.calls.push(format!("notify {title} {body}"));
    }
    fn plugin_setting(&self, plugin: &str, key: &str) -> Option<Value> {
        self.plugin_settings.get(&(plugin.to_string(), key.to_string())).cloned()
    }
    fn set_plugin_setting(&mut self, plugin: &str, key: &str, value: Value) {
        self.plugin_settings.insert((plugin.to_string(), key.to_string()), value);
    }
    fn app_setting(&self, key: &str) -> Option<Value> {
        self.app_settings.get(key).cloned()
    }
    fn set_app_setting(&mut self, key: &str, value: Value) {
        self.app_settings.insert(key.to_string(), value);
    }
    fn plugins(&self) -> Vec<Manifest> {
        self.manifests.clone()
    }
    fn is_plugin_enabled(&self, id: &str) -> bool {
        !self.disabled.iter().any(|d| d == id)
    }
    fn set_plugin_enabled(&mut self, id: &str, enabled: bool) {
        self.disabled.retain(|d| d != id);
        if !enabled {
            self.disabled.push(id.to_string());
        }
    }
    fn open_window(&mut self, id: &str) {
        self.calls.push(format!("open_window {id}"));
    }
    fn show_sidebar_panel(&mut self, id: &str) {
        self.calls.push(format!("show_sidebar_panel {id}"));
    }
    fn run_command(&mut self, id: &str) {
        self.calls.push(format!("run_command {id}"));
    }
    fn commands(&self) -> Vec<Command> {
        self.commands.clone()
    }
    fn confirm(&mut self, confirm: Confirm) {
        self.calls.push(format!("confirm {}", confirm.command));
    }
    fn pick_path(&mut self, pick: crate::FilePick) -> Option<std::path::PathBuf> {
        self.calls.push(format!("pick_path {}", pick.title));
        self.picked.clone()
    }

    fn capture(&self, _tab: Id) -> Option<Capture> {
        self.captured.clone()
    }

    fn clipboard_files(&self) -> Vec<String> {
        self.clipboard_files.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(shell_quote("/tmp/a-b_c.txt"), "/tmp/a-b_c.txt");
        assert_eq!(shell_quote("/tmp/a b"), "'/tmp/a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn open_island_asks_for_a_panel_tab() {
        let mut host = RecordingHost::new();
        host.open_island("git", None);
        host.open_island("agents.review", Some("down"));
        assert_eq!(
            host.calls_to("control open_panel"),
            [
                "control open_panel {\"panel\":\"git\",\"direction\":\"auto\"}",
                "control open_panel {\"panel\":\"agents.review\",\"direction\":\"down\"}",
            ]
        );
    }

    #[test]
    fn terminal_actions_go_through_control() {
        let mut host = RecordingHost::new();
        host.cd("/tmp/x y");
        assert_eq!(host.calls, vec![r#"control send_text {"text":"cd '/tmp/x y'\r"}"#]);
    }
}

/// A yes/no question for [`Host::confirm`].
#[derive(Clone, Debug, PartialEq)]
pub struct Confirm {
    pub title: String,
    pub message: String,
    /// The yes button's label ("Delete", "Restart").
    pub action: String,
    /// The [`crate::Command::id`] run on yes.
    pub command: String,
    /// Draws the yes button as dangerous.
    pub destructive: bool,
    /// A text field in the dialog. On yes the host runs `command` with the
    /// typed text appended (`kube.scale:deploy/web:` then `3`), so the plugin
    /// reads the answer from the id like any parameterized command.
    pub input: Option<ConfirmInput>,
    /// Markdown under the message, in a scrolling box (release notes).
    pub notes: String,
    /// The symbol beside the title; `None` for the host's default.
    pub icon: Option<crate::style::Icon>,
    /// A third button on the footer's left: its label and the command it runs.
    pub alternate: Option<(String, String)>,
    /// The cancel button's label; empty for "Cancel".
    pub cancel: String,
}

/// The text field of a [`Confirm`].
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ConfirmInput {
    /// The text the field starts with.
    pub value: String,
    /// Shown while the field is empty.
    pub hint: String,
    /// Enables yes only for a whole number >= 0 (replica counts, ports).
    pub number: bool,
}

impl ConfirmInput {
    /// Whether yes may run with the current text.
    pub fn is_valid(&self) -> bool {
        let value = self.value.trim();
        if self.number {
            value.parse::<u32>().is_ok()
        } else {
            !value.is_empty()
        }
    }
}

impl Confirm {
    pub fn new(title: impl Into<String>, action: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            message: String::new(),
            action: action.into(),
            command: command.into(),
            destructive: false,
            input: None,
            notes: String::new(),
            icon: None,
            alternate: None,
            cancel: String::new(),
        }
    }

    /// Asks before `name` is deleted for good; `host` is where it is, when
    /// not on this computer.
    pub fn delete(name: &str, folder: bool, host: Option<&str>, command: impl Into<String>) -> Self {
        let what = if folder { "The folder and everything in it are" } else { "The file is" };
        let from = host.map(|host| format!(" from {host}")).unwrap_or_default();
        Self::new(format!("Delete \u{201C}{name}\u{201D}?"), "Delete", command)
            .message(format!("{what} deleted{from} for good. This can't be undone."))
            .icon(crate::style::Icon::Trash)
            .destructive()
    }

    /// Asks before `names` in the folder named `folder` are replaced.
    pub fn replace(names: &[String], folder: &str, command: impl Into<String>) -> Self {
        const SHOWN: usize = 5;
        let (title, message) = match names {
            [name] => (
                format!("Replace \u{201C}{name}\u{201D}?"),
                format!("\u{201C}{folder}\u{201D} already has an item with this name. Replacing it can't be undone."),
            ),
            many => {
                let mut list = many.iter().take(SHOWN).cloned().collect::<Vec<_>>().join(", ");
                if many.len() > SHOWN {
                    list.push_str(&format!(" and {} more", many.len() - SHOWN));
                }
                (
                    format!("Replace {} items?", many.len()),
                    format!("\u{201C}{folder}\u{201D} already has {list}. Replacing them can't be undone."),
                )
            }
        };
        Self::new(title, "Replace", command).message(message).destructive()
    }

    /// Markdown shown under the message, in a box that scrolls.
    pub fn notes(mut self, markdown: impl Into<String>) -> Self {
        self.notes = markdown.into();
        self
    }

    /// The symbol beside the title.
    pub fn icon(mut self, icon: crate::style::Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A third button, on the footer's left, that runs `command`.
    pub fn alternate(mut self, label: impl Into<String>, command: impl Into<String>) -> Self {
        self.alternate = Some((label.into(), command.into()));
        self
    }

    /// The cancel button's label ("Later").
    pub fn cancel(mut self, label: impl Into<String>) -> Self {
        self.cancel = label.into();
        self
    }

    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }

    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }

    /// Adds a text field starting at `value`; see [`Confirm::input`].
    pub fn input(mut self, value: impl Into<String>, hint: impl Into<String>) -> Self {
        self.input = Some(ConfirmInput { value: value.into(), hint: hint.into(), number: false });
        self
    }

    /// Adds a field that takes only a whole number, starting at `value`.
    pub fn number(mut self, value: u32, hint: impl Into<String>) -> Self {
        self.input = Some(ConfirmInput { value: value.to_string(), hint: hint.into(), number: true });
        self
    }

    /// Whether yes may run: always, or when the field holds a valid answer.
    pub fn can_confirm(&self) -> bool {
        self.input.as_ref().is_none_or(ConfirmInput::is_valid)
    }

    /// The command id to run on yes: `command`, plus the typed text when the
    /// dialog has a field.
    pub fn answer(&self) -> String {
        match &self.input {
            Some(input) => format!("{}{}", self.command, input.value.trim()),
            None => self.command.clone(),
        }
    }
}

#[cfg(test)]
mod confirm_tests {
    use super::*;

    #[test]
    fn answers_carry_the_typed_text() {
        let plain = Confirm::new("Delete?", "Delete", "x.delete");
        assert!(plain.can_confirm());
        assert_eq!(plain.answer(), "x.delete");
        let mut scale = Confirm::new("Scale", "Scale", "kube.scale:deploy/web:").number(2, "Replicas");
        assert_eq!(scale.answer(), "kube.scale:deploy/web:2");
        scale.input.as_mut().unwrap().value = "two".into();
        assert!(!scale.can_confirm());
        let named = Confirm::new("Rename", "Rename", "x.rename:").input("", "Name");
        assert!(!named.can_confirm());
    }
}
