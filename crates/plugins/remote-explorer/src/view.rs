//! The sidebar's widgets. They only draw and report what the user did as
//! [`Intent`]s; the plugin carries them out after the frame's drawing.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use boo_core::remote::RemoteSessionType;
use boo_plugin::egui::{self, vec2, Color32, DragAndDrop, Key, Pos2, Rect, RichText, Sense, Ui};
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{Button, ButtonSize, Icon, Motion, Radius, Space, Type};
use boo_plugin::tree_row::{
    self, autoscroll, paint_drag_ghost, paint_drop_target, paint_guides, paint_note, paint_row, RowLook, ROW,
};
use boo_plugin::{dnd, file_icons, ui, Theme};

use crate::model::{self, Entry};

/// Something the user asked for this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    Select(String),
    Deselect,
    Toggle(String),
    Open(String),
    OpenExternal(String),
    /// Double-click on a folder: browse or cd, per `navigationMode`.
    Navigate(String),
    Browse(String),
    Cd(String),
    Copy(String),
    PastePath(String),
    Reference(String),
    Download(String),
    Upload {
        sources: Vec<String>,
        dest: String,
    },
    /// Uploads the files on the clipboard into this folder.
    PasteFiles(String),
    /// Moves an item into another folder on the host.
    Move {
        path: String,
        dest: String,
    },
    StartRename(String),
    StartCreate {
        parent: String,
        dir: bool,
    },
    /// Asks before deleting.
    AskDelete(String),
    Duplicate(String),
    SubmitPrompt,
    CancelPrompt,
    Refresh,
    CollapseAll,
    Up,
    Back,
    Forward,
    Attach,
    Retry,
    Reveal(Vec<String>),
    DismissToast,
}

/// A transient message at the top of the panel.
#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub error: bool,
    /// Local files a "Show in Finder" button reveals.
    pub reveal: Vec<String>,
    pub until: Instant,
}

/// What an inline prompt asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptKind {
    Rename { path: String },
    Create { parent: String, dir: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub kind: PromptKind,
    pub text: String,
    pub focus: bool,
}

impl Prompt {
    pub fn new(kind: PromptKind, text: impl Into<String>) -> Self {
        Self { kind, text: text.into(), focus: true }
    }

    fn title(&self) -> &'static str {
        match &self.kind {
            PromptKind::Rename { .. } => "Rename",
            PromptKind::Create { dir: true, .. } => "New Folder",
            PromptKind::Create { dir: false, .. } => "New File",
        }
    }

    fn detail(&self) -> &'static str {
        match self.kind {
            PromptKind::Create { .. } => "A path like a/b/c.txt creates the folders too.",
            PromptKind::Rename { .. } => "",
        }
    }

    fn button(&self) -> &'static str {
        match self.kind {
            PromptKind::Rename { .. } => "Rename",
            PromptKind::Create { .. } => "Create",
        }
    }
}

/// What the tree draws from.
pub struct TreeView<'a> {
    pub listings: &'a HashMap<String, Option<Vec<Entry>>>,
    pub expanded: &'a BTreeSet<String>,
    pub pending: &'a HashSet<String>,
    pub show_hidden: bool,
    pub selected: Option<&'a str>,
    /// The host the tree is on.
    pub target: &'a str,
}

/// A row being dragged. Its own type, so nothing takes the remote path for a
/// local file.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DraggedRow {
    target: String,
    path: String,
    is_dir: bool,
}

/// Where a line of the tree was drawn.
pub struct Placed<'a> {
    top: f32,
    depth: usize,
    /// The folder's path; `None` for a file or a note.
    folder: Option<&'a str>,
}

/// The folder a drag at height `y` is over and the span of its lines: the
/// folder itself or the one a file is in. `None` for the root.
fn drop_folder<'a>(placed: &[Placed<'a>], y: f32) -> Option<(&'a str, f32, f32)> {
    let hit = placed.iter().position(|p| (p.top..p.top + ROW).contains(&y))?;
    let (depth, is_folder) = (|i: usize| placed[i].depth, |i: usize| placed[i].folder.is_some());
    let (at, last) = tree_row::drop_folder(placed.len(), hit, depth, is_folder)?;
    Some((placed[at].folder?, placed[at].top, placed[last].top + ROW))
}

/// The rows under `dir`, folders expanded recursively, drawn like the local
/// file tree. Returns where each line is, for [`drops`].
pub fn tree<'a>(ui: &mut Ui, theme: &Theme, view: &TreeView<'a>, dir: &str, out: &mut Vec<Intent>) -> Vec<Placed<'a>> {
    let mut placed = Vec::new();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let tree_id = ui.make_persistent_id("boo.remote-explorer.rows");
        let rows = Rows { theme, view, tree_id };
        rows.list(ui, dir, 0, out, &mut placed);
    });
    placed
}

/// Takes what is dragged over `panel`: local files upload, a row of this
/// tree moves.
pub fn drops(ui: &Ui, theme: &Theme, target: &str, root: &str, panel: Rect, placed: &[Placed], out: &mut Vec<Intent>) {
    let ctx = ui.ctx();
    let panel = panel.intersect(ui.clip_rect());
    let folder_at = |pos: Pos2| match drop_folder(placed, pos.y) {
        Some((path, top, bottom)) => (path, Rect::from_x_y_ranges(panel.x_range(), top..=bottom).intersect(panel)),
        None => (root, panel),
    };
    if let Some(over) = dnd::over(ctx, panel) {
        autoscroll(ui, panel, over.pos);
        let (dest, rect) = folder_at(over.pos);
        if over.released {
            out.push(Intent::Upload { sources: over.paths, dest: dest.to_string() });
        } else {
            paint_drop_target(ui, theme, rect);
        }
        return;
    }
    let Some(row) = DragAndDrop::payload::<DraggedRow>(ctx) else { return };
    let family = file_icons::family(&model::last_component(&row.path), row.is_dir);
    let (icon, tint) = (file_icons::icon(family, false), file_icons::tint(family, theme));
    paint_drag_ghost(ctx, theme, &model::last_component(&row.path), icon, tint);
    let Some((row, pos, released)) = dnd::over_payload::<DraggedRow>(ctx, panel) else { return };
    autoscroll(ui, panel, pos);
    let (dest, rect) = folder_at(pos);
    if row.target != target || !model::can_move(&row.path, dest) {
        return;
    }
    if released {
        out.push(Intent::Move { path: row.path.clone(), dest: dest.to_string() });
    } else {
        paint_drop_target(ui, theme, rect);
    }
}

/// A placeholder line inside an open folder.
fn note(ui: &mut Ui, theme: &Theme, depth: usize, text: &str, color: Color32, placed: &mut Vec<Placed>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    placed.push(Placed { top: rect.top(), depth, folder: None });
    if ui.is_rect_visible(rect) {
        paint_guides(ui.painter(), theme, rect, depth);
        paint_note(ui.painter(), rect, depth, text, color);
    }
}

/// What every row of one frame's tree draws from.
struct Rows<'r, 'a> {
    theme: &'r Theme,
    view: &'r TreeView<'a>,
    tree_id: egui::Id,
}

impl<'a> Rows<'_, 'a> {
    fn list(&self, ui: &mut Ui, dir: &str, depth: usize, out: &mut Vec<Intent>, placed: &mut Vec<Placed<'a>>) {
        let (theme, view) = (self.theme, self.view);
        match view.listings.get(dir) {
            None => note(ui, theme, depth, "Loading\u{2026}", theme.text_tertiary, placed),
            Some(None) => note(ui, theme, depth, "Cannot be read", theme.error, placed),
            Some(Some(entries)) => {
                let visible: Vec<&'a Entry> = entries.iter().filter(|e| view.show_hidden || !e.is_hidden()).collect();
                if visible.is_empty() {
                    if depth == 0 {
                        ui::EmptyState::new(Icon::FolderOpen, "Empty folder").inline().show(ui, theme);
                    } else {
                        note(ui, theme, depth, "Empty", theme.text_tertiary, placed);
                    }
                }
                for entry in visible {
                    self.entry_row(ui, entry, depth, out, placed);
                }
            }
        }
    }

    fn entry_row(
        &self,
        ui: &mut Ui,
        entry: &'a Entry,
        depth: usize,
        out: &mut Vec<Intent>,
        placed: &mut Vec<Placed<'a>>,
    ) {
        let (theme, view, tree_id) = (self.theme, self.view, self.tree_id);
        let expanded = entry.is_dir && view.expanded.contains(&entry.path);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click_and_drag());
        placed.push(Placed { top: rect.top(), depth, folder: entry.is_dir.then_some(entry.path.as_str()) });
        let response = response.on_hover_text_at_pointer(&entry.path);
        if response.drag_started() {
            let row = DraggedRow { target: view.target.into(), path: entry.path.clone(), is_dir: entry.is_dir };
            DragAndDrop::set_payload(ui.ctx(), row);
        }
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            if view.selected == Some(entry.path.as_str()) {
                painter.rect_filled(rect, Radius::CONTROL, theme.tab_active);
            } else if response.hovered() {
                painter.rect_filled(rect, Radius::CONTROL, theme.row_hover);
            }
            let ctx = ui.ctx();
            let chevron = entry.is_dir.then(|| {
                ctx.animate_bool_with_time(
                    tree_id.with(("chevron", &entry.path)),
                    expanded,
                    Motion::secs(ctx, Motion::CHEVRON),
                )
            });
            let family = file_icons::family(&entry.name, entry.is_dir);
            let loading = entry.is_dir && view.pending.contains(&entry.path);
            let look = RowLook {
                depth,
                chevron,
                icon: Some((file_icons::icon(family, expanded), file_icons::tint(family, theme))),
                name: &entry.name,
                color: if entry.is_hidden() { theme.text_secondary } else { theme.text },
                badge: loading.then_some(("\u{2026}", theme.text_tertiary)),
            };
            paint_guides(painter, theme, rect, depth);
            paint_row(painter, theme, rect, &look);
        }
        if response.double_clicked() && entry.is_dir {
            out.push(Intent::Navigate(entry.path.clone()));
        } else if response.clicked() {
            out.push(Intent::Select(entry.path.clone()));
            out.push(if entry.is_dir { Intent::Toggle(entry.path.clone()) } else { Intent::Open(entry.path.clone()) });
        }
        let owner = egui::Id::unique(("remote_explorer.entry_menu", &entry.path));
        if response.secondary_clicked() {
            out.push(Intent::Select(entry.path.clone()));
            menu(ui, entry, owner);
        }
        if let Some(intent) = ActionMenu::<Intent>::take(ui.ctx(), owner) {
            out.push(intent);
        }
        if expanded {
            self.list(ui, &entry.path, depth + 1, out, placed);
        }
    }
}

fn menu(ui: &Ui, entry: &Entry, owner: egui::Id) {
    let path = &entry.path;
    let mut menu = ActionMenu::new();
    if entry.is_dir {
        menu.action("Browse Folder", Intent::Browse(path.clone()));
        menu.action("Open in Terminal", Intent::Cd(path.clone()));
    } else {
        menu.action("Open", Intent::Open(path.clone()));
        menu.action("Open Externally", Intent::OpenExternal(path.clone()));
    }
    menu.action("Download", Intent::Download(path.clone()));
    menu.separator();
    menu.action("Copy Path", Intent::Copy(path.clone()));
    menu.action("Paste Path to Terminal", Intent::PastePath(path.clone()));
    menu.action("Reference in AI", Intent::Reference(path.clone()));
    menu.separator();
    let parent = if entry.is_dir { path.clone() } else { crate::model::parent(path) };
    menu.action("New File…", Intent::StartCreate { parent: parent.clone(), dir: false });
    menu.action("New Folder…", Intent::StartCreate { parent: parent.clone(), dir: true });
    menu.action("Rename…", Intent::StartRename(path.clone()));
    menu.action("Duplicate", Intent::Duplicate(path.clone()));
    menu.add(paste_item(), Intent::PasteFiles(parent));
    menu.action("Delete…", Intent::AskDelete(path.clone()));
    menu.separator();
    menu.action("Refresh", Intent::Refresh);
    menu.show(ui.ctx(), owner);
}

fn paste_item() -> MenuItem {
    MenuItem::new("", "Paste").shortcut("Primary+V")
}

/// The id the empty space's menu answers to.
pub fn root_menu_owner() -> egui::Id {
    egui::Id::unique("remote_explorer.root_menu")
}

/// The menu of the empty space below the rows, for the folder itself.
pub fn root_menu(ui: &Ui, root: &str) {
    let mut menu = ActionMenu::new();
    menu.action("New File…", Intent::StartCreate { parent: root.into(), dir: false });
    menu.action("New Folder…", Intent::StartCreate { parent: root.into(), dir: true });
    menu.add(paste_item(), Intent::PasteFiles(root.into()));
    menu.separator();
    menu.action("Copy Path", Intent::Copy(root.into()));
    menu.action("Paste Path to Terminal", Intent::PastePath(root.into()));
    menu.separator();
    menu.action("Refresh", Intent::Refresh);
    menu.show(ui.ctx(), root_menu_owner());
}

/// Up, back, forward, the path label and refresh.
/// Where the navigation bar stands.
pub struct Nav<'a> {
    pub label: &'a str,
    pub root: &'a str,
    pub can_back: bool,
    pub can_forward: bool,
    pub detached: bool,
}

pub fn nav_bar(ui: &mut Ui, theme: &Theme, nav: &Nav, out: &mut Vec<Intent>) {
    let Nav { label, root, can_back, can_forward, detached } = *nav;
    ui::toolbar(ui, |ui| {
        let mut nav = |ui: &mut Ui, enabled: bool, icon: Icon, tip: &str, intent: Intent| {
            if ui.add_enabled_ui(enabled, |ui| ui::action(ui, icon, tip)).inner.clicked() {
                out.push(intent);
            }
        };
        nav(ui, can_back, Icon::ChevronLeft, "Back", Intent::Back);
        nav(ui, can_forward, Icon::ChevronRight, "Forward", Intent::Forward);
        let has_parent = crate::model::parent(root) != root;
        nav(ui, has_parent, Icon::ArrowUp, "Parent folder", Intent::Up);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if detached {
                nav(ui, true, Icon::Locate, "Back to the terminal folder", Intent::Attach);
                nav(ui, true, Icon::SquareTerminal, "Change the terminal to this folder", Intent::Cd(root.into()));
            }
            ui.add_space(Space::XS);
            let color = if detached { theme.accent } else { theme.text_secondary };
            ui.add(egui::Label::new(Type::Body.rich(label).color(color)).truncate()).on_hover_text(root);
        });
    });
}

/// The connecting screen stays blank this long, so a fast listing does not
/// flash it.
const SHOW_CONNECTING_AFTER: Duration = Duration::from_millis(400);
/// From here on the screen counts the seconds and says what the connection needs.
const SLOW_AFTER: Duration = Duration::from_secs(4);

/// A spinner, the host and what the explorer waits for; once it is slow, the
/// elapsed seconds and what the connection needs.
pub fn connecting(ui: &mut Ui, theme: &Theme, session: &RemoteSessionType, elapsed: Duration) {
    if elapsed < SHOW_CONNECTING_AFTER {
        ui.ctx().request_repaint_after(SHOW_CONNECTING_AFTER - elapsed);
        return;
    }
    let step = session.connecting_step();
    let body = if elapsed < SLOW_AFTER {
        format!("{step}…")
    } else {
        format!("{step}… {}s\n{}", elapsed.as_secs(), session.access_hint())
    };
    let title = format!("Connecting to {}", session.display_name());
    ui::EmptyState::loading(&title).body(&body).show(ui, theme);
    ui.ctx().request_repaint_after(Duration::from_secs(1));
}

pub fn failed(ui: &mut Ui, theme: &Theme, session: &RemoteSessionType, out: &mut Vec<Intent>) {
    let title = format!("Could not connect to {}", session.display_name());
    let state = ui::EmptyState::new(Icon::Server, &title).error().body(session.access_hint());
    if state.action_icon("Retry", Icon::RefreshCw).show(ui, theme).action {
        out.push(Intent::Retry);
    }
}

pub fn toast(ui: &mut Ui, theme: &Theme, toast: &Toast, out: &mut Vec<Intent>) {
    egui::Frame::new().fill(theme.highlight).corner_radius(Radius::SM).inner_margin(Space::SM).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let color = if toast.error { theme.red } else { theme.foreground };
            ui.label(Type::Body.rich(toast.text.as_str()).color(color));
            if !toast.reveal.is_empty() && ui.add(Button::plain("Show in Finder").size(ButtonSize::Sm)).clicked() {
                out.push(Intent::Reveal(toast.reveal.clone()));
            }
            if ui::tool_button(ui, Icon::X, "Dismiss").clicked() {
                out.push(Intent::DismissToast);
            }
        });
    });
    ui.add_space(Space::XS);
}

pub fn prompt(ui: &mut Ui, theme: &Theme, prompt: &mut Prompt, out: &mut Vec<Intent>) {
    egui::Frame::new().fill(theme.highlight).corner_radius(Radius::SM).inner_margin(Space::SM).show(ui, |ui| {
        ui.label(RichText::new(prompt.title()).strong().color(theme.foreground));
        let detail = prompt.detail();
        if !detail.is_empty() {
            ui.label(Type::Caption.rich(detail).color(theme.text_secondary));
        }
        let edit = ui.add(egui::TextEdit::singleline(&mut prompt.text).desired_width(f32::INFINITY));
        boo_plugin::style::focus_ring(ui, &edit);
        if prompt.focus {
            edit.request_focus();
            prompt.focus = false;
        }
        let submit = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.horizontal(|ui| {
            if ui.add(Button::primary(prompt.button()).size(ButtonSize::Sm)).clicked() || submit {
                out.push(Intent::SubmitPrompt);
            } else if ui.add(Button::secondary("Cancel").size(ButtonSize::Sm)).clicked()
                || ui.input(|i| i.key_pressed(Key::Escape))
            {
                out.push(Intent::CancelPrompt);
            }
        });
    });
    ui.add_space(Space::XS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_goes_into_the_folder_under_the_pointer() {
        let line = |i: usize, depth, folder| Placed { top: i as f32 * ROW, depth, folder };
        // a/ (b/ (note), x), y
        let placed = [
            line(0, 0, Some("/r/a")),
            line(1, 1, Some("/r/a/b")),
            line(2, 2, None),
            line(3, 1, None),
            line(4, 0, None),
        ];
        let at = |i: usize| drop_folder(&placed, (i as f32 + 0.5) * ROW);
        assert_eq!(at(0), Some(("/r/a", 0.0, 4.0 * ROW)));
        assert_eq!(at(1), Some(("/r/a/b", ROW, 3.0 * ROW)));
        assert_eq!(at(2), at(1), "a note belongs to its folder");
        assert_eq!(at(3), at(0), "a file means the folder it is in");
        assert_eq!(at(4), None, "the root");
        assert_eq!(at(5), None, "below the rows");
    }
}
