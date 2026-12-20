//! Notes: one markdown note per workspace plus a global scratch note,
//! edited in the sidebar and saved as you type.
//! Files live in `~/.boo/notes/`, shared with the Swift app.

pub mod editor;
pub mod preview;
pub mod store;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use boo_plugin::egui::{self, Sense, Shape, TextEdit, Ui};
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::poll::Waker;
use boo_plugin::style::{Icon, Radius, Space, Type};
use boo_plugin::{
    ui, Command, ContentType, Manifest, Plugin, PluginContext, PluginEvent, Registry, Task, TerminalContext, Theme,
};

pub use editor::NoteEditor;
pub use store::{NoteFile, NoteMatch};

pub const ID: &str = "notes";
/// Append Selection to Note (Terminal menu): the selection, or the last
/// command and its output, appended to the workspace's note.
pub const APPEND_SELECTION: &str = "notes.appendSelection";
/// How often the open note is checked for outside changes.
/// Smallest editor height, in text rows, on very short sidebars.
const MIN_EDITOR_ROWS: usize = 6;
const RELOAD_EVERY: Duration = Duration::from_secs(1);
/// Search runs this long after the last keystroke.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);

pub fn register(registry: &mut Registry) {
    registry.add_plugin(NotesPlugin::new(default_dir(), home_dir()));
}

/// `~/.boo/notes`.
pub fn default_dir() -> PathBuf {
    PathBuf::from(home_dir()).join(".boo").join("notes")
}

fn home_dir() -> String {
    std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default()
}

/// The active workspace, from the terminal context.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    pub id: String,
    pub name: String,
}

impl Workspace {
    pub fn of(terminal: &TerminalContext) -> Option<Self> {
        terminal.workspace_id.map(|id| Self { id: id.to_string(), name: terminal.workspace_name.clone() })
    }
}

/// What an item of the note switcher does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum NoteAction {
    Open(PathBuf),
    Reveal,
    /// A group heading.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    Workspace,
    Scratch,
    Other,
}

/// Per workspace: which note was shown and whether in preview.
#[derive(Clone, Debug, Default)]
struct Memory {
    other: Option<PathBuf>,
    preview: bool,
}

#[derive(Default)]
struct Search {
    query: String,
    searched: Option<String>,
    changed: Option<Instant>,
    task: Option<Task<(String, Vec<NoteMatch>)>>,
    results: Vec<NoteMatch>,
}

pub struct NotesPlugin {
    dir: PathBuf,
    home: String,
    workspace: Option<Workspace>,
    /// Titles already written to `titles.json`.
    remembered: Vec<(PathBuf, String)>,
    /// Another note shown instead of the workspace's; `None`: the workspace note.
    other: Option<PathBuf>,
    preview: bool,
    memory: HashMap<String, Memory>,
    editor: Option<NoteEditor>,
    reload_checked: Option<Instant>,
    search: Option<Search>,
    /// A 1-based line to put the cursor on once the editor shows.
    jump_to: Option<usize>,
    error: Option<String>,
    waker: Option<Waker>,
}

impl NotesPlugin {
    pub fn new(dir: PathBuf, home: String) -> Self {
        Self {
            dir,
            home,
            workspace: None,
            remembered: Vec::new(),
            other: None,
            preview: false,
            memory: HashMap::new(),
            editor: None,
            reload_checked: None,
            search: None,
            jump_to: None,
            error: None,
            waker: None,
        }
    }

    /// The workspace note, or the scratch note with no workspace.
    fn home_note(&self) -> PathBuf {
        match &self.workspace {
            Some(w) => store::path(&self.dir, &w.id),
            None => store::scratch_path(&self.dir),
        }
    }

    pub fn current_path(&self) -> PathBuf {
        self.other.clone().unwrap_or_else(|| self.home_note())
    }

    pub fn kind(&self) -> NoteKind {
        let path = self.current_path();
        if store::is_scratch(&path) {
            NoteKind::Scratch
        } else if path == self.home_note() {
            NoteKind::Workspace
        } else {
            NoteKind::Other
        }
    }

    fn home_title(&self) -> String {
        self.workspace.as_ref().map_or_else(|| store::SCRATCH_TITLE.to_string(), |w| w.name.clone())
    }

    fn title_of(&self, path: &Path) -> String {
        if store::is_scratch(path) {
            return store::SCRATCH_TITLE.to_string();
        }
        if *path == self.home_note() {
            return self.home_title();
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        store::titles(&self.dir)
            .get(&name)
            .cloned()
            .unwrap_or_else(|| name.strip_suffix(".md").unwrap_or(&name).to_string())
    }

    /// Follows the active workspace; records its name in `titles.json`
    /// (off the UI thread) so other workspaces list it by name.
    fn follow_workspace(&mut self, terminal: &TerminalContext) {
        let workspace = Workspace::of(terminal);
        if workspace == self.workspace {
            return;
        }
        if let Some(w) = workspace.as_ref().filter(|w| !w.name.is_empty()) {
            let title = (store::path(&self.dir, &w.id), w.name.clone());
            if !self.remembered.contains(&title) {
                self.remembered.push(title.clone());
                std::thread::spawn(move || store::remember_titles(&[title]));
            }
        }
        self.set_workspace(workspace);
    }

    /// Switches to `workspace`'s note, remembering what the last one showed.
    pub fn set_workspace(&mut self, workspace: Option<Workspace>) {
        if workspace.as_ref().map(|w| &w.id) == self.workspace.as_ref().map(|w| &w.id) {
            self.workspace = workspace;
            return;
        }
        if let Some(old) = &self.workspace {
            self.memory.insert(old.id.clone(), Memory { other: self.other.clone(), preview: self.preview });
        }
        let memory = workspace.as_ref().and_then(|w| self.memory.get(&w.id)).cloned().unwrap_or_default();
        self.workspace = workspace;
        self.other = memory.other;
        self.preview = memory.preview;
        self.sync_editor();
    }

    /// Shows `path` (`None`: the workspace note), optionally at `line`.
    pub fn open(&mut self, path: Option<PathBuf>, line: Option<usize>) {
        self.other = path.filter(|p| *p != self.home_note());
        self.search = None;
        if line.is_some() {
            self.preview = false;
        }
        self.jump_to = line;
        self.sync_editor();
    }

    /// Points the editor at the current note, saving the one it leaves.
    fn sync_editor(&mut self) {
        let path = self.current_path();
        if self.editor.as_ref().is_some_and(|e| e.path() == path) {
            return;
        }
        self.save();
        self.editor = Some(NoteEditor::open(path));
    }

    fn editor(&mut self) -> &mut NoteEditor {
        self.sync_editor();
        self.editor.as_mut().expect("synced")
    }

    pub fn text(&mut self) -> &mut String {
        &mut self.editor().text
    }

    /// Appends the focused terminal's selection, or else its last command
    /// and output, to the active workspace's note.
    pub fn append_selection(&mut self, cx: &mut PluginContext) {
        let (Some(tab), Some(workspace)) = (cx.terminal.tab, Workspace::of(cx.terminal)) else { return };
        let Some(capture) = cx.host.capture(tab) else {
            cx.host.toast_kind("Nothing to append: select text or run a command first", boo_plugin::ToastKind::Warning);
            return;
        };
        let path = store::path(&self.dir, &workspace.id);
        let open = self.editor.as_ref().is_some_and(|editor| editor.path() == path);
        if open {
            self.save();
        }
        let block = store::append_block(
            &capture.text,
            capture.command.as_deref(),
            Some(&cx.terminal.cwd),
            &store::now_stamp(),
            &self.home,
        );
        if store::append(&path, &block).is_err() {
            cx.host.toast_kind("Could not write the note", boo_plugin::ToastKind::Error);
            return;
        }
        if open {
            self.editor = Some(NoteEditor::open(path.clone()));
        }
        let title = (path, workspace.name);
        if !title.1.is_empty() && !self.remembered.contains(&title) {
            self.remembered.push(title.clone());
            let _ = store::remember_titles(std::slice::from_ref(&title));
        }
        let name = if title.1.is_empty() { "the workspace" } else { &title.1 };
        cx.host.toast_kind(&format!("Appended to {name} note"), boo_plugin::ToastKind::Success);
    }

    pub fn save(&mut self) {
        if let Some(editor) = &mut self.editor {
            let result = editor.save();
            self.error = result.err().map(|e| format!("Could not save note: {e}"));
        }
    }

    pub fn toggle_search(&mut self) {
        self.search = if self.search.is_some() { None } else { Some(Search::default()) };
    }

    pub fn toggle_preview(&mut self) {
        if self.search.take().is_some() {
            self.preview = true;
            return;
        }
        self.preview = !self.preview;
        if self.preview {
            self.save();
        }
    }

    /// Saves, then opens the note in an editor tab (creating the file so the
    /// tab has something to open).
    pub fn open_in_tab(&mut self, cx: &mut PluginContext) {
        self.save();
        let path = self.current_path();
        if !path.exists() {
            let _ = std::fs::create_dir_all(&self.dir);
            let _ = std::fs::write(&path, "");
        }
        cx.host.open_tab(ContentType::Editor, &path.to_string_lossy());
    }

    /// Starts a search once typing paused; picks up a finished one.
    fn poll_search(&mut self) {
        let waker = self.waker.clone();
        let dir = self.dir.clone();
        let Some(search) = &mut self.search else { return };
        if let Some((query, results)) = search.task.as_mut().and_then(Task::take) {
            search.task = None;
            search.searched = Some(query);
            search.results = results;
        }
        let due = search.changed.is_none_or(|t| t.elapsed() >= SEARCH_DEBOUNCE);
        let running = search.task.as_ref().is_some_and(Task::running);
        if due && !running && search.searched.as_deref() != Some(search.query.as_str()) {
            let query = search.query.clone();
            if query.trim().is_empty() {
                search.searched = Some(query);
                search.results.clear();
                return;
            }
            search.task = Some(Task::spawn(waker, move || {
                let results = store::search(&dir, &query, store::SEARCH_LIMIT);
                (query, results)
            }));
        }
    }

    fn header(&mut self, ui: &mut Ui, theme: &Theme, cx: &mut PluginContext) {
        let current = self.current_path();
        let title = self.title_of(&current);
        let searching = self.search.is_some();
        let subtitle = match self.kind() {
            NoteKind::Workspace => "This workspace's note",
            NoteKind::Scratch => "Shared by all workspaces",
            NoteKind::Other => "Another workspace's note",
        };
        let path = store::abbreviate(&current.to_string_lossy(), &self.home);
        let header = ui::Header::new(&title).menu().context(subtitle, Some(&path)).show(ui, theme, |bar| {
            let open = bar.button(Icon::ExternalLink, "Open note in an editor tab").clicked();
            let editing_preview = self.preview && !searching;
            let tip = if editing_preview { "Edit note" } else { "Preview note" };
            let preview = bar.toggle(Icon::Eye, tip, editing_preview).clicked();
            let tip = if searching { "Close search" } else { "Search all notes" };
            let search = bar.toggle(Icon::Search, tip, searching).clicked();
            (open, preview, search)
        });
        let owner = ui.make_persistent_id("notes.switcher");
        let title = header.title.on_hover_text(format!("Switch note — {path}"));
        if title.clicked() {
            self.note_menu().show_for(ui.ctx(), owner, &title);
        }
        if let Some(action) = ActionMenu::<NoteAction>::take(ui.ctx(), owner) {
            self.run_note_action(action, cx);
        }
        let (open, preview, search) = header.inner;
        if open {
            self.open_in_tab(cx);
        }
        if preview {
            self.toggle_preview();
        }
        if search {
            self.toggle_search();
        }
        if self.other.is_some() {
            let back = format!("Back to {}", self.home_title());
            if ui.link(Type::Body.rich(back)).on_hover_text("Show this workspace's note").clicked() {
                self.open(None, None);
            }
        }
    }

    /// The note switcher, as a native menu: the notes by group, the open one
    /// checked, then Reveal.
    fn note_menu(&self) -> ActionMenu<NoteAction> {
        let current = self.current_path();
        let notes = store::list(&self.dir);
        let mut menu = ActionMenu::new();
        let entry = |menu: &mut ActionMenu<NoteAction>, path: PathBuf, title: &str| {
            let checked = path == current;
            menu.add(MenuItem::new("", title).checked(checked), NoteAction::Open(path));
        };
        if self.workspace.is_some() {
            menu.add(MenuItem::new("", "This Workspace").enabled(false), NoteAction::None);
            entry(&mut menu, self.home_note(), &self.home_title());
            menu.separator();
        }
        menu.add(MenuItem::new("", "Global").enabled(false), NoteAction::None);
        entry(&mut menu, store::scratch_path(&self.dir), store::SCRATCH_TITLE);
        let home = self.home_note();
        let others: Vec<&NoteFile> = notes.iter().filter(|n| n.path != home && !store::is_scratch(&n.path)).collect();
        if !others.is_empty() {
            menu.separator();
            menu.add(MenuItem::new("", "Other Workspaces").enabled(false), NoteAction::None);
            for note in others {
                entry(&mut menu, note.path.clone(), &note.title);
            }
        }
        menu.separator();
        menu.add(MenuItem::new("", "Reveal Notes Folder in Finder").icon(Icon::FolderOpen), NoteAction::Reveal);
        menu
    }

    fn run_note_action(&mut self, action: NoteAction, cx: &mut PluginContext) {
        match action {
            NoteAction::Open(path) => self.open(Some(path), None),
            NoteAction::Reveal => {
                let _ = std::fs::create_dir_all(&self.dir);
                cx.host.reveal(&self.dir.to_string_lossy());
            }
            NoteAction::None => {}
        }
    }

    fn draw_search(&mut self, ui: &mut Ui, theme: &Theme) {
        let Some(search) = &mut self.search else { return };
        let response = ui::search(ui, &mut search.query, "Search all notes");
        if response.changed() {
            search.changed = Some(Instant::now());
            ui.ctx().request_repaint_after(SEARCH_DEBOUNCE);
        }
        ui.add_space(Space::XS);
        let searched = search.searched.as_deref() == Some(search.query.as_str());
        if search.query.trim().is_empty() {
            return;
        }
        if searched && search.results.is_empty() {
            ui::empty(ui, theme, "No matches");
            return;
        }
        let mut pick = None;
        for (i, m) in search.results.iter().enumerate() {
            if match_row(ui, theme, m, i).clicked() {
                pick = Some((m.path.clone(), m.line));
            }
        }
        if let Some((path, line)) = pick {
            self.open(Some(path), Some(line));
        }
    }

    fn draw_editor(&mut self, ui: &mut Ui, theme: &Theme) {
        let hint = match self.kind() {
            NoteKind::Workspace => format!("Notes for {}. Saved as you type.", self.home_title()),
            NoteKind::Scratch => "Scratch note, shared by all workspaces.".to_string(),
            NoteKind::Other => "Empty note.".to_string(),
        };
        let jump = self.jump_to.take();
        let path = self.current_path();
        let id = ui.make_persistent_id(("notes-editor", &path));
        let editor = self.editor();
        if let Some(line) = jump {
            let index = editor::line_start(&editor.text, line);
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
            let cursor = egui::text::CCursor::new(index);
            state.cursor.set_char_range(Some(egui::text_selection::CCursorRange::one(cursor)));
            state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
        }
        // Fill the visible remainder of the body. Not `available_height()`: inside the
        // host's auto-shrink scroll area that would inflate content by a viewport.
        let fill = (ui.clip_rect().bottom() - ui.cursor().top()).max(0.0);
        let output = TextEdit::multiline(&mut editor.text)
            .id(id)
            .hint_text(hint)
            .font(egui::TextStyle::Monospace)
            .text_color(theme.foreground)
            .desired_width(f32::INFINITY)
            .desired_rows(MIN_EDITOR_ROWS)
            .min_size(egui::vec2(0.0, fill))
            .frame(egui::Frame::NONE)
            .show(ui);
        // The whole filled area is the TextEdit's rect, so a click below the text focuses it;
        // make sure the caret lands at the end when it was not already placed by egui.
        if output.response.clicked() && !output.response.has_focus() {
            let end = egui::text::CCursor::new(editor.text.chars().count());
            let mut state = output.state.clone();
            state.cursor.set_char_range(Some(egui::text_selection::CCursorRange::one(end)));
            state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
        }
        if output.response.changed() {
            editor.edited(Instant::now());
        }
        if editor.is_dirty() {
            ui.ctx().request_repaint_after(editor::AUTOSAVE_AFTER);
        }
    }

    fn draw_preview(&mut self, ui: &mut Ui, theme: &Theme) {
        let text = self.editor().text.clone();
        if text.trim().is_empty() {
            let state = ui::EmptyState::new(Icon::StickyNote, "This note is empty")
                .body("Write it in the editor; the preview shows it here.")
                .action_icon("Edit note", Icon::Pencil);
            if state.show(ui, theme).action {
                self.preview = false;
            }
            return;
        }
        preview::show(ui, theme, &preview::parse(&text));
    }
}

impl Plugin for NotesPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Notes", "note.text")
            .description("Markdown notes per workspace, saved to ~/.boo/notes")
            .order(65)
    }

    fn activate(&mut self, cx: &mut PluginContext) {
        self.follow_workspace(cx.terminal);
    }

    fn deactivate(&mut self) {
        self.save();
        self.editor = None;
        self.search = None;
    }

    fn on_event(&mut self, event: &PluginEvent, cx: &mut PluginContext) {
        if let PluginEvent::WorkspaceChanged { .. } = event {
            self.follow_workspace(cx.terminal);
        }
    }

    fn update(&mut self, cx: &mut PluginContext) {
        self.follow_workspace(cx.terminal);
        if let Some(editor) = &mut self.editor {
            match editor.tick(Instant::now()) {
                Ok(_) => {}
                Err(e) => self.error = Some(format!("Could not save note: {e}")),
            }
            if self.reload_checked.is_none_or(|t| t.elapsed() >= RELOAD_EVERY) {
                self.reload_checked = Some(Instant::now());
                editor.reload_if_changed();
            }
        }
        self.poll_search();
    }

    fn commands(&self) -> Vec<Command> {
        vec![Command::new(APPEND_SELECTION, "Append Selection to Note").menu("Terminal")]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        if id != APPEND_SELECTION {
            return false;
        }
        self.append_selection(cx);
        true
    }

    /// Pinned header: title, switcher menu, actions and the back link.
    fn sidebar_header(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        self.header(ui, cx.theme, cx);
    }

    fn sidebar(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        self.waker.get_or_insert_with(|| boo_plugin::poll::waker(ui.ctx()));
        let theme = cx.theme;
        if let Some(error) = &self.error {
            ui::error(ui, theme, error);
        }
        ui.add_space(Space::XS);
        if self.search.is_some() {
            self.draw_search(ui, theme);
        } else if self.preview {
            self.draw_preview(ui, theme);
        } else {
            self.draw_editor(ui, theme);
        }
    }
}

/// One search hit: `title · line N` over the matching line.
fn match_row(ui: &mut Ui, theme: &Theme, m: &NoteMatch, index: usize) -> egui::Response {
    let background = ui.painter().add(Shape::Noop);
    let inner = ui.vertical(|ui| {
        ui.add_space(Space::XS);
        ui.label(Type::Caption.rich(format!("{} · line {}", m.title, m.line)).color(theme.text_secondary));
        ui.add(egui::Label::new(Type::MonoBody.rich(m.text.as_str()).color(theme.foreground)).truncate());
        ui.add_space(Space::XS);
    });
    let mut rect = inner.response.rect;
    rect.set_width(ui.available_width());
    let response = ui.interact(rect, ui.make_persistent_id(("note-match", index, &m.path, m.line)), Sense::click());
    if response.hovered() {
        ui.painter().set(background, Shape::rect_filled(rect, Radius::SM, theme.highlight));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{Id, RecordingHost};

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("boo-notes-plugin-{}", boo_plugin::Id::new()))
    }

    fn workspace(id: &str, name: &str) -> Workspace {
        Workspace { id: id.into(), name: name.into() }
    }

    #[test]
    fn manifest_matches_swift() {
        let m = NotesPlugin::new(temp_dir(), String::new()).manifest();
        assert_eq!(m.id, "notes");
        assert_eq!(m.name, "Notes");
        assert_eq!(m.icon, "note.text");
        assert!(m.default_enabled);
    }

    #[test]
    fn follows_context_workspace_and_records_titles() {
        let dir = temp_dir();
        let mut plugin = NotesPlugin::new(dir.clone(), String::new());
        let id = Id::new();
        let mut terminal = TerminalContext::local("/p");
        terminal.workspace_id = Some(id);
        terminal.workspace_name = "boo".into();
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.activate(&mut cx);
        let file = format!("{}.md", id.to_string().to_lowercase());
        assert_eq!(plugin.current_path(), dir.join(&file));
        assert_eq!(plugin.kind(), NoteKind::Workspace);
        // The title is written off the UI thread.
        for _ in 0..100 {
            if !store::titles(&dir).is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(store::titles(&dir)[&file], "boo");
        plugin.update(&mut cx);
        assert!(host.calls.is_empty(), "no control polling");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn append_selection_writes_the_workspace_note() {
        let dir = temp_dir();
        let mut plugin = NotesPlugin::new(dir.clone(), "/Users/me".into());
        let id = Id::new();
        let mut terminal = TerminalContext::local("/Users/me/dev");
        terminal.workspace_id = Some(id);
        terminal.workspace_name = "boo".into();
        terminal.tab = Some(Id::new());
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(plugin.run_command(APPEND_SELECTION, &mut cx));
        let path = store::path(&dir, &id.to_string());
        assert!(!path.exists(), "nothing captured, nothing written");

        host.captured = Some(boo_plugin::Capture {
            text: "total 0\n".into(),
            command: Some("ls".into()),
            exit_code: Some(0),
            finished: true,
        });
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(plugin.run_command(APPEND_SELECTION, &mut cx));
        let note = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(note.contains("`~/dev`"), "{note}");
        assert!(note.contains("$ ls\ntotal 0"), "{note}");
        assert_eq!(store::titles(&dir)[&format!("{}.md", id.to_string().to_lowercase())], "boo");
        assert!(!plugin.run_command("other", &mut cx));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn no_workspace_shows_scratch() {
        let plugin = NotesPlugin::new(temp_dir(), String::new());
        assert_eq!(plugin.kind(), NoteKind::Scratch);
    }

    #[test]
    fn edits_save_and_switching_remembers_per_workspace() {
        let dir = temp_dir();
        let mut plugin = NotesPlugin::new(dir.clone(), String::new());
        plugin.set_workspace(Some(workspace("A", "a")));
        plugin.text().push_str("note a");
        plugin.open(Some(store::scratch_path(&dir)), None);
        assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), "note a", "switching saves");
        assert_eq!(plugin.kind(), NoteKind::Scratch);
        plugin.toggle_preview();

        plugin.set_workspace(Some(workspace("B", "b")));
        assert_eq!(plugin.kind(), NoteKind::Workspace);
        assert!(!plugin.preview);
        plugin.set_workspace(Some(workspace("A", "a")));
        assert_eq!(plugin.kind(), NoteKind::Scratch, "workspace A remembers the scratch note");
        assert!(plugin.preview);
        plugin.open(None, None);
        assert_eq!(plugin.text(), "note a");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn opening_a_match_leaves_preview_and_search() {
        let dir = temp_dir();
        let mut plugin = NotesPlugin::new(dir.clone(), String::new());
        plugin.set_workspace(Some(workspace("A", "a")));
        plugin.preview = true;
        plugin.toggle_search();
        plugin.open(Some(dir.join("a.md")), Some(3));
        assert!(plugin.search.is_none() && !plugin.preview);
        assert_eq!(plugin.jump_to, Some(3));
        assert!(plugin.other.is_none(), "the workspace's own note is not 'other'");
    }

    #[test]
    fn open_in_tab_creates_file() {
        let dir = temp_dir();
        let mut plugin = NotesPlugin::new(dir.clone(), String::new());
        let terminal = TerminalContext::local("/p");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.open_in_tab(&mut cx);
        assert!(dir.join("scratch.md").exists());
        assert_eq!(host.calls_to("open_tab").len(), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn search_runs_in_background() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("scratch.md"), "alpha\nbeta").unwrap();
        let mut plugin = NotesPlugin::new(dir.clone(), String::new());
        plugin.toggle_search();
        plugin.search.as_mut().unwrap().query = "BETA".into();
        for _ in 0..200 {
            plugin.poll_search();
            if plugin.search.as_ref().unwrap().searched.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let results = &plugin.search.as_ref().unwrap().results;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].line, 2);
        std::fs::remove_dir_all(dir).ok();
    }
}
