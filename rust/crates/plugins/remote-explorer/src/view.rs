//! The sidebar's widgets. They only draw and report what the user did as
//! [`Intent`]s; the plugin carries them out after the frame's drawing.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Instant;

use boo_core::remote::RemoteSessionType;
use boo_plugin::egui::{self, Key, RichText, Ui};
use boo_plugin::menu::ActionMenu;
use boo_plugin::style::{Button, ButtonSize, Icon, Radius, Space, Type};
use boo_plugin::{ui, Theme};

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

const INDENT: f32 = 12.0;

/// The rows under `dir`, folders expanded recursively. `drop_target` gets
/// the folder under the pointer while files are dragged in.
pub fn tree(
    ui: &mut Ui,
    theme: &Theme,
    view: &TreeView,
    dir: &str,
    depth: usize,
    out: &mut Vec<Intent>,
    drop_target: &mut Option<String>,
) {
    let indent = depth as f32 * INDENT;
    match view.listings.get(dir) {
        None => note(ui, theme, indent, "Loading…"),
        Some(None) => note(ui, theme, indent, "Can't read this folder"),
        Some(Some(entries)) => {
            let visible: Vec<&Entry> = entries.iter().filter(|e| view.show_hidden || !e.is_hidden()).collect();
            if visible.is_empty() && depth == 0 {
                ui::empty(ui, theme, "Empty folder");
            }
            for entry in visible {
                entry_row(ui, theme, view, entry, depth, out, drop_target);
            }
        }
    }
}

fn note(ui: &mut Ui, theme: &Theme, indent: f32, text: &str) {
    ui.horizontal(|ui| {
        ui.add_space(indent + Space::XXL);
        ui.label(Type::Body.rich(text).color(theme.text_secondary));
    });
}

fn entry_row(
    ui: &mut Ui,
    theme: &Theme,
    view: &TreeView,
    entry: &Entry,
    depth: usize,
    out: &mut Vec<Intent>,
    drop_target: &mut Option<String>,
) {
    let expanded = entry.is_dir && view.expanded.contains(&entry.path);
    let icon = match (entry.is_dir, expanded) {
        (true, true) => Some(Icon::ChevronDown),
        (true, false) => Some(Icon::ChevronRight),
        (false, _) => None,
    };
    let selected = view.selected == Some(entry.path.as_str());
    let loading = entry.is_dir && view.pending.contains(&entry.path);
    let response = ui
        .horizontal(|ui| {
            ui.add_space(depth as f32 * INDENT);
            let icon_color = if entry.is_dir { theme.accent } else { theme.muted };
            ui::row_colored(ui, theme, icon, icon_color, &entry.name, if loading { "…" } else { "" }, selected)
        })
        .inner;
    if response.double_clicked() && entry.is_dir {
        out.push(Intent::Navigate(entry.path.clone()));
    } else if response.clicked() {
        out.push(Intent::Select(entry.path.clone()));
        out.push(if entry.is_dir { Intent::Toggle(entry.path.clone()) } else { Intent::Open(entry.path.clone()) });
    }
    if entry.is_dir && view.dragging_files && response.contains_pointer() {
        *drop_target = Some(entry.path.clone());
    }
    let owner = egui::Id::unique(("remote_explorer.entry_menu", &entry.path));
    if response.secondary_clicked() {
        menu(ui, entry, owner);
    }
    if let Some(intent) = ActionMenu::<Intent>::take(ui.ctx(), owner) {
        out.push(intent);
    }
    if expanded {
        tree(ui, theme, view, &entry.path, depth + 1, out, drop_target);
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
pub fn nav_bar(
    ui: &mut Ui,
    theme: &Theme,
    label: &str,
    can_back: bool,
    can_forward: bool,
    detached: bool,
    out: &mut Vec<Intent>,
) {
    ui::toolbar(ui, |ui| {
        let mut nav = |ui: &mut Ui, enabled: bool, icon: Icon, tip: &str, intent: Intent| {
            if ui.add_enabled_ui(enabled, |ui| ui::action(ui, icon, tip)).inner.clicked() {
                out.push(intent);
            }
        };
        nav(ui, can_back, Icon::ChevronLeft, "Back", Intent::Back);
        nav(ui, can_forward, Icon::ChevronRight, "Forward", Intent::Forward);
        nav(ui, true, Icon::ArrowUp, "Enclosing folder", Intent::Up);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if detached {
                nav(ui, true, Icon::House, "Back to the terminal folder", Intent::Attach);
            }
            ui.add_space(Space::XS);
            let color = if detached { theme.accent } else { theme.text_secondary };
            ui.add(egui::Label::new(Type::Body.rich(label).color(color)).truncate());
        });
    });
}

pub fn connecting(ui: &mut Ui, theme: &Theme, session: &RemoteSessionType) {
    ui.add_space(Space::LG);
    ui.vertical_centered(|ui| {
        ui.spinner();
        ui.label(RichText::new("Connecting to").color(theme.text_secondary));
        ui.label(RichText::new(session.display_name()).strong().color(theme.foreground));
        ui.label(Type::Body.rich(session.connecting_hint()).color(theme.text_secondary));
    });
}

pub fn failed(ui: &mut Ui, theme: &Theme, session: &RemoteSessionType, out: &mut Vec<Intent>) {
    ui.add_space(Space::LG);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new("Could not connect to").color(theme.text_secondary));
        ui.label(RichText::new(session.display_name()).strong().color(theme.foreground));
        ui.label(
            Type::Body.rich("File explorer requires key-based\nSSH auth or SSH agent.").color(theme.text_secondary),
        );
        if ui.add(Button::secondary("Retry").icon(Icon::RefreshCw)).clicked() {
            out.push(Intent::Retry);
        }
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
