//! Bookmarks: saved folders per local or remote session (Swift's
//! `BookmarksPlugin`). A click cds the terminal there.
//!
//! The list lives in this plugin's settings under [`STORE_KEY`]. On first
//! use, when that is empty, the Swift app's `~/.boo/bookmarks.json` is read
//! once to carry the list over; that file is never written.

pub mod model;

use boo_core::remote::RemoteSessionType;
use boo_plugin::egui::{self, pos2, vec2, Align2, Key, Sense, Ui};
use boo_plugin::style::{paint_icon, Icon, IconSize, Radius, Space, Type};
use boo_plugin::{ui as widgets, Command, Id, Manifest, Plugin, PluginContext, PluginEvent, Registry, TerminalContext};

use crate::model::{Bookmark, Bookmarks, LOCAL};

pub const ID: &str = "bookmarks";
/// The plugin setting holding the JSON list.
pub const STORE_KEY: &str = "bookmarks";
const TOGGLE: &str = "bookmarks.toggle";
/// `bookmarks.jump.<n>`: cd to the session's `n`th bookmark (1-based). The
/// app lists these as its Jump to Bookmark commands.
const JUMP: &str = "bookmarks.jump.";

/// Adds the plugin to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_plugin(BookmarksPlugin::default());
}

/// The namespace of the terminal's session: `local`, or `<kind>:<host>`
/// (`ssh:box`, `docker:web`) as Swift names it.
pub fn namespace(terminal: &TerminalContext) -> String {
    match &terminal.remote {
        None => LOCAL.to_string(),
        Some(session) => {
            let kind = match session {
                RemoteSessionType::Ssh { .. } => "ssh",
                RemoteSessionType::Mosh { .. } => "mosh",
                RemoteSessionType::Container { tool, .. } => tool.label(),
            };
            format!("{kind}:{}", session.display_name())
        }
    }
}

fn home_dir() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// The Swift app's bookmark list, if it has one.
fn read_swift_file() -> Option<Bookmarks> {
    let home = home_dir();
    if home.is_empty() {
        return None;
    }
    let text = std::fs::read_to_string(format!("{home}/.boo/bookmarks.json")).ok()?;
    let value = boo_plugin::serde_json::from_str(&text).ok()?;
    Bookmarks::from_value(&value)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// cd to a bookmarked folder.
    Go(String),
    /// Bookmarks the current folder, or removes its bookmark.
    ToggleCurrent,
    Remove(String),
    StartRename(String),
    CommitRename,
    CancelRename,
    Shift {
        id: String,
        up: bool,
    },
}

struct Rename {
    id: String,
    text: String,
    focused: bool,
}

#[derive(Default)]
pub struct BookmarksPlugin {
    /// Loaded on first use.
    store: Option<Bookmarks>,
    rename: Option<Rename>,
    /// Lets tests skip the Swift file.
    skip_swift_file: bool,
}

impl BookmarksPlugin {
    fn store(&mut self, cx: &PluginContext) -> &mut Bookmarks {
        if self.store.is_none() {
            let saved = cx.setting(STORE_KEY).and_then(|v| Bookmarks::from_value(&v));
            let loaded = match saved {
                Some(saved) => saved,
                None if self.skip_swift_file => Bookmarks::default(),
                None => read_swift_file().unwrap_or_default(),
            };
            self.store = Some(loaded);
        }
        self.store.as_mut().expect("store loaded above")
    }

    fn save(&mut self, cx: &mut PluginContext) {
        if let Some(store) = &self.store {
            cx.set_setting(STORE_KEY, store.to_value());
        }
    }

    /// The bookmarks of the focused terminal's session.
    pub fn visible(&mut self, cx: &PluginContext) -> Vec<Bookmark> {
        let ns = namespace(cx.terminal);
        self.store(cx).in_namespace(&ns).cloned().collect()
    }

    pub fn apply(&mut self, action: Action, cx: &mut PluginContext) {
        let changed = match action {
            Action::Go(path) => {
                cx.host.cd(&path);
                false
            }
            Action::ToggleCurrent => {
                let cwd = cx.terminal.cwd.clone();
                let ns = namespace(cx.terminal);
                if cwd.is_empty() {
                    return;
                }
                self.store(cx).toggle(Id::new().to_string(), &cwd, &ns);
                true
            }
            Action::Remove(id) => self.store(cx).remove(&id),
            Action::StartRename(id) => {
                let text = self.store(cx).all().iter().find(|b| b.id == id).map(|b| b.name.clone());
                self.rename = text.map(|text| Rename { id, text, focused: false });
                false
            }
            Action::CommitRename => match self.rename.take() {
                Some(r) => self.store(cx).rename(&r.id, &r.text),
                None => false,
            },
            Action::CancelRename => {
                self.rename = None;
                false
            }
            Action::Shift { id, up } => self.store(cx).shift(&id, up),
        };
        if changed {
            self.save(cx);
        }
    }

    fn header(&mut self, ui: &mut Ui, cx: &PluginContext, ns: &str, actions: &mut Vec<Action>) {
        let theme = cx.theme;
        let cwd = &cx.terminal.cwd;
        let bookmarked = self.store(cx).contains(cwd, ns);
        ui.horizontal(|ui| {
            if ns != LOCAL {
                ui.label(Type::Caption.rich(ns).color(theme.accent));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (icon, tip) = if bookmarked {
                    (Icon::Minus, "Remove bookmark")
                } else {
                    (Icon::Plus, "Bookmark current directory")
                };
                if !cwd.is_empty() && widgets::tool_button(ui, icon, tip).clicked() {
                    actions.push(Action::ToggleCurrent);
                }
            });
        });
    }

    fn row(
        &mut self,
        ui: &mut Ui,
        cx: &PluginContext,
        bookmark: &Bookmark,
        index: usize,
        count: usize,
        actions: &mut Vec<Action>,
    ) {
        let theme = cx.theme;
        if let Some(rename) = self.rename.as_mut().filter(|r| r.id == bookmark.id) {
            let response = ui.add(egui::TextEdit::singleline(&mut rename.text).desired_width(f32::INFINITY));
            if !rename.focused {
                response.request_focus();
                rename.focused = true;
            }
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                actions.push(Action::CancelRename);
            } else if response.lost_focus() {
                let enter = ui.input(|i| i.key_pressed(Key::Enter));
                actions.push(if enter { Action::CommitRename } else { Action::CancelRename });
            }
            return;
        }
        let current = bookmark.path == cx.terminal.cwd;
        let height = widgets::ROW_HEIGHT + Space::LG;
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        if ui.is_rect_visible(rect) {
            let painter = ui.painter_at(rect);
            if current || response.hovered() {
                painter.rect_filled(rect, Radius::SM, theme.highlight);
            }
            let color = if current { theme.accent } else { theme.foreground };
            let icon = if current { Icon::Check } else { Icon::Bookmark };
            let x = rect.left() + Space::SM;
            paint_icon(&painter, pos2(x + IconSize::INLINE / 2.0, rect.center().y), icon, IconSize::INLINE, color);
            let text_x = x + IconSize::INLINE + Space::ICON_GAP;
            let clip = egui::Rect::from_min_max(pos2(text_x, rect.top()), rect.right_bottom());
            let painter = painter.with_clip_rect(clip);
            painter.text(
                pos2(text_x, rect.top() + Space::XS),
                Align2::LEFT_TOP,
                &bookmark.name,
                Type::Body.font(),
                color,
            );
            painter.text(
                pos2(text_x, rect.bottom() - Space::XS),
                Align2::LEFT_BOTTOM,
                model::abbreviate(&bookmark.path, &home_dir()),
                Type::Caption.font(),
                theme.muted,
            );
        }
        let response = response.on_hover_text_at_pointer(&bookmark.path);
        if response.clicked() {
            actions.push(Action::Go(bookmark.path.clone()));
        }
        response.context_menu(|ui| {
            let mut item = |ui: &mut Ui, label: &str, enabled: bool, action: Action| {
                if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                    actions.push(action);
                    ui.close();
                }
            };
            let id = bookmark.id.clone();
            item(ui, "Go to bookmark", true, Action::Go(bookmark.path.clone()));
            item(ui, "Rename\u{2026}", true, Action::StartRename(id.clone()));
            ui.separator();
            item(ui, "Move Up", index > 0, Action::Shift { id: id.clone(), up: true });
            item(ui, "Move Down", index + 1 < count, Action::Shift { id: id.clone(), up: false });
            ui.separator();
            item(ui, "Remove", true, Action::Remove(id));
        });
    }
}

impl Plugin for BookmarksPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Bookmarks", "bookmark").description("Saved directory bookmarks").order(30)
    }

    fn deactivate(&mut self) {
        self.store = None;
        self.rename = None;
    }

    fn on_event(&mut self, event: &PluginEvent, _cx: &mut PluginContext) {
        // Another window may have saved the list: reload it on next use.
        if let PluginEvent::SettingChanged { plugin: Some(plugin), key } = event {
            if plugin == ID && key == STORE_KEY {
                self.store = None;
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        let ns = namespace(cx.terminal);
        let mut actions = Vec::new();
        self.header(ui, cx, &ns, &mut actions);
        let list = self.visible(cx);
        if list.is_empty() {
            widgets::empty(ui, cx.theme, "No bookmarks yet");
        }
        for (index, bookmark) in list.iter().enumerate() {
            self.row(ui, cx, bookmark, index, list.len(), &mut actions);
        }
        for action in actions {
            self.apply(action, cx);
        }
    }

    fn commands(&self) -> Vec<Command> {
        vec![Command::new(TOGGLE, "Bookmarks: Bookmark Current Folder")]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        if let Some(n) = id.strip_prefix(JUMP).and_then(|n| n.parse::<usize>().ok()) {
            if let Some(bookmark) = n.checked_sub(1).and_then(|i| self.visible(cx).into_iter().nth(i)) {
                self.apply(Action::Go(bookmark.path), cx);
            }
            return true;
        }
        if id != TOGGLE {
            return false;
        }
        self.apply(Action::ToggleCurrent, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_core::remote::ContainerTool;
    use boo_plugin::serde_json::json;
    use boo_plugin::{RecordingHost, Theme};

    fn plugin() -> BookmarksPlugin {
        BookmarksPlugin { skip_swift_file: true, ..Default::default() }
    }

    fn run(plugin: &mut BookmarksPlugin, terminal: &TerminalContext, host: &mut RecordingHost, actions: Vec<Action>) {
        let theme = Theme::default();
        let mut cx = PluginContext::new(ID, terminal, &theme, host);
        for action in actions {
            plugin.apply(action, &mut cx);
        }
    }

    fn saved(host: &RecordingHost) -> Bookmarks {
        Bookmarks::from_value(&host.plugin_settings[&(ID.to_string(), STORE_KEY.to_string())]).unwrap()
    }

    #[test]
    fn namespaces_match_swift() {
        let mut t = TerminalContext::local("/x");
        assert_eq!(namespace(&t), "local");
        t.remote = Some(RemoteSessionType::Ssh { host: "user@box".into(), alias: None });
        assert_eq!(namespace(&t), "ssh:user@box");
        t.remote = Some(RemoteSessionType::Container { target: "web".into(), tool: ContainerTool::Oc });
        assert_eq!(namespace(&t), "openshift:web");
    }

    #[test]
    fn toggles_the_current_folder_and_persists() {
        let mut p = plugin();
        let terminal = TerminalContext::local("/Users/me/code");
        let mut host = RecordingHost::default();
        run(&mut p, &terminal, &mut host, vec![Action::ToggleCurrent]);
        let list = saved(&host);
        assert_eq!(list.all().len(), 1);
        assert_eq!(list.all()[0].name, "code");
        assert_eq!(list.all()[0].namespace, "local");
        assert_eq!(list.all()[0].id.len(), 36, "a UUID like Swift's");

        // A fresh plugin reads the list back from the settings.
        let mut again = plugin();
        run(&mut again, &terminal, &mut host, vec![Action::ToggleCurrent]);
        assert!(saved(&host).all().is_empty());
    }

    #[test]
    fn click_cds_and_menu_edits() {
        let mut p = plugin();
        let terminal = TerminalContext::local("/a");
        let mut host = RecordingHost::default();
        host.plugin_settings.insert(
            (ID.into(), STORE_KEY.into()),
            json!([
                {"id": "1", "name": "a", "path": "/a", "icon": "folder"},
                {"id": "2", "name": "b", "path": "/b c", "icon": "folder"}
            ]),
        );
        run(&mut p, &terminal, &mut host, vec![Action::Go("/b c".into())]);
        assert!(host.calls[0].contains("cd '/b c'"), "{}", host.calls[0]);

        run(&mut p, &terminal, &mut host, vec![Action::StartRename("2".into())]);
        p.rename.as_mut().unwrap().text = "Bee".into();
        run(&mut p, &terminal, &mut host, vec![Action::CommitRename, Action::Shift { id: "2".into(), up: true }]);
        let names: Vec<_> = saved(&host).all().iter().map(|b| b.name.clone()).collect();
        assert_eq!(names, ["Bee", "a"]);
        run(&mut p, &terminal, &mut host, vec![Action::Remove("1".into())]);
        assert_eq!(saved(&host).all().len(), 1);
    }

    #[test]
    fn remote_sessions_see_their_own_list() {
        let mut p = plugin();
        let mut host = RecordingHost::default();
        let local = TerminalContext::local("/srv");
        let mut remote = TerminalContext::local("/srv");
        remote.remote = Some(RemoteSessionType::Mosh { host: "box".into() });
        run(&mut p, &local, &mut host, vec![Action::ToggleCurrent]);
        run(&mut p, &remote, &mut host, vec![Action::ToggleCurrent]);
        let theme = Theme::default();
        let cx = PluginContext::new(ID, &remote, &theme, &mut host);
        let visible = p.visible(&cx);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].namespace, "mosh:box");
    }

    #[test]
    fn command_toggles() {
        let mut p = plugin();
        let terminal = TerminalContext::local("/a");
        let theme = Theme::default();
        let mut host = RecordingHost::default();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(p.run_command(TOGGLE, &mut cx));
        assert!(!p.run_command("other", &mut cx));
        assert_eq!(p.manifest().id, ID);
    }

    #[test]
    fn jump_commands_cd_to_the_nth_bookmark() {
        let mut p = plugin();
        let terminal = TerminalContext::local("/a");
        let theme = Theme::default();
        let mut host = RecordingHost::default();
        host.plugin_settings.insert(
            (ID.into(), STORE_KEY.into()),
            json!([
                {"id": "1", "name": "a", "path": "/a", "icon": "folder"},
                {"id": "2", "name": "b", "path": "/b", "icon": "folder"}
            ]),
        );
        {
            let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
            assert!(p.run_command("bookmarks.jump.2", &mut cx));
            assert!(p.run_command("bookmarks.jump.7", &mut cx), "no such bookmark: handled, nothing runs");
        }
        assert_eq!(host.calls.len(), 1);
        assert!(host.calls[0].contains("cd '/b'") || host.calls[0].contains("cd /b"), "{}", host.calls[0]);
    }
}
