//! Text editor content viewer: line numbers, tree-sitter syntax colors,
//! multiple cursors, find and replace, save with Primary+S, and reload when
//! the file changes on disk.

mod commands;
mod document;
mod grammars;
mod highlight;
mod search;
mod selection;
mod view;

use std::collections::HashMap;

use boo_plugin::{ContentState, ContentType, ContentViewer, Id, PluginContext, Registry};

pub use document::{find_all, line_column, load, Document, Loaded, MAX_EDIT_BYTES};
pub use highlight::{highlight, language_for, language_named, Kind, Language, Span};
pub use view::{syntax_color, EditorTab};

/// Command prefix that opens a tab's find bar; the tab id follows. The app
/// sends it for Find (Cmd+F) while an editor tab has focus: the menu owns the
/// key, so the editor never sees it.
pub const FIND_PREFIX: &str = "editor.find:";

/// Adds this crate's contributions to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_viewer(EditorViewer::default());
}

/// Draws editor tabs; keeps one buffer per tab.
#[derive(Default)]
pub struct EditorViewer {
    tabs: HashMap<Id, view::EditorTab>,
    /// The cursor each tab's state held last frame, to tell a jump from outside
    /// (`open_file_at`) from the write-back of our own cursor.
    cursors: HashMap<Id, (i64, i64)>,
}

impl ContentViewer for EditorViewer {
    fn id(&self) -> &'static str {
        "editor"
    }

    fn handles(&self, kind: ContentType) -> bool {
        kind == ContentType::Editor
    }

    fn show(&mut self, ui: &mut boo_plugin::egui::Ui, tab: Id, state: &ContentState, cx: &mut PluginContext) {
        let ContentState::Editor(editor) = state else { return };
        let path = editor.file_path.as_deref().filter(|p| !p.is_empty()).map(std::path::PathBuf::from);
        let entry = self
            .tabs
            .entry(tab)
            .or_insert_with(|| view::EditorTab::new(path.clone(), (editor.cursor_line, editor.cursor_column)));
        let wanted = (editor.cursor_line, editor.cursor_column);
        if entry.path != path {
            *entry = view::EditorTab::new(path, wanted);
        } else if self.cursors.get(&tab).is_some_and(|seen| *seen != wanted) {
            entry.jump(wanted.0, wanted.1);
        }
        self.cursors.insert(tab, wanted);
        entry.show(ui, tab, cx);

        let mut next = editor.clone();
        next.is_dirty = entry.dirty();
        if let Some((line, column)) = entry.saved_cursor() {
            (next.cursor_line, next.cursor_column) = (line as i64, column as i64);
        }
        if next != *editor {
            self.cursors.insert(tab, (next.cursor_line, next.cursor_column));
            cx.host.set_content(tab, ContentState::Editor(next));
        }
    }

    fn is_dirty(&self, tab: Id) -> bool {
        self.tabs.get(&tab).is_some_and(view::EditorTab::dirty)
    }

    fn save(&mut self, tab: Id, _cx: &mut PluginContext) -> Result<(), String> {
        match self.tabs.get_mut(&tab) {
            Some(editor) => editor.save(),
            None => Ok(()),
        }
    }

    fn run_command(&mut self, id: &str, _cx: &mut PluginContext) -> bool {
        if let Some(tab) = id.strip_prefix(FIND_PREFIX).and_then(|t| t.parse::<Id>().ok()) {
            if let Some(editor) = self.tabs.get_mut(&tab) {
                editor.open_find(false);
            }
            return true;
        }
        let Some(tab) = id.strip_prefix(view::RELOAD_PREFIX).and_then(|t| t.parse::<Id>().ok()) else {
            return false;
        };
        if let Some(editor) = self.tabs.get_mut(&tab) {
            editor.reload();
        }
        true
    }

    fn closed(&mut self, tab: Id) {
        self.tabs.remove(&tab);
        self.cursors.remove(&tab);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{RecordingHost, TerminalContext, Theme};

    #[test]
    fn takes_only_its_own_reload_commands() {
        let mut viewer = EditorViewer::default();
        let mut host = RecordingHost::new();
        let terminal = TerminalContext::default();
        let theme = Theme::default();
        let mut cx = PluginContext::new("editor", &terminal, &theme, &mut host);
        let tab = Id::new();
        assert!(viewer.run_command(&format!("{}{tab}", view::RELOAD_PREFIX), &mut cx));
        assert!(!viewer.run_command("editor.reload:not-an-id", &mut cx));
        assert!(!viewer.run_command("git-panel.confirmed", &mut cx));
    }
}
