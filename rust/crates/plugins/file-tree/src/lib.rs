//! Files: the local file tree panel (Swift's `LocalFileTreePlugin`). It
//! follows the focused terminal's folder, loads folders lazily off the UI
//! thread, filters with a fuzzy search, colors git changes and opens files
//! the way the open settings say.
//!
//! Layers: [`model`] (tree, browse history, naming), [`git`], [`filter`] and
//! [`open`] are pure; [`fetch`] touches the disk and runs git; the view
//! module draws egui and turns clicks into [`Action`]s that
//! [`FileTreePlugin::apply`] carries out.

pub mod fetch;
pub mod filter;
pub mod git;
pub mod icons;
pub mod layout;
pub mod model;
pub mod nav;
pub mod open;
mod view;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use boo_plugin::host::shell_quote;
use boo_plugin::poll::Waker;
use boo_plugin::{
    egui, files, process, Command, ContentType, Id, Manifest, Plugin, PluginContext, PluginEvent, Poller, Registry,
    SettingField, Task, TerminalContext,
};

use crate::filter::{IndexEntry, Match};
use crate::git::GitStatusMap;
use crate::model::{BrowseState, Tree};
use crate::open::{EditorPatterns, OpenAction, OpenSettings, BUILT_IN_EDITOR_PATTERNS};

pub const ID: &str = "file-tree-local";

pub const SHOW_HIDDEN: &str = "showHiddenFiles";
pub const SHOW_ICONS: &str = "showIcons";
pub const SHOW_PATH: &str = "showPath";
pub const SHOW_PROCESS: &str = "showProcess";
pub const SHOW_FILTER_BAR: &str = "showFilterBar";
pub const SHOW_NAVIGATION_BAR: &str = "showNavigationBar";
pub const STICKY_FOLDERS: &str = "stickyFolders";
pub const GIT_DECORATIONS: &str = "gitDecorations";
pub const DIM_IGNORED: &str = "dimIgnored";
pub const NAVIGATION_MODE: &str = "navigationMode";
pub const FOLLOW_TERMINAL: &str = "followTerminal";
pub const EDITOR_FILE_PATTERNS: &str = "editorFilePatterns";
pub const MARKDOWN_OPEN_MODE: &str = "markdownOpenMode";
pub const IMAGE_OPEN_MODE: &str = "imageOpenMode";
pub const TEXT_OPEN_MODE: &str = "textOpenMode";
pub const HTML_OPEN_IN_BROWSER: &str = "htmlOpenInBrowser";
pub const PDF_OPEN_IN_BROWSER: &str = "pdfOpenInBrowser";

/// The app setting with the terminal editor command (`nvim`, `hx`, ...).
const FILE_EDITOR_COMMAND: &str = "fileEditorCommand";

const SETTINGS: &[SettingField] = &[
    SettingField::bool(SHOW_HIDDEN, "Show hidden files", false),
    SettingField::bool(SHOW_ICONS, "Show file icons", true),
    SettingField::bool(SHOW_PATH, "Show path in header", true),
    SettingField::bool(SHOW_PROCESS, "Show running process in header", true),
    SettingField::bool(SHOW_FILTER_BAR, "Show filter bar", true),
    SettingField::bool(SHOW_NAVIGATION_BAR, "Show navigation bar", true),
    SettingField::bool(STICKY_FOLDERS, "Sticky folder headers", true),
    SettingField::bool(GIT_DECORATIONS, "Git status colors", true),
    SettingField::bool(DIM_IGNORED, "Dim git-ignored files", true),
    SettingField::choice(NAVIGATION_MODE, "Folder navigation", "browse", &["browse", "terminal"])
        .with_help("browse: opening a folder shows it here. terminal: it cds the terminal."),
    SettingField::bool(FOLLOW_TERMINAL, "Follow the terminal folder", true)
        .with_help("Return to the terminal's folder when the shell changes directory."),
    SettingField::text(EDITOR_FILE_PATTERNS, "Editor file patterns", BUILT_IN_EDITOR_PATTERNS)
        .with_help("Comma-separated extensions, names or globs (*.{js,ts}) that open in the editor."),
    SettingField::choice(
        MARKDOWN_OPEN_MODE,
        "Open Markdown in",
        "preview",
        &["preview", "builtInEditor", "editor", "external"],
    ),
    SettingField::choice(IMAGE_OPEN_MODE, "Open images in", "imageViewer", &["imageViewer", "kitty", "external"]),
    SettingField::choice(TEXT_OPEN_MODE, "Open text files in", "editor", &["editor", "terminalEditor", "external"]),
    SettingField::bool(HTML_OPEN_IN_BROWSER, "Open HTML in the browser", false),
    SettingField::bool(PDF_OPEN_IN_BROWSER, "Open PDF in Boo", true),
];

const UP: &str = "file-tree-local.up";
const BACK: &str = "file-tree-local.back";
const FORWARD: &str = "file-tree-local.forward";
const TOGGLE_HIDDEN: &str = "file-tree-local.toggleHidden";
const REFRESH: &str = "file-tree-local.refresh";
const COLLAPSE_ALL: &str = "file-tree-local.collapseAll";

/// Trees kept for roots recently shown.
const MAX_TREES: usize = 10;
/// How often the open folders are checked for changes (there is no file
/// watcher): a folder is only reread when its modification time moved.
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const GIT_INTERVAL: Duration = Duration::from_secs(5);

/// Adds the plugin to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_plugin(FileTreePlugin::default());
}

/// Something the user asked for in the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Select(String),
    Toggle(String),
    Expand(String),
    Collapse(String),
    /// Shows a file in Quick Look (macOS), else opens it.
    QuickLook(String),
    /// Opens a file by the open settings.
    Open(String),
    OpenExternal(String),
    /// Opens an HTML or PDF file in a browser tab.
    OpenInBrowser(String),
    /// A double-clicked folder: browse it or cd into it, by navigation mode.
    Activate(String),
    Browse(String),
    Cd(String),
    NewTerminalTab(String),
    CollapseBelow(String),
    PastePath(String),
    Cat(String),
    Reveal(String),
    CopyPath(String),
    CopyRelativePath(String),
    StartCreate {
        dir: String,
        folder: bool,
    },
    StartRename(String),
    Duplicate(String),
    AskDelete(String),
    ConfirmDelete,
    CancelDelete,
    CommitEdit,
    CancelEdit,
    Back,
    Forward,
    Up,
    /// Re-links the panel to the terminal's folder.
    Attach,
    /// cds the terminal to the folder the panel shows.
    CdRoot,
    Refresh,
    CollapseAll,
    ToggleHidden,
    /// A filter result was picked (path relative to the root).
    FilterPick {
        rel: String,
        is_dir: bool,
    },
    ClearFilter,
    DismissNotice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    NewFile,
    NewFolder,
    Rename,
}

/// A name being typed into the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineEdit {
    pub kind: EditKind,
    /// The folder the new item goes in, or that holds the renamed one.
    pub dir: String,
    /// The item being renamed.
    pub path: Option<String>,
    pub text: String,
    /// Whether the text field got focus yet.
    pub focused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub error: bool,
}

type Listings = Vec<(String, fetch::Fetched)>;

struct Load {
    root: String,
    dirs: Vec<String>,
    task: Task<Listings>,
}

/// The filter bar's state: the query, the index it searches and the results.
#[derive(Default)]
struct FilterState {
    query: String,
    /// `root` and hidden flag the index was built for.
    index_key: Option<String>,
    index: Option<Arc<Vec<IndexEntry>>>,
    index_task: Option<(String, Task<Vec<IndexEntry>>)>,
    ranked_query: Option<String>,
    results: Vec<Match>,
    rank_task: Option<(String, Task<Vec<Match>>)>,
}

impl FilterState {
    fn active(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn clear(&mut self) {
        let index_task = self.index_task.take();
        *self = Self::default();
        // A build in flight is simply dropped; its thread ends on its own.
        drop(index_task);
    }

    /// Takes finished work and starts what the current query needs.
    fn step(&mut self, root: &str, show_hidden: bool, waker: Option<Waker>) {
        if !self.active() {
            return;
        }
        let key = format!("{show_hidden}\n{root}");
        if let Some((task_key, task)) = &mut self.index_task {
            if let Some(entries) = task.take() {
                if *task_key == key {
                    self.index = Some(Arc::new(entries));
                    self.index_key = Some(key.clone());
                    self.ranked_query = None;
                }
                self.index_task = None;
            }
        }
        if self.index_key.as_deref() != Some(&key) && self.index_task.as_ref().is_none_or(|(k, _)| *k != key) {
            self.index = None;
            self.results.clear();
            self.ranked_query = None;
            let root = root.to_string();
            let task = Task::spawn(waker.clone(), move || fetch::build_index(&root, show_hidden));
            self.index_task = Some((key, task));
            return;
        }
        if let Some((query, task)) = &mut self.rank_task {
            if let Some(results) = task.take() {
                if *query == self.query {
                    self.results = results;
                    self.ranked_query = Some(query.clone());
                }
                self.rank_task = None;
            }
        }
        let Some(index) = self.index.clone() else { return };
        if self.rank_task.is_none() && self.ranked_query.as_deref() != Some(&self.query) {
            let query = self.query.clone();
            let q = query.clone();
            let task = Task::spawn(waker, move || filter::rank(&index, &q, filter::RESULT_LIMIT));
            self.rank_task = Some((query, task));
        }
    }

    fn searching(&self) -> bool {
        self.index_task.is_some() || self.rank_task.is_some()
    }
}

/// The settings the view reads every frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewSettings {
    pub show_hidden: bool,
    pub show_icons: bool,
    pub show_filter_bar: bool,
    pub show_navigation_bar: bool,
    pub git_decorations: bool,
    pub dim_ignored: bool,
    pub terminal_navigation: bool,
    pub sticky_folders: bool,
}

impl ViewSettings {
    pub fn read(cx: &PluginContext) -> Self {
        Self {
            show_hidden: cx.setting_bool(SHOW_HIDDEN, false),
            show_icons: cx.setting_bool(SHOW_ICONS, true),
            show_filter_bar: cx.setting_bool(SHOW_FILTER_BAR, true),
            show_navigation_bar: cx.setting_bool(SHOW_NAVIGATION_BAR, true),
            git_decorations: cx.setting_bool(GIT_DECORATIONS, true),
            dim_ignored: cx.setting_bool(DIM_IGNORED, true),
            terminal_navigation: cx.setting_string(NAVIGATION_MODE, "browse") == "terminal",
            sticky_folders: cx.setting_bool(STICKY_FOLDERS, true),
        }
    }
}

/// The open settings from the plugin settings.
pub fn open_settings(cx: &PluginContext) -> OpenSettings {
    OpenSettings {
        html_in_browser: cx.setting_bool(HTML_OPEN_IN_BROWSER, false),
        pdf_in_browser: cx.setting_bool(PDF_OPEN_IN_BROWSER, true),
        image_mode: cx.setting_string(IMAGE_OPEN_MODE, "imageViewer"),
        text_mode: cx.setting_string(TEXT_OPEN_MODE, "editor"),
        markdown_mode: cx.setting_string(MARKDOWN_OPEN_MODE, "preview"),
        patterns: EditorPatterns::with_user(&cx.setting_string(EDITOR_FILE_PATTERNS, BUILT_IN_EDITOR_PATTERNS)),
    }
}

#[derive(Default)]
pub struct FileTreePlugin {
    trees: HashMap<String, Tree>,
    /// Roots by last use, most recent last.
    recent: Vec<String>,
    /// Open folders of trees dropped from the cache.
    saved_expanded: HashMap<String, HashSet<String>>,
    /// Where each terminal tab's explorer browses.
    browse: HashMap<Option<Id>, BrowseState>,
    loads: Vec<Load>,
    last_refresh: Option<Instant>,
    git: Option<Poller<Option<GitStatusMap>>>,
    filter: FilterState,
    edit: Option<InlineEdit>,
    confirm_delete: Option<String>,
    trash: Option<(String, Task<Result<(), String>>)>,
    notice: Option<Notice>,
    selected: Option<String>,
    waker: Option<Waker>,
    /// When the shown folder was last checked to still exist.
    last_exists_check: Option<Instant>,
    /// The flattened rows, kept until the tree changes.
    rows: RowCache,
    /// Letters typed into the focused tree.
    type_ahead: nav::TypeAhead,
    /// A row to scroll into view next frame.
    scroll_to: Option<String>,
}

/// [`Tree::rows`] for one root, revision and hidden flag.
#[derive(Default)]
struct RowCache {
    key: Option<(String, u64, bool)>,
    rows: Arc<Vec<model::Row>>,
}

impl FileTreePlugin {
    /// The folder the panel shows for the focused terminal.
    pub fn root(&self, terminal: &TerminalContext) -> String {
        self.browse.get(&terminal.tab).map_or_else(|| terminal.cwd.clone(), |b| b.root(&terminal.cwd))
    }

    fn browse_state(&mut self, terminal: &TerminalContext) -> &mut BrowseState {
        self.browse.entry(terminal.tab).or_default()
    }

    /// The tree for `root`, made and cached on first use.
    fn tree(&mut self, root: &str) -> &mut Tree {
        self.recent.retain(|r| r != root);
        self.recent.push(root.to_string());
        while self.recent.len() > MAX_TREES {
            let old = self.recent.remove(0);
            if let Some(tree) = self.trees.remove(&old) {
                self.saved_expanded.insert(old, tree.expanded_paths());
            }
        }
        if !self.trees.contains_key(root) {
            let mut tree = Tree::new(root);
            if let Some(saved) = self.saved_expanded.remove(root) {
                tree.restore_expanded(saved);
            }
            self.trees.insert(root.to_string(), tree);
        }
        self.trees.get_mut(root).expect("tree inserted above")
    }

    /// Stores finished listings and the trash result.
    fn drain(&mut self) {
        let mut done = Vec::new();
        self.loads.retain_mut(|load| match load.task.take() {
            Some(listings) => {
                done.push((load.root.clone(), listings));
                false
            }
            None => true,
        });
        for (root, listings) in done {
            if let Some(tree) = self.trees.get_mut(&root) {
                for (dir, fetched) in listings {
                    match fetched {
                        fetch::Fetched::Unchanged => tree.cancel_loading(std::slice::from_ref(&dir)),
                        fetch::Fetched::Listed(entries, mtime) => {
                            tree.apply(&dir, entries);
                            tree.set_mtime(&dir, mtime);
                        }
                    }
                }
            }
        }
        if let Some((path, task)) = &mut self.trash {
            if let Some(result) = task.take() {
                if let Err(e) = result {
                    self.notice =
                        Some(Notice { text: format!("Could not delete {}: {e}", model::file_name(path)), error: true });
                }
                self.trash = None;
                self.refresh_all();
            }
        }
    }

    fn spawn_load(&mut self, root: &str, dirs: Vec<String>) {
        if dirs.is_empty() {
            return;
        }
        let tree = self.tree(root);
        let job_dirs: Vec<_> = dirs.iter().map(|d| (d.clone(), tree.mtime(d))).collect();
        let task = Task::spawn(self.waker.clone(), move || fetch::list_many(job_dirs));
        self.loads.push(Load { root: root.to_string(), dirs, task });
    }

    /// Starts listings the tree needs, and the periodic refresh.
    fn load(&mut self, root: &str, show_hidden: bool) {
        let needed = self.tree(root).take_needed(show_hidden);
        self.spawn_load(root, needed);
        let due = self.last_refresh.is_none_or(|t| t.elapsed() >= REFRESH_INTERVAL);
        let busy = self.loads.iter().any(|l| l.root == root);
        if due && !busy {
            self.last_refresh = Some(Instant::now());
            let dirs = self.tree(root).take_refresh(show_hidden);
            self.spawn_load(root, dirs);
        }
    }

    /// Rereads every open folder and the git status now.
    fn refresh_all(&mut self) {
        for load in self.loads.drain(..) {
            if let Some(tree) = self.trees.get_mut(&load.root) {
                tree.cancel_loading(&load.dirs);
            }
        }
        self.last_refresh = None;
        for tree in self.trees.values_mut() {
            tree.invalidate();
        }
        if let Some(git) = &mut self.git {
            git.refresh();
        }
        let query = std::mem::take(&mut self.filter.query);
        self.filter.clear();
        self.filter.query = query;
    }

    fn poll_git(&mut self, root: &str, enabled: bool) {
        if !enabled {
            self.git = None;
            return;
        }
        let git = self.git.get_or_insert_with(|| Poller::new(GIT_INTERVAL));
        git.poll(root, self.waker.clone(), |root| fetch::git_status(&root));
    }

    fn git_status(&self) -> Option<&GitStatusMap> {
        self.git.as_ref().and_then(|g| g.value()).and_then(Option::as_ref)
    }

    fn error(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice { text: text.into(), error: true });
    }

    /// Opens `path` by the open settings.
    pub fn open(&mut self, path: &str, cx: &mut PluginContext) {
        let settings = open_settings(cx);
        match open::decide(path, &settings, || files::looks_like_text(path)) {
            OpenAction::Tab(kind) => cx.host.open_tab(kind, path),
            OpenAction::Browser(url) => cx.host.open_tab(ContentType::Browser, &url),
            OpenAction::External => cx.host.open_external(path),
            OpenAction::TerminalEditor => terminal_editor(path, cx),
            OpenAction::Kitty => {
                if process::exists("kitten") {
                    cx.host.exec(&format!("kitten icat {}", shell_quote(path)));
                } else {
                    cx.host.open_tab(ContentType::ImageViewer, path);
                }
            }
        }
    }

    /// Carries out one panel action.
    pub fn apply(&mut self, action: Action, cx: &mut PluginContext) {
        let terminal = cx.terminal;
        let cwd = terminal.cwd.clone();
        let root = self.root(terminal);
        let terminal_navigation = cx.setting_string(NAVIGATION_MODE, "browse") == "terminal";
        match action {
            Action::Select(path) => self.selected = Some(path),
            Action::Toggle(path) => self.tree(&root).toggle(&path),
            Action::Expand(path) => self.tree(&root).expand(&path),
            Action::Collapse(path) => self.tree(&root).collapse(&path),
            Action::QuickLook(path) => {
                if !fetch::quick_look(&path) {
                    self.open(&path, cx);
                }
            }
            Action::Open(path) => {
                self.selected = Some(path.clone());
                self.open(&path, cx);
            }
            Action::OpenExternal(path) => cx.host.open_external(&path),
            Action::OpenInBrowser(path) => cx.host.open_tab(ContentType::Browser, &open::file_url(&path)),
            Action::Activate(path) if terminal_navigation => cx.host.cd(&path),
            Action::Activate(path) | Action::Browse(path) => {
                self.browse_state(terminal).browse(&path, &cwd);
                self.edit = None;
            }
            Action::Cd(path) => cx.host.cd(&path),
            Action::NewTerminalTab(dir) => cx.host.new_tab(Some(&dir), None),
            Action::CollapseBelow(path) => self.tree(&root).collapse_below(&path),
            Action::PastePath(path) => cx.host.paste_path(&path),
            Action::Cat(path) => cx.host.exec(&format!("cat {}", shell_quote(&path))),
            Action::Reveal(path) => cx.host.reveal(&path),
            Action::CopyPath(path) => cx.host.copy(&path),
            Action::CopyRelativePath(path) => {
                let rel = model::relative_path(&path, &root).filter(|r| !r.is_empty()).unwrap_or(&path);
                cx.host.copy(rel);
            }
            Action::StartCreate { dir, folder } => {
                if dir != root {
                    self.tree(&root).expand(&dir);
                }
                let kind = if folder { EditKind::NewFolder } else { EditKind::NewFile };
                self.edit = Some(InlineEdit { kind, dir, path: None, text: String::new(), focused: false });
            }
            Action::StartRename(path) => {
                let text = model::file_name(&path).to_string();
                let dir = model::parent(&path);
                self.edit = Some(InlineEdit { kind: EditKind::Rename, dir, path: Some(path), text, focused: false });
            }
            Action::CommitEdit => self.commit_edit(&root),
            Action::CancelEdit => self.edit = None,
            Action::Duplicate(path) => match fetch::duplicate(&path) {
                Ok(copy) => {
                    self.selected = Some(copy);
                    self.refresh_all();
                }
                Err(e) => self.error(format!("Could not duplicate: {e}")),
            },
            Action::AskDelete(path) => self.confirm_delete = Some(path),
            Action::CancelDelete => self.confirm_delete = None,
            Action::ConfirmDelete => {
                if let Some(path) = self.confirm_delete.take() {
                    let job = path.clone();
                    let task = Task::spawn(self.waker.clone(), move || fetch::trash(&job));
                    self.trash = Some((path, task));
                }
            }
            Action::Back => self.browse_state(terminal).go_back(&cwd),
            Action::Forward => self.browse_state(terminal).go_forward(&cwd),
            Action::Up => {
                let up = model::parent(&root);
                if up != root {
                    if terminal_navigation {
                        cx.host.cd(&up);
                    } else {
                        self.browse_state(terminal).browse(&up, &cwd);
                    }
                }
            }
            Action::Attach => self.browse_state(terminal).attach(&cwd),
            Action::CdRoot => {
                cx.host.cd(&root);
                self.browse_state(terminal).attach(&root);
            }
            Action::Refresh => self.refresh_all(),
            Action::CollapseAll => self.tree(&root).collapse_all(),
            Action::ToggleHidden => {
                let show = cx.setting_bool(SHOW_HIDDEN, false);
                cx.set_setting(SHOW_HIDDEN, !show);
            }
            Action::FilterPick { rel, is_dir } => {
                let path = model::join(&root, &rel);
                self.filter.clear();
                let tree = self.tree(&root);
                tree.reveal(&path);
                if is_dir {
                    tree.expand(&path);
                } else {
                    self.open(&path, cx);
                }
                self.selected = Some(path);
            }
            Action::ClearFilter => self.filter.clear(),
            Action::DismissNotice => self.notice = None,
        }
    }

    fn commit_edit(&mut self, root: &str) {
        let Some(edit) = self.edit.take() else { return };
        let result = match edit.kind {
            EditKind::Rename => {
                let Some(path) = edit.path.as_deref() else { return };
                if edit.text.trim() == model::file_name(path) {
                    return;
                }
                fetch::rename(path, &edit.text).inspect(|new| self.tree(root).renamed(path, new))
            }
            EditKind::NewFile | EditKind::NewFolder => match model::name_target(&edit.text, true) {
                None if edit.text.trim().is_empty() => return,
                None => Err("Invalid name".to_string()),
                Some(target) => fetch::create_item(&edit.dir, &target, edit.kind == EditKind::NewFolder),
            },
        };
        match result {
            Ok(path) => {
                self.tree(root).reveal(&path);
                self.selected = Some(path);
                self.notice = None;
                self.refresh_all();
            }
            Err(e) => {
                self.error(e);
                // Keep the field so the name can be fixed.
                self.edit = Some(InlineEdit { focused: false, ..edit });
            }
        }
    }

    fn header_title(&self, cx: &PluginContext) -> Option<String> {
        let mut parts = vec!["Files".to_string()];
        if cx.setting_bool(SHOW_PATH, true) && !cx.terminal.cwd.is_empty() && !cx.terminal.is_remote() {
            let root = self.root(cx.terminal);
            parts.push(model::display_path(&root, &cx.terminal.cwd, &fetch::home_dir()));
        }
        if cx.setting_bool(SHOW_PROCESS, true) && !cx.terminal.process.is_empty() {
            parts.push(cx.terminal.process.clone());
        }
        (parts.len() > 1).then(|| parts.join(" \u{00B7} "))
    }
}

/// Opens `path` in the configured terminal editor in a new tab, or in
/// `$EDITOR` through the host.
fn terminal_editor(path: &str, cx: &mut PluginContext) {
    let command = cx.host.app_setting(FILE_EDITOR_COMMAND).and_then(|v| v.as_str().map(str::trim).map(String::from));
    match command.filter(|c| !c.is_empty()) {
        Some(command) => {
            let dir = model::parent(path);
            cx.host.new_tab(Some(&dir), Some(&format!("{command} {}", shell_quote(path))));
        }
        None => cx.host.open_in_editor(path),
    }
}

impl Plugin for FileTreePlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Files", "folder")
            .description("Browse and open the files of the terminal's folder")
            .order(10)
            .settings(SETTINGS)
    }

    fn is_available(&self, terminal: &TerminalContext) -> bool {
        !terminal.is_remote()
    }

    fn deactivate(&mut self) {
        *self = Self::default();
    }

    fn on_event(&mut self, event: &PluginEvent, _cx: &mut PluginContext) {
        match event {
            PluginEvent::TerminalClosed { tab } => {
                self.browse.remove(&Some(*tab));
            }
            PluginEvent::SettingChanged { plugin: Some(plugin), key } if plugin == ID && key == SHOW_HIDDEN => {
                let query = std::mem::take(&mut self.filter.query);
                self.filter.clear();
                self.filter.query = query;
            }
            _ => {}
        }
    }

    fn update(&mut self, cx: &mut PluginContext) {
        self.drain();
        let terminal = cx.terminal;
        if terminal.is_remote() || terminal.cwd.is_empty() {
            return;
        }
        let follow = cx.setting_bool(FOLLOW_TERMINAL, true);
        // Whether a detached folder still exists is checked once a refresh
        // interval, not every frame.
        let check = self.last_exists_check.is_none_or(|t| t.elapsed() >= REFRESH_INTERVAL);
        if check {
            self.last_exists_check = Some(Instant::now());
        }
        let changed = self.browse_state(terminal).reconcile(&terminal.cwd, follow, |p| !check || fetch::is_dir(p));
        if changed {
            self.edit = None;
            self.filter.clear();
        }
    }

    /// Draws the pinned header and navigation bar.
    fn sidebar_header(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        let settings = ViewSettings::read(cx);
        for action in self.draw_header(ui, cx, &settings) {
            self.apply(action, cx);
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        self.waker = Some(boo_plugin::poll::waker(ui.ctx()));
        let settings = ViewSettings::read(cx);
        let terminal = cx.terminal;
        if !terminal.is_remote() && !terminal.cwd.is_empty() {
            let root = self.root(terminal);
            self.load(&root, settings.show_hidden);
            self.poll_git(&root, settings.git_decorations);
            self.filter.step(&root, settings.show_hidden, self.waker.clone());
        }
        let actions = self.draw(ui, cx, &settings);
        for action in actions {
            self.apply(action, cx);
        }
    }

    fn sidebar_title(&self, cx: &PluginContext) -> Option<String> {
        self.header_title(cx)
    }

    fn commands(&self) -> Vec<Command> {
        vec![
            Command::new(UP, "Files: Go to Parent Folder"),
            Command::new(BACK, "Files: Back"),
            Command::new(FORWARD, "Files: Forward"),
            Command::new(TOGGLE_HIDDEN, "Files: Toggle Hidden Files"),
            Command::new(REFRESH, "Files: Refresh"),
            Command::new(COLLAPSE_ALL, "Files: Collapse All Folders"),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        let action = match id {
            UP => Action::Up,
            BACK => Action::Back,
            FORWARD => Action::Forward,
            TOGGLE_HIDDEN => Action::ToggleHidden,
            REFRESH => Action::Refresh,
            COLLAPSE_ALL => Action::CollapseAll,
            _ => return false,
        };
        self.apply(action, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::Value;
    use boo_plugin::{RecordingHost, Theme};

    fn run(plugin: &mut FileTreePlugin, terminal: &TerminalContext, host: &mut RecordingHost, actions: Vec<Action>) {
        let theme = Theme::default();
        let mut cx = PluginContext::new(ID, terminal, &theme, host);
        for action in actions {
            plugin.apply(action, &mut cx);
        }
    }

    fn set(host: &mut RecordingHost, key: &str, value: impl Into<Value>) {
        host.plugin_settings.insert((ID.into(), key.into()), value.into());
    }

    #[test]
    fn manifest_keeps_swift_ids_and_defaults() {
        let m = FileTreePlugin::default().manifest();
        assert_eq!(m.id, ID);
        let field = |key: &str| SETTINGS.iter().find(|f| f.key == key).unwrap().default_value();
        assert_eq!(field(HTML_OPEN_IN_BROWSER), Value::Bool(false));
        assert_eq!(field(PDF_OPEN_IN_BROWSER), Value::Bool(true));
        assert_eq!(field(IMAGE_OPEN_MODE), Value::from("imageViewer"));
        assert_eq!(field(TEXT_OPEN_MODE), Value::from("editor"));
        assert_eq!(field(MARKDOWN_OPEN_MODE), Value::from("preview"));
        assert_eq!(field(NAVIGATION_MODE), Value::from("browse"));
        assert_eq!(field(SHOW_HIDDEN), Value::Bool(false));
        assert_eq!(SETTINGS.len(), 17);
    }

    #[test]
    fn hidden_in_remote_sessions() {
        let plugin = FileTreePlugin::default();
        let mut remote = TerminalContext::local("/r");
        assert!(plugin.is_available(&remote));
        remote.remote = Some(boo_core::remote::RemoteSessionType::Mosh { host: "h".into() });
        assert!(!plugin.is_available(&remote));
    }

    #[test]
    fn opens_files_by_policy() {
        let mut plugin = FileTreePlugin::default();
        let terminal = TerminalContext::local("/r");
        let mut host = RecordingHost::default();
        run(
            &mut plugin,
            &terminal,
            &mut host,
            vec![
                Action::Open("/r/a.pdf".into()),
                Action::Open("/r/a.png".into()),
                Action::Open("/r/a.rs".into()),
                Action::Open("/r/a.md".into()),
                Action::OpenInBrowser("/r/a.html".into()),
            ],
        );
        assert_eq!(
            host.calls,
            [
                "open_tab pdfViewer /r/a.pdf",
                "open_tab imageViewer /r/a.png",
                "open_tab editor /r/a.rs",
                "open_tab markdownPreview /r/a.md",
                "open_tab browser file:///r/a.html",
            ]
        );
    }

    #[test]
    fn terminal_editor_uses_the_configured_command() {
        let mut plugin = FileTreePlugin::default();
        let terminal = TerminalContext::local("/r");
        let mut host = RecordingHost::default();
        set(&mut host, TEXT_OPEN_MODE, "terminalEditor");
        run(&mut plugin, &terminal, &mut host, vec![Action::Open("/r/a.rs".into())]);
        assert_eq!(host.calls, ["open_in_editor /r/a.rs"]);
        host.calls.clear();
        host.app_settings.insert(FILE_EDITOR_COMMAND.into(), "nvim".into());
        run(&mut plugin, &terminal, &mut host, vec![Action::Open("/r/my file.rs".into())]);
        assert_eq!(host.calls.len(), 1);
        assert!(host.calls[0].starts_with("control new_tab"), "{}", host.calls[0]);
        assert!(host.calls[0].contains("nvim '/r/my file.rs'"), "{}", host.calls[0]);
    }

    #[test]
    fn terminal_actions() {
        let mut plugin = FileTreePlugin::default();
        let terminal = TerminalContext::local("/r");
        let mut host = RecordingHost::default();
        run(
            &mut plugin,
            &terminal,
            &mut host,
            vec![
                Action::Cd("/r/src".into()),
                Action::Cat("/r/a b.txt".into()),
                Action::CopyRelativePath("/r/src/x.rs".into()),
                Action::CopyPath("/r/src/x.rs".into()),
                Action::Reveal("/r/src".into()),
            ],
        );
        let sends = host.calls_to("control send_text");
        assert!(sends[0].contains("cd /r/src\\r"), "{}", sends[0]);
        assert!(sends[1].contains("cat 'a b.txt'") || sends[1].contains("cat '/r/a b.txt'"), "{}", sends[1]);
        assert_eq!(host.calls_to("copy"), ["copy src/x.rs", "copy /r/src/x.rs"]);
        assert_eq!(host.calls_to("reveal"), ["reveal /r/src"]);
    }

    #[test]
    fn browsing_and_navigation_mode() {
        let mut plugin = FileTreePlugin::default();
        let terminal = TerminalContext::local("/r");
        let mut host = RecordingHost::default();
        run(&mut plugin, &terminal, &mut host, vec![Action::Activate("/r/src".into())]);
        assert_eq!(plugin.root(&terminal), "/r/src");
        run(&mut plugin, &terminal, &mut host, vec![Action::Up]);
        assert_eq!(plugin.root(&terminal), "/r");
        run(&mut plugin, &terminal, &mut host, vec![Action::Back]);
        assert_eq!(plugin.root(&terminal), "/r/src");
        run(&mut plugin, &terminal, &mut host, vec![Action::Attach]);
        assert_eq!(plugin.root(&terminal), "/r");
        assert!(host.calls.is_empty());

        set(&mut host, NAVIGATION_MODE, "terminal");
        run(&mut plugin, &terminal, &mut host, vec![Action::Activate("/r/src".into()), Action::Up]);
        assert_eq!(plugin.root(&terminal), "/r");
        let sends = host.calls_to("control send_text");
        assert!(sends[0].contains("cd /r/src") && sends[1].contains("cd /\\r"), "{sends:?}");
    }

    #[test]
    fn commands_toggle_hidden_files() {
        let mut plugin = FileTreePlugin::default();
        let terminal = TerminalContext::local("/r");
        let theme = Theme::default();
        let mut host = RecordingHost::default();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(plugin.run_command(TOGGLE_HIDDEN, &mut cx));
        assert!(cx.setting_bool(SHOW_HIDDEN, false));
        assert!(plugin.run_command(TOGGLE_HIDDEN, &mut cx));
        assert!(!cx.setting_bool(SHOW_HIDDEN, true));
        assert!(!plugin.run_command("other.command", &mut cx));
        assert!(plugin.commands().iter().all(|c| c.id.starts_with("file-tree-local.")));
    }

    #[test]
    fn creates_and_renames_inline() {
        let dir = fetch::tests::temp_dir("plugin");
        let mut plugin = FileTreePlugin::default();
        let terminal = TerminalContext::local(dir.clone());
        let mut host = RecordingHost::default();
        run(&mut plugin, &terminal, &mut host, vec![Action::StartCreate { dir: dir.clone(), folder: false }]);
        plugin.edit.as_mut().unwrap().text = "sub/new.txt".into();
        run(&mut plugin, &terminal, &mut host, vec![Action::CommitEdit]);
        let created = format!("{dir}/sub/new.txt");
        assert!(std::path::Path::new(&created).is_file());
        assert_eq!(plugin.selected.as_deref(), Some(created.as_str()));
        assert!(plugin.trees[&dir].is_expanded(&format!("{dir}/sub")));

        run(&mut plugin, &terminal, &mut host, vec![Action::StartRename(created.clone())]);
        assert_eq!(plugin.edit.as_ref().unwrap().text, "new.txt");
        plugin.edit.as_mut().unwrap().text = "a/b".into();
        run(&mut plugin, &terminal, &mut host, vec![Action::CommitEdit]);
        assert!(plugin.notice.as_ref().is_some_and(|n| n.error));
        assert!(plugin.edit.is_some(), "a bad name keeps the field open");
        plugin.edit.as_mut().unwrap().text = "renamed.txt".into();
        run(&mut plugin, &terminal, &mut host, vec![Action::CommitEdit]);
        assert!(std::path::Path::new(&format!("{dir}/sub/renamed.txt")).is_file());
        assert!(plugin.edit.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn delete_asks_first() {
        let mut plugin = FileTreePlugin::default();
        let terminal = TerminalContext::local("/r");
        let mut host = RecordingHost::default();
        run(&mut plugin, &terminal, &mut host, vec![Action::AskDelete("/r/x".into()), Action::CancelDelete]);
        assert!(plugin.confirm_delete.is_none() && plugin.trash.is_none());
    }

    #[test]
    fn filter_pick_reveals_and_opens() {
        let mut plugin = FileTreePlugin::default();
        let terminal = TerminalContext::local("/r");
        let mut host = RecordingHost::default();
        plugin.filter.query = "x".into();
        run(&mut plugin, &terminal, &mut host, vec![Action::FilterPick { rel: "a/b/x.rs".into(), is_dir: false }]);
        assert!(plugin.filter.query.is_empty());
        assert!(plugin.trees["/r"].is_expanded("/r/a/b"));
        assert_eq!(host.calls, ["open_tab editor /r/a/b/x.rs"]);
    }

    #[test]
    fn caches_a_bounded_number_of_trees() {
        let mut plugin = FileTreePlugin::default();
        plugin.tree("/first").expand("/first/a");
        for i in 0..MAX_TREES {
            plugin.tree(&format!("/other{i}"));
        }
        assert!(!plugin.trees.contains_key("/first"));
        assert!(plugin.tree("/first").is_expanded("/first/a"), "open folders survive eviction");
        assert!(plugin.trees.len() <= MAX_TREES);
    }

    #[test]
    fn header_shows_path_and_process() {
        let plugin = FileTreePlugin::default();
        let mut terminal = TerminalContext::local("/r/proj");
        terminal.process = "vim".into();
        let theme = Theme::default();
        let mut host = RecordingHost::default();
        let cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert_eq!(plugin.sidebar_title(&cx).as_deref(), Some("Files \u{00B7} proj \u{00B7} vim"));
    }
}
