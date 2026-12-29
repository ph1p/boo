//! A file explorer for the terminal's remote session: lists the remote
//! folder over the session's own channel (an ssh ControlMaster socket,
//! `docker exec`, `kubectl exec`...), opens, downloads and uploads files
//! through a local temp copy, and drives the terminal (`cd`, paste path).
//! Every remote call runs off the UI thread with a timeout; [`model`] is the
//! pure part, [`transport`] and [`transfer`] the blocking fetch layer, [`view`] the widgets.

mod jobs;
#[cfg(unix)]
mod master;
mod model;
mod transfer;
mod transport;
mod view;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use boo_core::remote::RemoteSessionType;
use boo_plugin::menu::ActionMenu;
use boo_plugin::poll::{self, Waker};
use boo_plugin::style::Icon;
use boo_plugin::{
    dnd, egui, ui, Command, Confirm, Id, Manifest, Plugin, PluginContext, PluginEvent, Registry, SettingField, Task,
    TerminalContext,
};

use model::{BrowseState, Entry, RetryPolicy};
use view::{Intent, Prompt, PromptKind, Toast, TreeView};

pub const ID: &str = "file-tree-remote";
/// The explorer shares its settings with the local file tree, like Swift.
const SETTINGS: &str = "file-tree-local";
const REFRESH: &str = "file-tree-remote.refresh";
/// Yes in the dialog the plugin asked last; not offered in the palette.
const CONFIRMED: &str = "file-tree-remote.confirmed";
/// Its own settings; the rest it reads from the local file tree.
const OWN_SETTINGS: &[SettingField] =
    &[SettingField::bool(boo_core::remote::DETECT_SETTING, "Detect remote sessions", true)
        .with_help("Off: ssh, mosh and container tabs stay local, and Boo opens no SSH connections for this panel.")];
/// Folder trees kept for quick switching between hosts and folders.
const MAX_CACHED_ROOTS: usize = 5;
const TOAST_SECONDS: u64 = 4;

pub fn register(registry: &mut Registry) {
    registry.add_plugin(RemoteExplorer::default());
    registry.on_exit(close_connections);
}

/// Closes the SSH connections the explorer opened, when the app quits.
fn close_connections() {
    #[cfg(unix)]
    master::close_all();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Connecting,
    Ready,
    Failed,
}

/// One remote folder's listings, keyed `target:root`.
struct Tree {
    session: RemoteSessionType,
    status: Status,
    /// When it started connecting (created, or Retry).
    since: Instant,
    listings: HashMap<String, Option<Vec<Entry>>>,
    expanded: BTreeSet<String>,
    /// Folders being listed on their own (expanded on demand).
    pending: HashSet<String>,
    /// A full refresh is in flight.
    loading: bool,
    /// Wants a full refresh on the next frame.
    stale: bool,
    used: u64,
}

impl Tree {
    fn new(session: RemoteSessionType) -> Self {
        Self {
            session,
            status: Status::Connecting,
            since: Instant::now(),
            listings: HashMap::new(),
            expanded: BTreeSet::new(),
            pending: HashSet::new(),
            loading: false,
            stale: true,
            used: 0,
        }
    }
}

/// A background job's result.
enum Outcome {
    Home { target: String, home: Option<String> },
    Listed { key: String, dirs: Vec<String>, output: Option<String>, full: bool },
    Op { place: Place, label: &'static str, output: Option<String>, then: Then },
    Fetched { result: Result<String, String>, external: bool },
    Downloaded(Result<Vec<String>, String>),
    Existing { place: Place, sources: Vec<String>, dest: String, output: Option<String> },
    Uploaded { key: String, label: String, dest: String, result: Result<(), String> },
}

/// The tree and connection a job works for.
#[derive(Clone)]
struct Place {
    key: String,
    session: RemoteSessionType,
}

/// What follows a file operation that worked.
enum Then {
    Nothing,
    /// Select the copy of this item.
    SelectCopyOf(String),
    /// The item is at a new path now. When the name was taken, ask to replace.
    Moved {
        from: String,
        to: String,
    },
}

/// What the open dialog's yes does.
enum Pending {
    Delete { place: Place, path: String },
    Upload { place: Place, sources: Vec<String>, dest: String },
    Replace { place: Place, from: String, to: String },
}

/// The focused terminal's remote folder, as of this frame.
struct Here {
    tab: Option<Id>,
    session: RemoteSessionType,
    target: String,
    cwd: String,
    root: String,
    key: String,
}

impl Here {
    fn place(&self) -> Place {
        Place { key: self.key.clone(), session: self.session.clone() }
    }
}

#[derive(Default)]
pub struct RemoteExplorer {
    browse: HashMap<Option<Id>, BrowseState>,
    /// The remote home per target, once `echo ~` answered.
    homes: HashMap<String, String>,
    home_pending: HashSet<String>,
    trees: HashMap<String, Tree>,
    /// The tree key each tab showed last frame.
    shown: HashMap<Option<Id>, String>,
    clock: u64,
    jobs: Vec<Task<Outcome>>,
    waker: Option<Waker>,
    toast: Option<Toast>,
    prompt: Option<Prompt>,
    pending: Option<Pending>,
    selected: Option<String>,
}

fn setting_str(cx: &PluginContext, key: &str, default: &str) -> String {
    cx.host.plugin_setting(SETTINGS, key).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| default.into())
}

fn setting_bool(cx: &PluginContext, key: &str, default: bool) -> bool {
    cx.host.plugin_setting(SETTINGS, key).and_then(|v| v.as_bool()).unwrap_or(default)
}

/// The terminal editor: `fileEditorCommand`, else `$EDITOR`, else vi.
fn editor_command(cx: &PluginContext) -> String {
    cx.host
        .app_setting("fileEditorCommand")
        .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "${EDITOR:-vi}".into())
}

fn temp_dir() -> String {
    std::env::temp_dir().to_string_lossy().trim_end_matches('/').to_string()
}

fn downloads_dir() -> String {
    let home = std::env::var("HOME").unwrap_or_else(|_| temp_dir());
    format!("{home}/Downloads")
}

fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        one.to_string()
    } else {
        many.replace("{n}", &count.to_string())
    }
}

impl RemoteExplorer {
    fn here(&mut self, terminal: &TerminalContext, follow: bool) -> Option<Here> {
        let session = terminal.remote.clone()?;
        let target = session.ssh_connection_target().to_string();
        let home = self.homes.get(&target).map(String::as_str);
        let resolve = |p: &str| model::resolve_tilde(p, home).unwrap_or_else(|| p.to_string());
        let cwd = resolve(&model::remote_root_path(terminal.remote_cwd.as_deref().unwrap_or_default()));
        let browse = self.browse.entry(terminal.tab).or_default();
        browse.reconcile(&cwd, follow);
        let root = resolve(&browse.root(&cwd));
        let key = model::cache_key(&target, &root);
        Some(Here { tab: terminal.tab, session, target, cwd, root, key })
    }

    /// Where the header's New file/New folder create: the selected folder,
    /// the selected file's folder, else the root.
    fn create_dir(&self, here: &Here) -> String {
        match self.selected.as_deref().and_then(|path| self.entry(&here.key, path)) {
            Some(entry) if entry.is_dir => entry.path.clone(),
            Some(entry) => model::parent(&entry.path),
            None => here.root.clone(),
        }
    }

    /// The listed item at `path`.
    fn entry(&self, key: &str, path: &str) -> Option<&Entry> {
        let entries = self.trees.get(key)?.listings.get(&model::parent(path))?.as_ref()?;
        entries.iter().find(|e| e.path == path)
    }

    fn browse_state(&mut self, here: &Here) -> &mut BrowseState {
        self.browse.entry(here.tab).or_default()
    }

    /// Makes sure `here`'s tree exists and is fresh, and that the home is on
    /// its way.
    fn ensure(&mut self, here: &Here) {
        if !self.homes.contains_key(&here.target) && self.home_pending.insert(here.target.clone()) {
            let (session, target) = (here.session.clone(), here.target.clone());
            self.spawn(move || {
                let home = transport::run(&session, model::HOME_SCRIPT, transport::COMMAND_TIMEOUT)
                    .and_then(|out| model::parse_home(&out));
                Outcome::Home { target, home }
            });
        }
        self.clock += 1;
        let clock = self.clock;
        let session = here.session.clone();
        let tree = self.trees.entry(here.key.clone()).or_insert_with(|| Tree::new(session.clone()));
        tree.used = clock;
        tree.session = session;
        if self.shown.insert(here.tab, here.key.clone()).is_some_and(|last| last != here.key) {
            tree.stale = true;
        }
        if tree.stale && !tree.loading {
            self.refresh(&here.key, &here.root);
        }
        self.evict(&here.key);
    }

    fn evict(&mut self, keep: &str) {
        while self.trees.len() > MAX_CACHED_ROOTS {
            let Some(oldest) = self
                .trees
                .iter()
                .filter(|(k, _)| k.as_str() != keep)
                .min_by_key(|(_, t)| t.used)
                .map(|(k, _)| k.clone())
            else {
                return;
            };
            self.trees.remove(&oldest);
        }
    }

    fn apply(&mut self, intent: Intent, here: &Here, cx: &mut PluginContext) {
        match intent {
            Intent::Select(path) => self.selected = Some(path),
            Intent::Deselect => self.selected = None,
            Intent::Toggle(path) => {
                let Some(tree) = self.trees.get_mut(&here.key) else { return };
                if !tree.expanded.remove(&path) {
                    tree.expanded.insert(path.clone());
                    if !tree.listings.contains_key(&path) {
                        self.list_folder(&here.key, &path);
                    }
                }
            }
            Intent::Open(path) => self.open(here, &path, false, cx),
            Intent::OpenExternal(path) => self.open(here, &path, true, cx),
            Intent::Navigate(path) => {
                if setting_str(cx, "navigationMode", "browse") == "terminal" {
                    self.cd(&path, cx);
                } else {
                    self.browse_state(here).browse(&path, &here.cwd);
                }
            }
            Intent::Browse(path) => self.browse_state(here).browse(&path, &here.cwd),
            Intent::Cd(path) => self.cd(&path, cx),
            Intent::Copy(path) => cx.host.copy(&path),
            Intent::PastePath(path) => cx.host.paste_path(&path),
            Intent::Reference(path) => cx.host.send_text(&format!("@{path} ")),
            Intent::Download(path) => self.download(here, vec![path]),
            Intent::Upload { sources, dest } => self.start_upload(here, sources, dest),
            Intent::PasteFiles(dest) => {
                let sources = cx.host.clipboard_files();
                if sources.is_empty() {
                    self.show_toast("No copied files to paste", false);
                } else {
                    self.start_upload(here, sources, dest);
                }
            }
            Intent::Move { path, dest } => {
                let to = model::child_path(&dest, &model::last_component(&path));
                let script = model::move_script(&path, &to);
                self.operation(here.place(), "Move", script, Then::Moved { from: path, to });
            }
            Intent::StartRename(path) => {
                let name = model::last_component(&path);
                self.prompt = Some(Prompt::new(PromptKind::Rename { path }, name));
            }
            Intent::StartCreate { parent, dir } => {
                self.prompt = Some(Prompt::new(PromptKind::Create { parent, dir }, ""));
            }
            Intent::AskDelete(path) => self.ask_delete(here, path, cx),
            Intent::Duplicate(path) => {
                let script = model::duplicate_script(&path);
                self.operation(here.place(), "Duplicate", script, Then::SelectCopyOf(path));
            }
            Intent::SubmitPrompt => self.submit(here),
            Intent::CancelPrompt => self.prompt = None,
            Intent::Refresh => self.mark_stale(&here.key),
            Intent::CollapseAll => {
                if let Some(tree) = self.trees.get_mut(&here.key) {
                    tree.expanded.clear();
                }
            }
            Intent::Up => {
                let up = model::parent(&here.root);
                if up != here.root {
                    self.browse_state(here).browse(&up, &here.cwd);
                }
            }
            Intent::Back => self.browse_state(here).go_back(&here.cwd),
            Intent::Forward => self.browse_state(here).go_forward(&here.cwd),
            Intent::Attach => self.browse_state(here).attach(&here.cwd),
            Intent::Retry => {
                if let Some(tree) = self.trees.get_mut(&here.key) {
                    tree.status = Status::Connecting;
                    tree.since = Instant::now();
                    tree.stale = true;
                }
            }
            Intent::Reveal(paths) => {
                for path in paths {
                    cx.host.reveal(&path);
                }
            }
            Intent::DismissToast => self.toast = None,
        }
    }

    fn ask_delete(&mut self, here: &Here, path: String, cx: &mut PluginContext) {
        let folder = self.entry(&here.key, &path).is_some_and(|e| e.is_dir);
        let host = here.session.display_name();
        cx.host.confirm(Confirm::delete(&model::last_component(&path), folder, Some(host), CONFIRMED));
        self.pending = Some(Pending::Delete { place: here.place(), path });
    }

    /// Yes in the dialog the plugin asked last.
    fn confirmed(&mut self) {
        match self.pending.take() {
            Some(Pending::Delete { place, path }) => {
                if self.selected.as_deref() == Some(path.as_str()) {
                    self.selected = None;
                }
                self.operation(place, "Delete", model::delete_script(&[path]), Then::Nothing);
            }
            Some(Pending::Upload { place, sources, dest }) => self.upload(place, sources, dest),
            Some(Pending::Replace { place, from, to }) => {
                let script = model::replace_script(&from, &to);
                self.operation(place, "Move", script, Then::Moved { from, to });
            }
            None => {}
        }
    }

    /// Terminal editor for text with `terminalEditor`, else a local copy.
    fn open(&mut self, here: &Here, path: &str, external: bool, cx: &mut PluginContext) {
        let mode = setting_str(cx, "textOpenMode", "editor");
        if !external && mode == "terminalEditor" && model::is_editor_file(&model::last_component(path)) {
            let editor = editor_command(cx);
            cx.host.send_text(&format!(" {editor} {}\r", model::shell_esc_path(path)));
            return;
        }
        self.fetch(here, path, external || mode == "external");
    }

    /// The leading space keeps the command out of shell history.
    fn cd(&mut self, path: &str, cx: &mut PluginContext) {
        cx.host.send_text(&format!(" cd {}\r", model::shell_esc_path(path)));
    }

    fn submit(&mut self, here: &Here) {
        let Some(prompt) = self.prompt.take() else { return };
        match prompt.kind {
            PromptKind::Rename { path } => {
                let Some(name) = model::clean_name(&prompt.text, false) else {
                    self.show_toast("Invalid name", true);
                    return;
                };
                if name != model::last_component(&path) {
                    let to = model::child_path(&model::parent(&path), &name);
                    self.operation(here.place(), "Rename", model::move_script(&path, &to), Then::Nothing);
                }
            }
            PromptKind::Create { parent, dir } => {
                let is_dir = dir || prompt.text.trim().ends_with('/');
                let Some(relative) = model::clean_name(&prompt.text, true) else {
                    self.show_toast("Invalid name", true);
                    return;
                };
                if let Some(tree) = self.trees.get_mut(&here.key) {
                    if parent != here.root {
                        tree.expanded.insert(parent.clone());
                    }
                }
                let label = if is_dir { "New Folder" } else { "New File" };
                self.operation(here.place(), label, model::create_script(&parent, &relative, is_dir), Then::Nothing);
            }
        }
    }

    /// Draws the pinned header and, once the listing is ready, the navigation bar.
    fn draw_header(&self, ui: &mut egui::Ui, here: &Here, cx: &PluginContext, out: &mut Vec<Intent>) {
        let theme = cx.theme;
        ui::Header::new("Remote Files").context(&here.target, None).show(ui, theme, |bar| {
            if bar.button(Icon::RefreshCw, "Refresh").clicked() {
                out.push(Intent::Refresh);
            }
            if bar.button(Icon::Minimize, "Collapse all folders").clicked() {
                out.push(Intent::CollapseAll);
            }
            if bar.button(Icon::FolderPlus, "New folder").clicked() {
                out.push(Intent::StartCreate { parent: self.create_dir(here), dir: true });
            }
            if bar.button(Icon::FilePlus, "New file").clicked() {
                out.push(Intent::StartCreate { parent: self.create_dir(here), dir: false });
            }
        });
        let Some(tree) = self.trees.get(&here.key) else { return };
        let listed = tree.listings.contains_key(&here.root);
        if (tree.status == Status::Failed || tree.status == Status::Connecting) && !listed {
            return;
        }
        if setting_bool(cx, "showNavigationBar", true) {
            let browse = self.browse.get(&here.tab).cloned().unwrap_or_default();
            let label = model::display_path(&here.root, &here.cwd, self.homes.get(&here.target).map(String::as_str));
            let nav = view::Nav {
                label: &label,
                root: &here.root,
                can_back: browse.can_go_back(),
                can_forward: browse.can_go_forward(),
                detached: browse.is_detached(),
            };
            view::nav_bar(ui, theme, &nav, out);
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui, here: &Here, cx: &PluginContext, out: &mut Vec<Intent>) {
        let theme = cx.theme;
        if let Some(toast) = &self.toast {
            view::toast(ui, theme, toast, out);
        }
        if let Some(prompt) = &mut self.prompt {
            view::prompt(ui, theme, prompt, out);
        }
        let Some(tree) = self.trees.get(&here.key) else { return };
        if tree.status == Status::Failed && !tree.listings.contains_key(&here.root) {
            view::failed(ui, theme, &here.session, out);
            return;
        }
        if tree.status == Status::Connecting && !tree.listings.contains_key(&here.root) {
            view::connecting(ui, theme, &here.session, tree.since.elapsed());
            return;
        }
        let tree_view = TreeView {
            listings: &tree.listings,
            expanded: &tree.expanded,
            pending: &tree.pending,
            show_hidden: setting_bool(cx, "showHiddenFiles", false),
            selected: self.selected.as_deref(),
            target: &here.target,
        };
        let top = ui.min_rect().top();
        let before = out.len();
        let placed = view::tree(ui, theme, &tree_view, &here.root, out);
        // Space under the rows, so a drop there lands in the root. It fills
        // what is left of the viewport only, so a long tree does not scroll
        // on into blank space.
        let height = (ui.clip_rect().bottom() - ui.cursor().top()).max(24.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
        // The space holds the keyboard focus for the whole tree.
        let space = ui.interact(rect, ui.make_persistent_id("boo.remote-explorer.space"), egui::Sense::click());
        if space.secondary_clicked() {
            view::root_menu(ui, &here.root);
        }
        if let Some(intent) = ActionMenu::<Intent>::take(ui.ctx(), view::root_menu_owner()) {
            out.push(intent);
        }
        // A folder opened or a click on nothing: the next paste goes there.
        // Other clicks hand over to the terminal or a new tab.
        if space.clicked() {
            out.push(Intent::Deselect);
            space.request_focus();
        } else if out[before..].iter().any(|i| matches!(i, Intent::Toggle(_))) {
            space.request_focus();
        } else if space.clicked_elsewhere() && space.has_focus() {
            space.surrender_focus();
        }
        if space.has_focus() {
            let filter = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(space.id, filter));
            if self.prompt.is_none() && dnd::paste_requested(ui.ctx()) {
                out.push(Intent::PasteFiles(self.create_dir(here)));
            }
        }
        let panel = egui::Rect::from_min_max(egui::pos2(rect.left(), top), rect.max);
        view::drops(ui, theme, &here.target, &here.root, panel, &placed, out);
    }
}

/// The mirror is a snapshot: read-only, so edits don't look saved remotely.
fn read_only(path: &str) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

impl Plugin for RemoteExplorer {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Files (Remote)", "globe")
            .description("File explorer for remote sessions")
            .order(15)
            .settings(OWN_SETTINGS)
    }

    fn is_available(&self, terminal: &TerminalContext) -> bool {
        terminal.remote.is_some()
    }

    fn deactivate(&mut self) {
        self.trees.clear();
        self.shown.clear();
        self.prompt = None;
        self.pending = None;
    }

    fn on_event(&mut self, event: &PluginEvent, _cx: &mut PluginContext) {
        match event {
            PluginEvent::FocusChanged { .. } | PluginEvent::RemoteSessionChanged { .. } => {
                for tree in self.trees.values_mut() {
                    tree.stale = true;
                }
            }
            PluginEvent::TerminalClosed { tab } => {
                self.browse.remove(&Some(*tab));
                self.shown.remove(&Some(*tab));
            }
            _ => {}
        }
    }

    fn update(&mut self, cx: &mut PluginContext) {
        self.poll(cx);
    }

    /// Draws the pinned header and navigation bar.
    fn sidebar_header(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        let follow = setting_bool(cx, "followTerminal", true);
        let Some(here) = self.here(cx.terminal, follow) else {
            boo_plugin::ui::Header::new("Remote Files").show(ui, cx.theme, |_| {});
            return;
        };
        let mut intents = Vec::new();
        self.draw_header(ui, &here, cx, &mut intents);
        for intent in intents {
            self.apply(intent, &here, cx);
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        self.waker = Some(poll::waker(ui.ctx()));
        self.poll(cx);
        let follow = setting_bool(cx, "followTerminal", true);
        let Some(here) = self.here(cx.terminal, follow) else {
            ui::EmptyState::new(Icon::Server, "Not a remote session")
                .body("Focus a terminal connected over SSH to browse its files.")
                .show(ui, cx.theme);
            return;
        };
        self.ensure(&here);
        let mut intents = Vec::new();
        self.draw(ui, &here, cx, &mut intents);
        for intent in intents {
            self.apply(intent, &here, cx);
        }
        if !self.jobs.is_empty() || self.toast.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }

    fn sidebar_title(&self, cx: &PluginContext) -> Option<String> {
        let session = cx.terminal.remote.as_ref()?;
        let home = self.homes.get(session.ssh_connection_target()).map(String::as_str);
        let cwd = model::remote_root_path(cx.terminal.remote_cwd.as_deref().unwrap_or_default());
        let root = self.browse.get(&cx.terminal.tab).map(|b| b.root(&cwd)).unwrap_or(cwd);
        Some(model::last_component(&model::resolve_tilde(&root, home).unwrap_or(root)))
    }

    fn commands(&self) -> Vec<Command> {
        vec![Command::new(REFRESH, "Refresh Remote Files")]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        if id == CONFIRMED {
            self.confirmed();
            return true;
        }
        if id != REFRESH {
            return false;
        }
        if let Some(here) = self.here(cx.terminal, true) {
            self.mark_stale(&here.key);
        }
        true
    }
}

#[cfg(test)]
mod tests;
