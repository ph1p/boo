//! The sidebar's widgets. They only draw and report what the user did as
//! [`Intent`]s; the plugin carries them out after the frame's drawing.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use boo_core::remote::RemoteSessionType;
use boo_plugin::egui::{self, vec2, Color32, Key, RichText, Sense, Stroke, StrokeKind, Ui};
use boo_plugin::menu::ActionMenu;
use boo_plugin::style::{Button, ButtonSize, Icon, IconSize, Motion, Radius, Space, Type};
use boo_plugin::tree_row::{paint_guides, paint_note, paint_row, RowLook, HAIRLINE, ROW};
use boo_plugin::{file_icons, ui, Theme};

use crate::model::Entry;

/// Something the user asked for this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    Select(String),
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
    StartRename(String),
    StartCreate {
        parent: String,
        dir: bool,
    },
    StartDelete(String),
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
    Delete { path: String },
    Replace { sources: Vec<String>, dest: String, existing: Vec<String> },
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

    /// The question; for [`PromptKind::Replace`] Swift's alert text.
    pub fn title(&self) -> String {
        match &self.kind {
            PromptKind::Rename { .. } => "Rename".into(),
            PromptKind::Create { dir: true, .. } => "New Folder".into(),
            PromptKind::Create { dir: false, .. } => "New File".into(),
            PromptKind::Delete { path } => {
                format!("Delete \u{201C}{}\u{201D} on the remote host?", crate::model::last_component(path))
            }
            PromptKind::Replace { existing, .. } if existing.len() == 1 => {
                format!("\u{201C}{}\u{201D} already exists on the remote host. Replace it?", existing[0])
            }
            PromptKind::Replace { existing, .. } => {
                format!("{} items already exist on the remote host. Replace them?", existing.len())
            }
        }
    }

    fn detail(&self) -> &'static str {
        match self.kind {
            PromptKind::Delete { .. } => "This can't be undone.",
            PromptKind::Replace { .. } => "Replacing overwrites the remote copies. This can't be undone.",
            PromptKind::Create { .. } => "A path like a/b/c.txt creates the folders too.",
            PromptKind::Rename { .. } => "",
        }
    }

    fn has_text(&self) -> bool {
        matches!(self.kind, PromptKind::Rename { .. } | PromptKind::Create { .. })
    }

    fn button(&self) -> &'static str {
        match self.kind {
            PromptKind::Rename { .. } => "Rename",
            PromptKind::Create { .. } => "Create",
            PromptKind::Delete { .. } => "Delete",
            PromptKind::Replace { .. } => "Replace",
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
    /// Files are being dragged over the window.
    pub dragging_files: bool,
}

/// The rows under `dir`, folders expanded recursively, drawn like the local
/// file tree. `drop_target` gets the folder under the pointer while files
/// are dragged in.
pub fn tree(
    ui: &mut Ui,
    theme: &Theme,
    view: &TreeView,
    dir: &str,
    out: &mut Vec<Intent>,
    drop_target: &mut Option<String>,
) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let tree_id = ui.make_persistent_id("boo.remote-explorer.rows");
        let rows = Rows { theme, view, tree_id };
        rows.list(ui, dir, 0, out, drop_target);
    });
}

/// A placeholder line inside an open folder.
fn note(ui: &mut Ui, theme: &Theme, depth: usize, text: &str, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_guides(ui.painter(), theme, rect, depth);
        paint_note(ui.painter(), rect, depth, text, color);
    }
}

/// What every row of one frame's tree draws from.
struct Rows<'a> {
    theme: &'a Theme,
    view: &'a TreeView<'a>,
    tree_id: egui::Id,
}

impl Rows<'_> {
    fn list(&self, ui: &mut Ui, dir: &str, depth: usize, out: &mut Vec<Intent>, drop_target: &mut Option<String>) {
        let (theme, view) = (self.theme, self.view);
        match view.listings.get(dir) {
            None => note(ui, theme, depth, "Loading\u{2026}", theme.text_tertiary),
            Some(None) => note(ui, theme, depth, "Cannot be read", theme.error),
            Some(Some(entries)) => {
                let visible: Vec<&Entry> = entries.iter().filter(|e| view.show_hidden || !e.is_hidden()).collect();
                if visible.is_empty() {
                    if depth == 0 {
                        ui::empty(ui, theme, "Empty folder");
                    } else {
                        note(ui, theme, depth, "Empty", theme.text_tertiary);
                    }
                }
                for entry in visible {
                    self.entry_row(ui, entry, depth, out, drop_target);
                }
            }
        }
    }

    fn entry_row(
        &self,
        ui: &mut Ui,
        entry: &Entry,
        depth: usize,
        out: &mut Vec<Intent>,
        drop_target: &mut Option<String>,
    ) {
        let (theme, view, tree_id) = (self.theme, self.view, self.tree_id);
        let expanded = entry.is_dir && view.expanded.contains(&entry.path);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
        let response = response.on_hover_text_at_pointer(&entry.path);
        let dropping = entry.is_dir && view.dragging_files && response.contains_pointer();
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            if view.selected == Some(entry.path.as_str()) {
                painter.rect_filled(rect, Radius::CONTROL, theme.tab_active);
            } else if response.hovered() {
                painter.rect_filled(rect, Radius::CONTROL, theme.row_hover);
            }
            if dropping {
                let ring = Stroke::new(HAIRLINE, theme.accent);
                painter.rect_stroke(rect, Radius::CONTROL, ring, StrokeKind::Inside);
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
        if dropping {
            *drop_target = Some(entry.path.clone());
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
            self.list(ui, &entry.path, depth + 1, out, drop_target);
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
    menu.action("New Folder…", Intent::StartCreate { parent, dir: true });
    menu.action("Rename…", Intent::StartRename(path.clone()));
    menu.action("Duplicate", Intent::Duplicate(path.clone()));
    menu.action("Delete…", Intent::StartDelete(path.clone()));
    menu.separator();
    menu.action("Refresh", Intent::Refresh);
    menu.show(ui.ctx(), owner);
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
    state_screen(ui, theme, &format!("Connecting to {}", session.display_name()), &body, |ui| {
        ui.add(egui::Spinner::new().size(IconSize::HERO).color(theme.text_tertiary));
    });
    ui.ctx().request_repaint_after(Duration::from_secs(1));
}

pub fn failed(ui: &mut Ui, theme: &Theme, session: &RemoteSessionType, out: &mut Vec<Intent>) {
    let title = format!("Could not connect to {}", session.display_name());
    state_screen(ui, theme, &title, session.access_hint(), |ui| {
        let glyph = RichText::new(Icon::Server.char().to_string()).font(Icon::font(IconSize::HERO));
        ui.label(glyph.color(theme.text_tertiary));
    });
    ui.add_space(Space::MD);
    ui.vertical_centered(|ui| {
        if ui.add(Button::primary("Retry").icon(Icon::RefreshCw)).clicked() {
            out.push(Intent::Retry);
        }
    });
}

/// The styleguide empty state with any hero: centred, a `BodyStrong` title
/// and a wrapped `Caption` body.
fn state_screen(ui: &mut Ui, theme: &Theme, title: &str, body: &str, hero: impl FnOnce(&mut Ui)) {
    ui.add_space(Space::XL);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = Space::XS;
        hero(ui);
        ui.add_space(Space::XS);
        ui.add(egui::Label::new(Type::BodyStrong.rich(title).color(theme.text)).wrap());
        ui.add(egui::Label::new(Type::Caption.rich(body).color(theme.text_secondary)).wrap());
    });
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
        let mut submit = false;
        if prompt.has_text() {
            let edit = ui.add(egui::TextEdit::singleline(&mut prompt.text).desired_width(f32::INFINITY));
            boo_plugin::style::focus_ring(ui, &edit);
            if prompt.focus {
                edit.request_focus();
                prompt.focus = false;
            }
            submit = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        }
        ui.horizontal(|ui| {
            let danger = matches!(prompt.kind, PromptKind::Delete { .. } | PromptKind::Replace { .. });
            let confirm = if danger {
                Button::destructive(prompt.button()).confirming(true)
            } else {
                Button::primary(prompt.button())
            };
            if ui.add(confirm.size(ButtonSize::Sm)).clicked() || submit {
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
    fn replace_prompt_text_matches_swift() {
        let one =
            Prompt::new(PromptKind::Replace { sources: vec![], dest: "/d".into(), existing: vec!["a.txt".into()] }, "");
        assert_eq!(one.title(), "\u{201C}a.txt\u{201D} already exists on the remote host. Replace it?");
        let many = Prompt::new(
            PromptKind::Replace { sources: vec![], dest: "/d".into(), existing: vec!["a".into(), "b".into()] },
            "",
        );
        assert_eq!(many.title(), "2 items already exist on the remote host. Replace them?");
        assert_eq!(many.detail(), "Replacing overwrites the remote copies. This can't be undone.");
    }
}
