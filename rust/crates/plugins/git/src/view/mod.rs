//! The git sidebar panel: thin egui over a [`Snapshot`]. Drawing never acts
//! on the app; it returns [`Intent`]s the plugin carries out.
//!
//! Layout, top to bottom: a "Git" headline with the remote buttons; a
//! header card with the branch chip and its sync pills (ahead, behind or
//! synced), the last commit and the remotes; the commit box; then
//! collapsible sections (staged, changes, untracked, branches, stashes,
//! recent commits). Change sections keep their bulk action in view; file
//! rows show theirs on hover; right-click menus keep the full list.

use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;
use std::time::{Duration, Instant};

use boo_plugin::egui::text::TextWrapping;
use boo_plugin::egui::{
    self, pos2, text::LayoutJob, vec2, Align2, Color32, Galley, Key, Painter, Rect, Response, RichText, Sense, Stroke,
    Ui,
};
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{
    paint_icon, paint_icon_rotated, Button, ButtonColors, ButtonSize, ButtonState, ButtonVariant, Icon, IconSize,
    Motion, Radius, Size, Space, Type, UserFont,
};
use boo_plugin::ui::{tree_row_with, RowExtras};
use boo_plugin::Theme;

use crate::branch_picker::{self, PickerState};
use crate::fetch::{Action, Snapshot};
use crate::model::{self, FileChange, Section, Status};

mod sections;
#[cfg(test)]
mod tests;

use sections::*;

/// Room for the Create button beside the new branch field.
const CREATE_BUTTON_WIDTH: f32 = 64.0;
/// The side of an action button inside a row.
const ACTION_SIDE: f32 = Size::CONTROL_SM - Space::XS;
/// The narrowest width the branch chip shrinks to.
const MIN_DIR_WIDTH: f32 = 24.0;
/// How long "Copied!" replaces the last commit after a click.
const COPIED_FOR: Duration = Duration::from_millis(1500);

/// Extensions drawn with the code file icon.
const CODE_EXTENSIONS: &[&str] = &[
    "c", "cc", "cpp", "cs", "css", "go", "h", "hpp", "html", "java", "js", "json", "jsx", "kt", "lua", "m", "php",
    "py", "rb", "rs", "scss", "sh", "swift", "toml", "ts", "tsx", "vue", "xml", "yaml", "yml", "zig", "zsh",
];

/// What a click in the panel asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    Refresh,
    Run(Action),
    ShowDiff(FileChange, Section),
    /// Relative to the repository root.
    OpenFile(String),
    Copy(String),
    /// Relative to the repository root.
    Reveal(String),
    OpenUrl(String),
    /// `git show <hash>` in a new tab.
    ShowCommit(String),
    Push,
    Pull,
    Fetch,
}

/// What a context-menu item does once chosen.
#[derive(Clone)]
enum Pick {
    Intent(Intent),
    Confirm(Confirm),
}

/// Applies a chosen menu item; menus without confirmations pass no state.
fn apply_pick(pick: Pick, state: Option<&mut ViewState>, out: &mut Vec<Intent>) {
    match pick {
        Pick::Intent(intent) => out.push(intent),
        Pick::Confirm(confirm) => {
            if let Some(state) = state {
                state.confirm = Some(confirm);
            }
        }
    }
}

/// A destructive action waiting for a yes.
#[derive(Clone, Debug, PartialEq)]
pub struct Confirm {
    pub title: String,
    pub detail: String,
    pub button: String,
    pub action: Action,
}

/// Panel state that lives across frames.
pub struct ViewState {
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
    pub branches: bool,
    pub stashes: bool,
    pub log: bool,
    pub message: String,
    /// The next commit amends the last one (`commit --amend`).
    pub amend: bool,
    pub new_branch: String,
    /// Asked by a click; the plugin hands it to the host dialog.
    pub confirm: Option<Confirm>,
    pub copied_at: Option<Instant>,
    /// Focus the commit box on the next frame.
    pub focus_commit: bool,
    /// The branch picker the branch chip opens.
    pub picker: PickerState,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            staged: true,
            unstaged: true,
            untracked: true,
            branches: false,
            stashes: false,
            log: false,
            message: String::new(),
            amend: false,
            new_branch: String::new(),
            confirm: None,
            copied_at: None,
            focus_commit: false,
            picker: PickerState::default(),
        }
    }
}

/// The commit action for `message`, `None` when there is nothing to commit.
/// An amend needs a commit to amend but no staged files (it can reword).
pub fn commit_action(snapshot: &Snapshot, message: &str, amend: bool) -> Option<Action> {
    let message = message.trim();
    if message.is_empty() {
        return None;
    }
    if amend {
        return (!snapshot.log.is_empty()).then(|| Action::git("Amend", &["commit", "--amend", "-m", message]));
    }
    (snapshot.status.staged_count() > 0).then(|| Action::git("Commit", &["commit", "-m", message]))
}

/// The commit button's label.
fn commit_label(staged: usize, amend: bool) -> String {
    match (amend, staged) {
        (true, _) => "Amend".to_string(),
        (false, 0) => "Commit".to_string(),
        (false, 1) => "Commit 1 file".to_string(),
        (false, n) => format!("Commit {n} files"),
    }
}

/// Why the commit button is (not) enabled.
fn commit_tip(staged: usize, amend: bool, has_message: bool, has_commits: bool) -> String {
    let hint = shortcut_hint();
    if amend && !has_commits {
        "No commit to amend yet".to_string()
    } else if !amend && staged == 0 {
        "Stage changes first".to_string()
    } else if !has_message {
        "Write a commit message first".to_string()
    } else if amend {
        format!("Amend the last commit ({hint})")
    } else {
        format!("Commit the staged changes ({hint})")
    }
}

/// The commit shortcut as the platform writes it.
fn shortcut_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "\u{2318}\u{21B5}"
    } else {
        "Ctrl+\u{21B5}"
    }
}

/// What a sync pill in the branch header means; picks its color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncTone {
    /// Commits to push.
    Ahead,
    /// Commits to pull.
    Behind,
    /// Nothing to do: level with the upstream.
    Quiet,
    /// Needs a look: no upstream, or a detached head.
    Attention,
}

/// One pill right of the branch chip: an icon, a short text and a tooltip.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SyncPart {
    icon: Icon,
    text: String,
    tone: SyncTone,
    tip: String,
}

/// How the branch stands against its upstream, as the header's pills:
/// `↑2` and `↓1` when it moved, one quiet "Synced" when level, or a note
/// when there is nothing to compare with.
fn sync_parts(status: &Status) -> Vec<SyncPart> {
    let part = |icon, text: String, tone, tip: String| SyncPart { icon, text, tone, tip };
    if status.detached {
        return vec![part(Icon::CircleDot, "Detached".into(), SyncTone::Attention, "HEAD is not on a branch".into())];
    }
    let Some(up) = &status.upstream else {
        let tip = "No upstream: Push publishes this branch".to_string();
        return vec![part(Icon::Cloud, "Not published".into(), SyncTone::Attention, tip)];
    };
    let mut parts = Vec::new();
    if status.ahead > 0 {
        let tip = format!("{} to push to {up}", plural(status.ahead, "commit"));
        parts.push(part(Icon::ArrowUp, status.ahead.to_string(), SyncTone::Ahead, tip));
    }
    if status.behind > 0 {
        let tip = format!("{} to pull from {up}", plural(status.behind, "commit"));
        parts.push(part(Icon::ArrowDown, status.behind.to_string(), SyncTone::Behind, tip));
    }
    if parts.is_empty() {
        parts.push(part(Icon::Check, "Synced".into(), SyncTone::Quiet, format!("Up to date with {up}")));
    }
    parts
}

fn sync_color(theme: &Theme, tone: SyncTone) -> Color32 {
    match tone {
        SyncTone::Ahead => theme.accent,
        SyncTone::Behind | SyncTone::Attention => theme.warning,
        SyncTone::Quiet => theme.text_tertiary,
    }
}

/// A section's title.
fn section_title(section: Section) -> &'static str {
    match section {
        Section::Staged => "Staged",
        Section::Unstaged => "Changes",
        Section::Untracked => "Untracked",
    }
}

/// What a status badge means; picks its color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
    Conflict,
    Other,
}

/// The letter and tone of a file's status badge.
fn badge(file: &FileChange) -> (char, Tone) {
    if file.conflict {
        return ('!', Tone::Conflict);
    }
    match file.status() {
        '?' => ('U', Tone::Untracked),
        'A' | 'C' => (file.status(), Tone::Added),
        'M' | 'T' => (file.status(), Tone::Modified),
        'D' => ('D', Tone::Deleted),
        'R' => ('R', Tone::Renamed),
        other => (other, Tone::Other),
    }
}

fn tone_color(theme: &Theme, tone: Tone) -> Color32 {
    match tone {
        Tone::Added | Tone::Untracked => theme.success,
        Tone::Modified => theme.warning,
        Tone::Deleted | Tone::Conflict => theme.error,
        Tone::Renamed => theme.info,
        Tone::Other => theme.text_secondary,
    }
}

/// The icon for a file by its name.
fn file_icon(name: &str) -> Icon {
    let ext = boo_plugin::files::extension(name);
    if boo_plugin::files::is_image(name) {
        Icon::FileImage
    } else if boo_plugin::files::is_markdown(name) || ext == "txt" {
        Icon::FileText
    } else if CODE_EXTENSIONS.contains(&ext.as_str()) {
        Icon::FileCode
    } else {
        Icon::File
    }
}

/// An action a file row offers on hover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowAction {
    OpenFile,
    Discard,
    Diff,
    Stage,
    Unstage,
}

impl RowAction {
    fn icon(self) -> Icon {
        match self {
            RowAction::OpenFile => Icon::FileText,
            RowAction::Discard => Icon::Undo,
            RowAction::Diff => Icon::Diff,
            RowAction::Stage => Icon::Plus,
            RowAction::Unstage => Icon::Minus,
        }
    }

    fn tip(self) -> &'static str {
        match self {
            RowAction::OpenFile => "Open file",
            RowAction::Discard => "Discard changes\u{2026}",
            RowAction::Diff => "Show diff",
            RowAction::Stage => "Stage",
            RowAction::Unstage => "Unstage",
        }
    }
}

/// The hover actions of a file row, left to right. A deleted file has
/// nothing to open.
fn row_actions(section: Section, deleted: bool) -> Vec<RowAction> {
    let mut actions = Vec::new();
    if !deleted {
        actions.push(RowAction::OpenFile);
    }
    match section {
        Section::Staged => actions.extend([RowAction::Diff, RowAction::Unstage]),
        Section::Unstaged => actions.extend([RowAction::Discard, RowAction::Diff, RowAction::Stage]),
        Section::Untracked => actions.push(RowAction::Stage),
    }
    actions
}

/// `count` action squares right to left from `right`, returned left to
/// right, vertically centered on `mid`.
fn action_rects(right: f32, mid: f32, count: usize) -> Vec<Rect> {
    let mut rects: Vec<Rect> = (0..count)
        .map(|i| {
            let r = right - i as f32 * (ACTION_SIDE + Space::XXS);
            Rect::from_min_max(pos2(r - ACTION_SIDE, mid - ACTION_SIDE / 2.0), pos2(r, mid + ACTION_SIDE / 2.0))
        })
        .collect();
    rects.reverse();
    rects
}

/// `text` on one line, cut with an ellipsis at `width`.
fn truncated(painter: &Painter, text: &str, font: egui::FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width.max(0.0));
    painter.layout_job(job)
}

/// An icon as text, for labels.
fn icon_text(icon: Icon, size: f32, color: Color32) -> RichText {
    RichText::new(icon.char().to_string()).font(Icon::font(size)).color(color)
}

/// An icon button painted inside a row; it takes clicks before the row.
fn inline_action(ui: &Ui, theme: &Theme, rect: Rect, id: egui::Id, icon: Icon, tip: &str) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    let ctx = ui.ctx();
    let state = ButtonState {
        hover: ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(ctx, Motion::HOVER)),
        press: ctx.animate_bool_with_time(
            id.with("press"),
            response.is_pointer_button_down_on(),
            Motion::secs(ctx, Motion::PRESS),
        ),
        ..ButtonState::REST
    };
    let colors = ButtonColors::resolve(ButtonVariant::Icon, theme, state);
    let painter = ui.painter();
    painter.rect_filled(rect, Radius::SM, colors.fill);
    paint_icon(painter, rect.center(), icon, IconSize::INLINE, colors.icon);
    if response.has_focus() {
        painter.rect_stroke(rect, Radius::SM, Stroke::new(2.0, theme.focus_ring), egui::StrokeKind::Outside);
    }
    response.on_hover_text(Type::Body.rich(tip)).clicked()
}

/// Inline actions right to left from `right`; returns the clicked index
/// and the left edge they take.
fn inline_actions(
    ui: &Ui,
    theme: &Theme,
    right: f32,
    mid: f32,
    key: &str,
    actions: &[(Icon, &str)],
) -> (Option<usize>, f32) {
    let rects = action_rects(right, mid, actions.len());
    let mut clicked = None;
    for (i, ((icon, tip), rect)) in actions.iter().zip(&rects).enumerate() {
        if inline_action(ui, theme, *rect, ui.scope_id().with(("git-action", key, i)), *icon, tip) {
            clicked = Some(i);
        }
    }
    (clicked, rects.first().map_or(right, |r| r.left()))
}

/// A full-width row of `height`; paints the hover fill.
fn allocate_row(ui: &mut Ui, theme: &Theme, height: f32) -> (Rect, Response, bool) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter().rect_filled(rect, Radius::CONTROL, theme.row_hover);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect, Radius::CONTROL, Stroke::new(2.0, theme.focus_ring), egui::StrokeKind::Inside);
    }
    (rect, response, hovered)
}

/// The left edge of row content under a section title (past its chevron).
fn row_indent(rect: Rect) -> f32 {
    rect.left() + Space::XS + IconSize::INLINE + Space::XS
}

/// A collapsible section header: a turning chevron, the title, a count
/// badge and bulk actions, on hover or, when `pinned`, always. Returns the
/// clicked bulk action.
#[allow(clippy::too_many_arguments)]
fn section_header(
    ui: &mut Ui,
    theme: &Theme,
    key: &str,
    title: &str,
    count: Option<usize>,
    open: &mut bool,
    bulk: &[(Icon, &str)],
    pinned: bool,
) -> Option<usize> {
    let (rect, response, hovered) = allocate_row(ui, theme, Size::TREE_ROW);
    let mid = rect.center().y;
    let painter = ui.painter().clone();
    let turn = ui.ctx().animate_bool_with_time(
        ui.scope_id().with(("git-section", key)),
        *open,
        Motion::secs(ui.ctx(), Motion::CHEVRON),
    );
    let mut x = rect.left() + Space::XS;
    let chevron = pos2(x + IconSize::INLINE / 2.0, mid);
    paint_icon_rotated(&painter, chevron, Icon::ChevronRight, IconSize::INLINE, turn * FRAC_PI_2, theme.text_secondary);
    x += IconSize::INLINE + Space::XS;

    let mut right = rect.right() - Space::XS;
    let mut clicked = None;
    if (hovered || pinned) && !bulk.is_empty() {
        let (hit, left) = inline_actions(ui, theme, right, mid, key, bulk);
        clicked = hit;
        right = left - Space::XS;
    }
    if let Some(count) = count.filter(|n| *n > 0) {
        let galley = painter.layout_no_wrap(count.to_string(), Type::CaptionStrong.font(), theme.text_secondary);
        let height = galley.size().y + Space::XXS;
        let width = (galley.size().x + Space::MD).max(height);
        let badge = Rect::from_min_size(pos2(right - width, mid - height / 2.0), vec2(width, height));
        painter.rect_filled(badge, height / 2.0, theme.control_fill);
        painter.galley(badge.center() - galley.size() / 2.0, galley, theme.text_secondary);
        right = badge.left() - Space::SM;
    }
    let title = truncated(&painter, title, Type::Section.font(), theme.text_secondary, right - x);
    painter.galley(pos2(x, mid - title.size().y / 2.0), title, theme.text_secondary);

    let response = response.on_hover_text(if *open { "Collapse" } else { "Expand" });
    if response.clicked() && clicked.is_none() {
        *open = !*open;
    }
    clicked
}

pub fn draw(
    ui: &mut Ui,
    theme: &Theme,
    snapshot: &Snapshot,
    state: &mut ViewState,
    busy: Option<&str>,
    error: Option<&str>,
    out: &mut Vec<Intent>,
) -> bool {
    let mut dismiss_error = false;
    boo_plugin::ui::card(ui, theme, |ui| {
        ui.spacing_mut().item_spacing.y = Space::XS;
        branch_line(ui, theme, snapshot, state, branch_picker::Busy { running: busy, error }, out);
        last_commit(ui, theme, snapshot, state);
        remotes(ui, theme, snapshot, out);
    });
    ui.add_space(Space::MD);

    if let Some(error) = error {
        dismiss_error = boo_plugin::ui::error_card(ui, theme, error, true);
        ui.add_space(Space::MD);
    }
    commit_box(ui, theme, snapshot, state, out);
    ui.add_space(Space::MD);
    changes(ui, theme, snapshot, state, out);
    ui.add_space(Space::SM);
    branches(ui, theme, snapshot, state, out);
    stashes(ui, theme, snapshot, state, out);
    log(ui, theme, snapshot, state, out);
    dismiss_error
}

/// A part of the panel a user can keep open as its own island.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Changes,
    Branches,
    Stashes,
    Log,
}

impl Part {
    pub const ALL: [Part; 4] = [Part::Changes, Part::Branches, Part::Stashes, Part::Log];

    pub fn id(self) -> &'static str {
        match self {
            Part::Changes => "changes",
            Part::Branches => "branches",
            Part::Stashes => "stashes",
            Part::Log => "log",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Part::Changes => "Changes",
            Part::Branches => "Branches",
            Part::Stashes => "Stashes",
            Part::Log => "Recent Commits",
        }
    }

    /// A Lucide name, for the island's header and tab.
    pub fn icon(self) -> &'static str {
        match self {
            Part::Changes => "file-diff",
            Part::Branches => "git-branch",
            Part::Stashes => "archive",
            Part::Log => "git-commit-horizontal",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|part| part.id() == id)
    }

    /// The section's open flag, for the parts that collapse as one.
    fn open(self, state: &mut ViewState) -> Option<&mut bool> {
        match self {
            Part::Changes => None,
            Part::Branches => Some(&mut state.branches),
            Part::Stashes => Some(&mut state.stashes),
            Part::Log => Some(&mut state.log),
        }
    }
}

/// Draws `part` alone, for its island. It shows open there whatever the
/// panel's section does, and leaves the panel's state as it was.
pub fn draw_part(
    ui: &mut Ui,
    theme: &Theme,
    snapshot: &Snapshot,
    state: &mut ViewState,
    part: Part,
    out: &mut Vec<Intent>,
) {
    ui.spacing_mut().item_spacing.y = Space::XS;
    let was = part.open(state).map(|open| std::mem::replace(open, true));
    match part {
        Part::Changes => changes(ui, theme, snapshot, state, out),
        Part::Branches => branches(ui, theme, snapshot, state, out),
        Part::Stashes => stashes(ui, theme, snapshot, state, out),
        Part::Log => log(ui, theme, snapshot, state, out),
    }
    if let (Some(was), Some(open)) = (was, part.open(state)) {
        *open = was;
    }
}
/// "Git" and the fetch, pull, push and refresh buttons.
pub fn title_bar(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, busy: Option<&str>, out: &mut Vec<Intent>) {
    let status = &snapshot.status;
    boo_plugin::ui::Header::new("Git").status(busy).show(ui, theme, |bar| {
        if bar.button(Icon::RefreshCw, "Refresh git status").clicked() {
            out.push(Intent::Refresh);
        }
        let push_tip = match &status.upstream {
            Some(up) if status.ahead > 0 => format!("Push {} to {up}", plural(status.ahead, "commit")),
            Some(up) => format!("Push ({up})"),
            None => "Push and set the upstream (git push -u)".to_string(),
        };
        if bar.toggle(Icon::ArrowUp, push_tip, status.ahead > 0).clicked() {
            out.push(Intent::Push);
        }
        let pull_tip = if status.behind > 0 {
            format!("Pull {}", plural(status.behind, "commit"))
        } else {
            "Pull (git pull)".to_string()
        };
        if bar.toggle(Icon::ArrowDown, pull_tip, status.behind > 0).clicked() {
            out.push(Intent::Pull);
        }
        if bar.button(Icon::Cloud, "Fetch (git fetch)").clicked() {
            out.push(Intent::Fetch);
        }
    });
}

fn plural(n: u32, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}
