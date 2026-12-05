//! A file explorer for the terminal's remote session (Swift's
//! `RemoteExplorer` plugin): lists the remote folder over the session's own
//! channel (an ssh ControlMaster socket, `docker exec`, `kubectl exec`...),
//! opens, downloads and uploads files through a local temp copy, and drives
//! the terminal (`cd`, paste path). Every remote call runs off the UI thread
//! with a timeout; [`model`] is the pure part, [`transport`] and
//! [`transfer`] the blocking fetch layer, [`view`] the widgets.

mod model;
mod transfer;
mod transport;
mod view;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use boo_core::remote::RemoteSessionType;
use boo_plugin::poll::{self, Waker};
use boo_plugin::style::Icon;
use boo_plugin::{
    egui, ui, Command, Id, Manifest, Plugin, PluginContext, PluginEvent, Registry, Task, TerminalContext,
};

use model::{BrowseState, Entry, RetryPolicy};
use view::{Intent, Prompt, PromptKind, Toast, TreeView};

pub const ID: &str = "file-tree-remote";
/// The explorer shares its settings with the local file tree, like Swift.
const SETTINGS: &str = "file-tree-local";
const REFRESH: &str = "file-tree-remote.refresh";
/// Folder trees kept for quick switching between hosts and folders.
const MAX_CACHED_ROOTS: usize = 5;
const TOAST_SECONDS: u64 = 4;

pub fn register(registry: &mut Registry) {
    registry.add_plugin(RemoteExplorer::default());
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
    Op { key: String, label: &'static str, output: Option<String>, duplicated: Option<String> },
    Fetched { result: Result<String, String>, external: bool },
    Downloaded(Result<Vec<String>, String>),
    Existing { key: String, sources: Vec<String>, dest: String, output: Option<String> },
    Uploaded { key: String, label: String, result: Result<(), String> },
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
    selected: Option<String>,
}

// MARK: - Settings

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
    // MARK: - State

    fn here(&mut self, terminal: &TerminalContext, follow: bool) -> Option<Here> {
        let session = terminal.remote.clone()?;
        let target = session.ssh_connection_target().to_string();
        let home = self.homes.get(&target).map(String::as_str);
        let resolve = |p: &str| model::resolve_tilde(p, home).unwrap_or_else(|| p.to_string());
        let cwd = resolve(&model::remote_root_path(&terminal.cwd));
        let browse = self.browse.entry(terminal.tab).or_default();
        browse.reconcile(&cwd, follow);
        let root = resolve(&browse.root(&cwd));
        let key = model::cache_key(&target, &root);
        Some(Here { tab: terminal.tab, session, target, cwd, root, key })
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

    // MARK: - Jobs

    fn spawn(&mut self, job: impl FnOnce() -> Outcome + Send + 'static) {
        self.jobs.push(Task::spawn(self.waker.clone(), job));
    }

    /// Lists the root and every expanded folder again. Until the first
    /// listing arrives, a failed attempt retries on [`RetryPolicy`]'s budget
    /// (the connection may still be coming up).
    fn refresh(&mut self, key: &str, root: &str) {
        let Some(tree) = self.trees.get_mut(key) else { return };
        tree.stale = false;
        tree.loading = true;
        let mut dirs = vec![root.to_string()];
        dirs.extend(tree.expanded.iter().filter(|d| d.as_str() != root).cloned());
        let retry = !tree.listings.contains_key(root);
        let session = tree.session.clone();
        let key = key.to_string();
        self.spawn(move || {
            let script = model::list_script(&dirs);
            let mut policy = RetryPolicy::default();
            let output = loop {
                let output = transport::run_script(&session, &script);
                if output.is_some() || !retry {
                    break output;
                }
                match policy.next(session.is_ssh_based()) {
                    Some(seconds) => std::thread::sleep(Duration::from_secs(seconds)),
                    None => break None,
                }
            };
            Outcome::Listed { key, dirs, output, full: true }
        });
    }

    fn list_folder(&mut self, key: &str, dir: &str) {
        let Some(tree) = self.trees.get_mut(key) else { return };
        if !tree.pending.insert(dir.to_string()) {
            return;
        }
        let session = tree.session.clone();
        let (key, dirs) = (key.to_string(), vec![dir.to_string()]);
        self.spawn(move || {
            let output = transport::run_script(&session, &model::list_script(&dirs));
            Outcome::Listed { key, dirs, output, full: false }
        });
    }

    fn operation(&mut self, here: &Here, label: &'static str, script: String, duplicate_of: Option<String>) {
        let (session, key) = (here.session.clone(), here.key.clone());
        self.spawn(move || {
            let output = transport::run_script(&session, &script);
            let duplicated =
                duplicate_of.filter(|_| output.as_deref().is_some_and(|o| model::failure_message(o).is_none()));
            Outcome::Op { key, label, output, duplicated }
        });
    }

    /// Copies a remote file into the temp mirror and opens it there.
    fn fetch(&mut self, here: &Here, path: &str, external: bool) {
        let (session, target, remote) = (here.session.clone(), here.target.clone(), path.to_string());
        self.spawn(move || {
            let local = model::cache_path(&temp_dir(), &target, &remote);
            let result = (|| {
                let meta = std::fs::symlink_metadata(&local);
                if meta.as_ref().is_ok_and(|m| m.is_dir()) {
                    std::fs::remove_dir_all(&local).map_err(|e| e.to_string())?;
                } else if meta.is_ok() {
                    std::fs::remove_file(&local).map_err(|e| e.to_string())?;
                }
                transfer::download(&session, std::slice::from_ref(&remote), &model::parent(&local))?;
                read_only(&local);
                Ok(local)
            })();
            Outcome::Fetched { result, external }
        });
    }

    fn download(&mut self, here: &Here, paths: Vec<String>) {
        self.show_toast(plural(paths.len(), "Downloading…", "Downloading {n} items…"), false);
        let session = here.session.clone();
        self.spawn(move || {
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let stage = format!("{}/Boo-download-{}-{nanos}", temp_dir(), std::process::id());
            let result = (|| {
                transfer::download(&session, &paths, &stage)?;
                let downloads = downloads_dir();
                std::fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
                let mut saved = Vec::new();
                for path in &paths {
                    let name = model::last_component(path);
                    let dest = model::unique_path(&downloads, &name, |p| Path::new(p).exists());
                    std::fs::rename(model::child_path(&stage, &name), &dest).map_err(|e| e.to_string())?;
                    saved.push(dest);
                }
                Ok(saved)
            })();
            let _ = std::fs::remove_dir_all(&stage);
            Outcome::Downloaded(result)
        });
    }

    /// Asks which of `sources` exist in `dest` first; replacing them needs a
    /// confirmation.
    fn start_upload(&mut self, here: &Here, sources: Vec<String>, dest: String) {
        if sources.is_empty() {
            return;
        }
        if !transport::transfer_supported(&here.session) {
            self.show_toast("Upload isn't supported for this session", true);
            return;
        }
        let (session, key) = (here.session.clone(), here.key.clone());
        let names: Vec<String> = sources.iter().map(|s| model::last_component(s)).collect();
        self.spawn(move || {
            let output = transport::run_script(&session, &model::existing_names_script(&names, &dest));
            Outcome::Existing { key, sources, dest, output }
        });
    }

    fn upload(&mut self, key: String, session: RemoteSessionType, sources: Vec<String>, dest: String) {
        self.show_toast("Uploading…", false);
        let label = plural(sources.len(), &model::last_component(&sources[0]), "{n} items");
        self.spawn(move || {
            let result = transfer::upload(&session, &sources, &dest);
            Outcome::Uploaded { key, label, result }
        });
    }

    fn poll(&mut self, cx: &mut PluginContext) {
        let mut done = Vec::new();
        self.jobs.retain_mut(|job| match job.take() {
            Some(outcome) => {
                done.push(outcome);
                false
            }
            None => job.running(),
        });
        for outcome in done {
            self.settle(outcome, cx);
        }
        if self.toast.as_ref().is_some_and(|t| Instant::now() >= t.until) {
            self.toast = None;
        }
    }

    fn settle(&mut self, outcome: Outcome, cx: &mut PluginContext) {
        match outcome {
            Outcome::Home { target, home } => {
                self.home_pending.remove(&target);
                if let Some(home) = home {
                    // Trees keyed on an unresolved `~` path give way to the
                    // absolute ones.
                    let prefix = model::cache_key(&target, "~");
                    self.trees.retain(|key, _| !key.starts_with(&prefix));
                    self.shown.retain(|_, key| !key.starts_with(&prefix));
                    self.homes.insert(target, home);
                }
            }
            Outcome::Listed { key, dirs, output, full } => {
                let Some(tree) = self.trees.get_mut(&key) else { return };
                for dir in &dirs {
                    tree.pending.remove(dir);
                }
                if full {
                    tree.loading = false;
                }
                match output {
                    Some(output) => {
                        for (dir, listing) in dirs.iter().zip(model::parse_listing(&output, &dirs)) {
                            tree.listings.insert(dir.clone(), listing);
                        }
                        tree.status = Status::Ready;
                    }
                    None if full && tree.status != Status::Ready => tree.status = Status::Failed,
                    None => {}
                }
            }
            Outcome::Op { key, label, output, duplicated } => {
                match output.as_deref() {
                    None => self.show_toast("Remote host unreachable", true),
                    Some(out) => match model::failure_message(out) {
                        Some(message) => self.show_toast(format!("{label} failed: {message}"), true),
                        None => {
                            if let (Some(source), Some(name)) = (duplicated, model::reported_name(out)) {
                                self.selected = Some(model::child_path(&model::parent(&source), &name));
                            }
                        }
                    },
                }
                self.mark_stale(&key);
            }
            Outcome::Fetched { result, external } => match result {
                Ok(local) if external => cx.host.open_external(&local),
                Ok(local) => cx.host.open_file(&local),
                Err(e) => self.show_toast(format!("Download failed: {e}"), true),
            },
            Outcome::Downloaded(result) => match result {
                Ok(saved) => {
                    let first = saved.first().map(|p| model::last_component(p)).unwrap_or_default();
                    self.show_toast(plural(saved.len(), &format!("Downloaded {first}"), "Downloaded {n} items"), false);
                    if let Some(toast) = &mut self.toast {
                        toast.reveal = saved;
                    }
                }
                Err(e) => self.show_toast(format!("Download failed: {e}"), true),
            },
            Outcome::Existing { key, sources, dest, output } => {
                let Some(output) = output else {
                    self.show_toast("Remote host unreachable", true);
                    return;
                };
                let existing = model::parse_names(&output);
                if existing.is_empty() {
                    if let Some(session) = self.trees.get(&key).map(|t| t.session.clone()) {
                        self.upload(key, session, sources, dest);
                    }
                } else {
                    self.prompt = Some(Prompt::new(PromptKind::Replace { sources, dest, existing }, ""));
                }
            }
            Outcome::Uploaded { key, label, result } => {
                match result {
                    Ok(()) => self.show_toast(format!("Uploaded {label}"), false),
                    Err(e) => self.show_toast(format!("Upload failed: {e}"), true),
                }
                self.mark_stale(&key);
            }
        }
    }

    fn mark_stale(&mut self, key: &str) {
        if let Some(tree) = self.trees.get_mut(key) {
            tree.stale = true;
        }
    }

    fn show_toast(&mut self, text: impl Into<String>, error: bool) {
        let seconds = if error { TOAST_SECONDS * 2 } else { TOAST_SECONDS };
        self.toast = Some(Toast {
            text: text.into(),
            error,
            reveal: Vec::new(),
            until: Instant::now() + Duration::from_secs(seconds),
        });
    }

    // MARK: - Intents

    fn apply(&mut self, intent: Intent, here: &Here, cx: &mut PluginContext) {
        match intent {
            Intent::Select(path) => self.selected = Some(path),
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
            Intent::StartRename(path) => {
                let name = model::last_component(&path);
                self.prompt = Some(Prompt::new(PromptKind::Rename { path }, name));
            }
            Intent::StartCreate { parent, dir } => {
                self.prompt = Some(Prompt::new(PromptKind::Create { parent, dir }, ""));
            }
            Intent::StartDelete(path) => self.prompt = Some(Prompt::new(PromptKind::Delete { path }, "")),
            Intent::Duplicate(path) => self.operation(here, "Duplicate", model::duplicate_script(&path), Some(path)),
            Intent::SubmitPrompt => self.submit(here),
            Intent::CancelPrompt => self.prompt = None,
            Intent::Refresh => self.mark_stale(&here.key),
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
                    self.operation(here, "Rename", model::move_script(&path, &to), None);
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
                self.operation(here, label, model::create_script(&parent, &relative, is_dir), None);
            }
            PromptKind::Delete { path } => {
                if self.selected.as_deref() == Some(path.as_str()) {
                    self.selected = None;
                }
                self.operation(here, "Delete", model::delete_script(&[path]), None);
            }
            PromptKind::Replace { sources, dest, .. } => {
                self.upload(here.key.clone(), here.session.clone(), sources, dest);
            }
        }
    }

    // MARK: - Drawing

    /// Draws the pinned header and, once the listing is ready, the navigation bar.
    fn draw_header(&self, ui: &mut egui::Ui, here: &Here, cx: &PluginContext, out: &mut Vec<Intent>) {
        let theme = cx.theme;
        ui::Header::new("Remote Files").context(&here.target, None).show(ui, theme, |bar| {
            if bar.button(Icon::RefreshCw, "Refresh").clicked() {
                out.push(Intent::Refresh);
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
            view::nav_bar(ui, theme, &label, browse.can_go_back(), browse.can_go_forward(), browse.is_detached(), out);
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
            view::connecting(ui, theme, &here.session);
            return;
        }
        let (dragging, dropped) = ui.ctx().input(|i| {
            let dropped: Vec<String> =
                i.raw.dropped_files.iter().map(|f| f.path().to_string_lossy().into_owned()).collect();
            (!i.raw.hovered_files.is_empty() || !dropped.is_empty(), dropped)
        });
        let tree_view = TreeView {
            listings: &tree.listings,
            expanded: &tree.expanded,
            pending: &tree.pending,
            show_hidden: setting_bool(cx, "showHiddenFiles", false),
            selected: self.selected.as_deref(),
            dragging_files: dragging,
        };
        let mut drop_target = None;
        let top = ui.min_rect().top();
        view::tree(ui, theme, &tree_view, &here.root, 0, out, &mut drop_target);
        // Space under the rows, so a drop there lands in the root. It fills
        // what is left of the viewport only, so a long tree does not scroll
        // on into blank space.
        let height = (ui.clip_rect().bottom() - ui.cursor().top()).max(24.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
        let panel = egui::Rect::from_min_max(egui::pos2(rect.left(), top), rect.max);
        let pointer_in = ui.ctx().input(|i| i.pointer.hover_pos()).is_some_and(|p| panel.contains(p));
        if dragging && pointer_in && drop_target.is_none() {
            ui.painter().rect_stroke(panel, 4.0, egui::Stroke::new(1.0, theme.accent), egui::StrokeKind::Inside);
        }
        if !dropped.is_empty() && pointer_in {
            out.push(Intent::Upload { sources: dropped, dest: drop_target.unwrap_or_else(|| here.root.clone()) });
        }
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
        Manifest::new(ID, "Files (Remote)", "globe").description("File explorer for remote sessions").order(15)
    }

    fn is_available(&self, terminal: &TerminalContext) -> bool {
        terminal.remote.is_some()
    }

    fn deactivate(&mut self) {
        self.trees.clear();
        self.shown.clear();
        self.prompt = None;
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
            ui::empty(ui, cx.theme, "Not a remote session");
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
        let cwd = model::remote_root_path(&cx.terminal.cwd);
        let root = self.browse.get(&cx.terminal.tab).map(|b| b.root(&cwd)).unwrap_or(cwd);
        Some(model::last_component(&model::resolve_tilde(&root, home).unwrap_or(root)))
    }

    fn commands(&self) -> Vec<Command> {
        vec![Command::new(REFRESH, "Refresh Remote Files")]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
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
mod tests {
    use super::*;
    use boo_plugin::{serde_json::json, RecordingHost, Theme};

    fn ssh_terminal(cwd: &str) -> TerminalContext {
        TerminalContext {
            remote: Some(RemoteSessionType::Ssh { host: "box".into(), alias: None }),
            ..TerminalContext::local(cwd)
        }
    }

    fn here(plugin: &mut RemoteExplorer, terminal: &TerminalContext) -> Here {
        plugin.here(terminal, true).expect("remote")
    }

    #[test]
    fn available_only_for_remote_sessions() {
        let plugin = RemoteExplorer::default();
        assert!(!plugin.is_available(&TerminalContext::local("/tmp")));
        assert!(plugin.is_available(&ssh_terminal("/srv")));
        assert_eq!(plugin.manifest().id, "file-tree-remote");
    }

    #[test]
    fn terminal_actions() {
        let mut plugin = RemoteExplorer::default();
        let terminal = ssh_terminal("/srv");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let h = here(&mut plugin, &terminal);
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.apply(Intent::Copy("/srv/a b".into()), &h, &mut cx);
        plugin.apply(Intent::Cd("/srv/my dir".into()), &h, &mut cx);
        plugin.apply(Intent::Reference("/srv/x.rs".into()), &h, &mut cx);
        plugin.apply(Intent::PastePath("/srv/x".into()), &h, &mut cx);
        assert_eq!(host.calls[0], "copy /srv/a b");
        let sent: Vec<&str> = host.calls_to("control send_text");
        assert_eq!(sent.len(), 3);
        assert!(sent[0].contains(r#"" cd '/srv/my dir'\r""#), "{}", sent[0]);
        assert!(sent[1].contains(r#""@/srv/x.rs ""#), "{}", sent[1]);
    }

    #[test]
    fn navigation_mode_picks_browse_or_cd() {
        let mut plugin = RemoteExplorer::default();
        let terminal = ssh_terminal("/srv");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let h = here(&mut plugin, &terminal);
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.apply(Intent::Navigate("/srv/app".into()), &h, &mut cx);
        assert_eq!(here(&mut plugin, &terminal).root, "/srv/app");
        plugin.apply(Intent::Attach, &h, &mut cx);
        assert_eq!(here(&mut plugin, &terminal).root, "/srv");
        assert!(host.calls.is_empty());

        host.plugin_settings.insert((SETTINGS.into(), "navigationMode".into()), json!("terminal"));
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.apply(Intent::Navigate("/srv/app".into()), &h, &mut cx);
        assert_eq!(here(&mut plugin, &terminal).root, "/srv");
        assert_eq!(host.calls_to("control send_text").len(), 1);
    }

    #[test]
    fn up_detaches_to_the_parent() {
        let mut plugin = RemoteExplorer::default();
        let terminal = ssh_terminal("/srv/app");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let h = here(&mut plugin, &terminal);
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.apply(Intent::Up, &h, &mut cx);
        let h = here(&mut plugin, &terminal);
        assert_eq!(h.root, "/srv");
        assert_eq!(h.key, "box:/srv");
        plugin.apply(Intent::Back, &h, &mut cx);
        assert_eq!(here(&mut plugin, &terminal).root, "/srv/app");
    }

    #[test]
    fn terminal_editor_for_text_files() {
        let mut plugin = RemoteExplorer::default();
        let terminal = ssh_terminal("/srv");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        host.plugin_settings.insert((SETTINGS.into(), "textOpenMode".into()), json!("terminalEditor"));
        host.app_settings.insert("fileEditorCommand".into(), json!("nvim"));
        let h = here(&mut plugin, &terminal);
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.apply(Intent::Open("/srv/main.rs".into()), &h, &mut cx);
        let sent = host.calls_to("control send_text");
        assert!(sent[0].contains(r#"" nvim /srv/main.rs\r""#), "{}", sent[0]);
        assert!(plugin.jobs.is_empty());
    }

    #[test]
    fn invalid_names_are_refused_without_a_job() {
        let mut plugin = RemoteExplorer::default();
        let terminal = ssh_terminal("/srv");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let h = here(&mut plugin, &terminal);
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.apply(Intent::StartRename("/srv/a.txt".into()), &h, &mut cx);
        assert_eq!(plugin.prompt.as_ref().map(|p| p.text.as_str()), Some("a.txt"));
        plugin.prompt.as_mut().unwrap().text = "../x".into();
        plugin.apply(Intent::SubmitPrompt, &h, &mut cx);
        assert_eq!(plugin.toast.as_ref().map(|t| t.text.as_str()), Some("Invalid name"));
        assert!(plugin.prompt.is_none() && plugin.jobs.is_empty());
        // Same name: nothing to do.
        plugin.apply(Intent::StartRename("/srv/a.txt".into()), &h, &mut cx);
        plugin.apply(Intent::SubmitPrompt, &h, &mut cx);
        assert!(plugin.jobs.is_empty());
    }

    #[test]
    fn listing_and_op_results_settle_into_the_tree() {
        let mut plugin = RemoteExplorer::default();
        let terminal = ssh_terminal("/srv");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        let session = terminal.remote.clone().unwrap();
        plugin.trees.insert("box:/srv".into(), Tree::new(session));
        let dirs = vec!["/srv".to_string()];
        let output = "motd\n\u{1E}\nb.txt\napp/\n".to_string();
        plugin.settle(Outcome::Listed { key: "box:/srv".into(), dirs, output: Some(output), full: true }, &mut cx);
        let tree = &plugin.trees["box:/srv"];
        assert_eq!(tree.status, Status::Ready);
        let names: Vec<&str> = tree.listings["/srv"].as_ref().unwrap().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["app", "b.txt"]);

        let op = |output: Option<&str>| Outcome::Op {
            key: "box:/srv".into(),
            label: "Rename",
            output: output.map(str::to_string),
            duplicated: Some("/srv/b.txt".into()),
        };
        plugin.settle(op(Some("\u{1D}FAILmv: denied")), &mut cx);
        assert_eq!(plugin.toast.as_ref().unwrap().text, "Rename failed: mv: denied");
        plugin.settle(op(None), &mut cx);
        assert_eq!(plugin.toast.as_ref().unwrap().text, "Remote host unreachable");
        plugin.settle(op(Some("\u{1E}b copy.txt")), &mut cx);
        assert_eq!(plugin.selected.as_deref(), Some("/srv/b copy.txt"));
        assert!(plugin.trees["box:/srv"].stale);
    }

    #[test]
    fn failed_first_listing_and_home_resolution() {
        let mut plugin = RemoteExplorer::default();
        let terminal = ssh_terminal("~");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        let session = terminal.remote.clone().unwrap();
        plugin.trees.insert("box:~".into(), Tree::new(session));
        let listed = Outcome::Listed { key: "box:~".into(), dirs: vec!["~".into()], output: None, full: true };
        plugin.settle(listed, &mut cx);
        assert_eq!(plugin.trees["box:~"].status, Status::Failed);
        plugin.settle(Outcome::Home { target: "box".into(), home: Some("/home/me".into()) }, &mut cx);
        assert!(plugin.trees.is_empty());
        assert_eq!(here(&mut plugin, &terminal).key, "box:/home/me");
        assert_eq!(plugin.sidebar_title(&cx).as_deref(), Some("me"));
    }

    #[test]
    fn replace_prompt_when_names_exist() {
        let mut plugin = RemoteExplorer::default();
        let terminal = ssh_terminal("/srv");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        let existing = Outcome::Existing {
            key: "box:/srv".into(),
            sources: vec!["/tmp/a.txt".into()],
            dest: "/srv".into(),
            output: Some("a.txt\n".into()),
        };
        plugin.settle(existing, &mut cx);
        let prompt = plugin.prompt.as_ref().unwrap();
        assert_eq!(prompt.title(), "\u{201C}a.txt\u{201D} already exists on the remote host. Replace it?");
        let unreachable =
            Outcome::Existing { key: "box:/srv".into(), sources: vec![], dest: "/srv".into(), output: None };
        plugin.settle(unreachable, &mut cx);
        assert_eq!(plugin.toast.as_ref().unwrap().text, "Remote host unreachable");
    }

    #[test]
    fn downloads_toast_with_reveal() {
        let mut plugin = RemoteExplorer::default();
        let terminal = ssh_terminal("/srv");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.settle(Outcome::Downloaded(Ok(vec!["/Users/me/Downloads/a 2.txt".into()])), &mut cx);
        let toast = plugin.toast.clone().unwrap();
        assert_eq!(toast.text, "Downloaded a 2.txt");
        plugin.settle(Outcome::Downloaded(Ok(vec!["/d/a".into(), "/d/b".into()])), &mut cx);
        assert_eq!(plugin.toast.as_ref().unwrap().text, "Downloaded 2 items");
        let h = here(&mut plugin, &terminal);
        plugin.apply(Intent::Reveal(toast.reveal), &h, &mut cx);
        plugin.settle(Outcome::Fetched { result: Ok("/tmp/x.png".into()), external: true }, &mut cx);
        assert_eq!(host.calls, ["reveal /Users/me/Downloads/a 2.txt", "open_external /tmp/x.png"]);
    }

    #[test]
    fn cache_evicts_least_recently_used() {
        let mut plugin = RemoteExplorer::default();
        let session = RemoteSessionType::Ssh { host: "box".into(), alias: None };
        for (i, key) in ["a", "b", "c", "d", "e", "f"].iter().enumerate() {
            let mut tree = Tree::new(session.clone());
            tree.used = i as u64;
            tree.loading = true;
            plugin.trees.insert(key.to_string(), tree);
        }
        plugin.evict("a");
        assert_eq!(plugin.trees.len(), MAX_CACHED_ROOTS);
        assert!(plugin.trees.contains_key("a") && !plugin.trees.contains_key("b"));
    }

    #[test]
    fn sidebar_draws_without_a_session_and_while_connecting() {
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let ctx = boo_plugin::style::context();
        let mut plugin = RemoteExplorer::default();
        let local = TerminalContext::local("/tmp");
        let mut cx = PluginContext::new(ID, &local, &theme, &mut host);
        ctx.run_ui(egui::RawInput::default(), |ui| plugin.sidebar(ui, &mut cx)).textures_delta.clear();
        assert!(plugin.trees.is_empty());

        // A container session nobody runs: drawing must not block on it.
        let terminal = TerminalContext {
            remote: Some(RemoteSessionType::Container {
                target: "boo-test-nonexistent".into(),
                tool: boo_core::remote::ContainerTool::Adb,
            }),
            ..TerminalContext::local("/data")
        };
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        let mut tree = Tree::new(terminal.remote.clone().unwrap());
        tree.stale = false;
        plugin.trees.insert("boo-test-nonexistent:/data".into(), tree);
        plugin.home_pending.insert("boo-test-nonexistent".into());
        let started = Instant::now();
        ctx.run_ui(egui::RawInput::default(), |ui| plugin.sidebar(ui, &mut cx)).textures_delta.clear();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(plugin.trees["boo-test-nonexistent:/data"].status, Status::Connecting);
    }
}
