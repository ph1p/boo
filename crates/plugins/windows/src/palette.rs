//! The command palette: fuzzy search over every command, Enter runs it.
//!
//! A [`Picker`]: commands grouped by menu, recently run ones first, their
//! shortcuts as keycaps. The query matches the title, the menu and the
//! shortcut label.

use boo_plugin::egui;
use boo_plugin::picker::{self, Event, Hint, Picker};
use boo_plugin::serde_json::Value;
use boo_plugin::style::Icon;
use boo_plugin::{Command, Host, PluginContext, Window};

use crate::fuzzy::Match;

pub const ID: &str = "palette";
/// The command the registry makes for this window; never listed.
const OWN_COMMAND: &str = "window.palette";
const RECENTS_KEY: &str = "paletteRecents";
const RECENTS_LIMIT: usize = 50;
/// The section of commands with no menu and no `Group:` prefix.
const OTHER: &str = "Commands";

/// A command as the palette lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    /// `Menu ▸ Title`, or the title for palette-only commands.
    pub title: String,
    /// The command's own title.
    pub name: String,
    /// The menu, or the `Git` of a `Git: Refresh` title: its section.
    pub group: String,
    /// The shortcut label for this platform.
    pub shortcut: String,
    /// It can run now; listed greyed out when not.
    pub enabled: bool,
}

impl Item {
    pub fn from_command(command: &Command, mac: bool) -> Self {
        let title = match command.menu.as_deref() {
            Some(menu) if !menu.is_empty() && !command.title.starts_with(menu) => {
                format!("{menu} \u{25B8} {}", command.title)
            }
            _ => command.title.clone(),
        };
        let (group, name) = match command.menu.as_deref().filter(|m| !m.is_empty()) {
            Some(menu) => (menu.to_string(), command.title.clone()),
            None => match command.title.split_once(": ") {
                Some((group, name)) if !group.is_empty() && !name.is_empty() => (group.to_string(), name.to_string()),
                _ => (OTHER.to_string(), command.title.clone()),
            },
        };
        let shortcut =
            command.shortcut.as_deref().and_then(boo_plugin::Shortcut::parse).map(|s| s.label(mac)).unwrap_or_default();
        Self { id: command.id.clone(), title, name, group, shortcut, enabled: command.enabled }
    }

    /// The row in the picker; `recent` is its place among recent commands.
    pub fn entry(&self, recent: Option<usize>) -> picker::Item {
        let mut entry = picker::Item::new(&self.id, &self.name)
            .subtitle(&self.group)
            .match_subtitle()
            .section(&self.group)
            .keywords(&self.shortcut)
            .shortcut(&self.shortcut)
            .icon(icon(&self.id))
            .disabled(!self.enabled);
        entry.recent = recent;
        entry
    }
}

/// An icon for a command, from its id.
fn icon(id: &str) -> Icon {
    let group = id.split('.').next().unwrap_or_default();
    match group {
        "window" | "settings" => Icon::LayoutGrid,
        "tab" | "pane" => Icon::Terminal,
        "git" => Icon::History,
        _ => Icon::Command,
    }
}

/// The palette's items for `commands`, without its own command.
pub fn items(commands: &[Command], mac: bool) -> Vec<Item> {
    commands.iter().filter(|c| c.id != OWN_COMMAND).map(|c| Item::from_command(c, mac)).collect()
}

/// The picker rows for `items`, recents marked.
fn entries(items: &[Item], recents: &[String]) -> Vec<picker::Item> {
    items.iter().map(|item| item.entry(recents.iter().position(|r| *r == item.id))).collect()
}

/// The indices of `items` to list for `query`, best first, with their
/// matches in the command's name. No query: recently run commands first,
/// then the rest by menu. With a query: by fuzzy score over the name, the
/// menu and the shortcut label; recents win ties.
pub fn filter(items: &[Item], query: &str, recents: &[String]) -> Vec<(usize, Match)> {
    picker::filter(&entries(items, recents), query, None)
        .into_iter()
        .map(|hit| (hit.item, Match { score: hit.score, indices: hit.title }))
        .collect()
}

/// `recents` with `id` moved to the front, capped.
pub fn remember(recents: &[String], id: &str) -> Vec<String> {
    let mut out = vec![id.to_string()];
    out.extend(recents.iter().filter(|r| *r != id).take(RECENTS_LIMIT - 1).cloned());
    out
}

fn load_recents(host: &dyn Host) -> Vec<String> {
    host.app_setting(RECENTS_KEY)
        .and_then(|v| v.as_array().cloned())
        .map(|a| a.into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

pub struct Palette {
    picker: Picker,
    recents: Vec<String>,
}

impl Default for Palette {
    fn default() -> Self {
        let mut picker = Picker::new(ID);
        picker.placeholder = "Run a command\u{2026}".into();
        picker.empty = "No matching commands".into();
        picker.hints = vec![Hint::new("\u{21B5}", "Run"), Hint::new("Esc", "Close")];
        Self { picker, recents: Vec::new() }
    }
}

impl Palette {
    /// Runs `id`: remembers it and asks the host to run it after the frame.
    fn run(&mut self, id: &str, cx: &mut PluginContext) {
        self.recents = remember(&self.recents, id);
        let recents = Value::from(self.recents.clone());
        cx.host.set_app_setting(RECENTS_KEY, recents);
        cx.host.run_command(id);
    }
}

impl Window for Palette {
    fn id(&self) -> &'static str {
        ID
    }

    fn title(&self) -> &'static str {
        "Command Palette"
    }

    fn shortcut(&self) -> Option<&'static str> {
        Some("Primary+Shift+P")
    }

    fn menu(&self) -> Option<&'static str> {
        Some("View")
    }

    fn opened(&mut self, cx: &mut PluginContext) {
        self.recents = load_recents(cx.host);
        let items = items(&cx.host.commands(), cfg!(target_os = "macos"));
        self.picker.status = format!("{} commands", items.len());
        self.picker.open();
        self.picker.set_items(entries(&items, &self.recents));
    }

    fn show(&mut self, ctx: &egui::Context, open: &mut bool, cx: &mut PluginContext) {
        match self.picker.show(ctx) {
            Some(Event::Pick { item, .. }) => {
                *open = false;
                if let Some(id) = self.picker.items().get(item).map(|entry| entry.key.clone()) {
                    self.run(&id, cx);
                }
            }
            Some(Event::Close) => *open = false,
            _ => {}
        }
        if !*open {
            self.picker.closed(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::egui::{Key, Modifiers};
    use boo_plugin::{RecordingHost, TerminalContext, Theme};

    fn commands() -> Vec<Command> {
        vec![
            Command::new("window.palette", "Command Palette").shortcut("Primary+Shift+P"),
            Command::new("window.settings", "Settings").menu("Boo").shortcut("Primary+Comma"),
            Command::new("pane.split_right", "Split Right").menu("Pane").shortcut("Primary+D"),
            Command::new("tab.close", "Close Tab").menu("Tab"),
            Command::new("git.refresh", "Git: Refresh"),
        ]
    }

    #[test]
    fn items_skip_the_palette_and_label_shortcuts() {
        let items = items(&commands(), true);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].title, "Boo \u{25B8} Settings");
        assert_eq!(items[0].shortcut, "\u{2318},");
        assert_eq!(items[2].shortcut, "");
        assert_eq!((items[0].group.as_str(), items[0].name.as_str()), ("Boo", "Settings"));
        assert_eq!((items[3].group.as_str(), items[3].name.as_str()), ("Git", "Refresh"));
        let linux = super::items(&commands(), false);
        assert_eq!(linux[1].shortcut, "Ctrl+Shift+D");
    }

    #[test]
    fn empty_query_lists_recents_first() {
        let items = items(&commands(), true);
        let recents = vec!["tab.close".to_string()];
        let order: Vec<_> = filter(&items, "", &recents).into_iter().map(|(i, _)| items[i].id.as_str()).collect();
        assert_eq!(order, vec!["tab.close", "window.settings", "pane.split_right", "git.refresh"]);
    }

    #[test]
    fn query_ranks_by_score() {
        let items = items(&commands(), true);
        let found = filter(&items, "split", &[]);
        assert_eq!(items[found[0].0].id, "pane.split_right");
        assert!(filter(&items, "zzz", &[]).is_empty());
    }

    #[test]
    fn query_matches_shortcut_labels() {
        let items = items(&commands(), false);
        let found = filter(&items, "ctrl+shift+d", &[]);
        assert_eq!(items[found[0].0].id, "pane.split_right");
    }

    #[test]
    fn remember_moves_to_front_and_caps() {
        let recents: Vec<String> = (0..60).map(|i| i.to_string()).collect();
        let out = remember(&recents, "5");
        assert_eq!(out[0], "5");
        assert_eq!(out.len(), RECENTS_LIMIT);
        assert_eq!(out.iter().filter(|r| *r == "5").count(), 1);
    }

    fn frame(palette: &mut Palette, host: &mut RecordingHost, events: Vec<egui::Event>) -> bool {
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let ctx = boo_plugin::style::context();
        let mut open = true;
        let mut cx = PluginContext::new("windows", &terminal, &theme, host);
        let input = egui::RawInput { events, ..Default::default() };
        crate::style::test_pass(&ctx, input, |ctx| palette.show(ctx, &mut open, &mut cx));
        open
    }

    fn key(key: Key) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
    }

    #[test]
    fn enter_runs_the_selected_command() {
        let mut host = RecordingHost::new();
        host.commands = commands();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut palette = Palette::default();
        palette.opened(&mut PluginContext::new("windows", &terminal, &theme, &mut host));
        palette.picker.set_query("close");
        let open = frame(&mut palette, &mut host, vec![key(Key::Enter)]);
        assert!(!open);
        assert_eq!(host.calls_to("run_command"), vec!["run_command tab.close"]);
        assert_eq!(host.app_settings.get(RECENTS_KEY), Some(&Value::from(vec!["tab.close"])));
    }

    #[test]
    fn arrows_move_the_selection() {
        let mut host = RecordingHost::new();
        host.commands = commands();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut palette = Palette::default();
        palette.opened(&mut PluginContext::new("windows", &terminal, &theme, &mut host));
        frame(&mut palette, &mut host, vec![key(Key::ArrowDown), key(Key::ArrowDown)]);
        assert_eq!(palette.picker.selection(), 2);
        frame(&mut palette, &mut host, vec![key(Key::ArrowUp), key(Key::ArrowUp), key(Key::ArrowUp)]);
        assert_eq!(palette.picker.selection(), 3, "wraps");
        assert!(host.calls_to("run_command").is_empty());
    }
}
