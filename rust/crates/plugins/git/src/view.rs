//! The git sidebar panel: thin egui over a [`Snapshot`]. Drawing never acts
//! on the app; it returns [`Intent`]s the plugin carries out.
//!
//! Layout, top to bottom: a "Git" headline with the remote buttons, the
//! branch chip with ahead/behind counts, the last commit and remotes, the
//! commit box, then collapsible sections (staged changes, changes,
//! untracked, branches, stashes, recent commits). Rows show their actions
//! on hover; right-click menus keep the full list.

use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;
use std::time::{Duration, Instant};

use boo_plugin::egui::text::TextWrapping;
use boo_plugin::egui::{
    self, pos2, text::LayoutJob, vec2, Align2, Color32, Galley, Key, Painter, Rect, Response, RichText, Sense, Stroke,
    Ui,
};
use boo_plugin::style::{
    paint_icon, paint_icon_rotated, Button, ButtonColors, ButtonSize, ButtonState, ButtonVariant, Icon, IconSize,
    Motion, Radius, Size, Space, Type,
};
use boo_plugin::Theme;

use crate::branch_picker::{self, PickerState};
use crate::fetch::{Action, Snapshot};
use crate::model::{self, FileChange, Section, Status};

/// Room for the Create button beside the new branch field.
const CREATE_BUTTON_WIDTH: f32 = 64.0;
/// The side of an action button inside a row.
const ACTION_SIDE: f32 = Size::CONTROL_SM - Space::XS;
/// The narrowest parent path worth showing beside a file name.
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

/// `↑2 ↓1` in Lucide arrows, or `None` when the branch is level with its
/// upstream.
fn ahead_behind(status: &Status) -> Option<String> {
    model::ahead_behind(status.ahead, status.behind)
}

/// A section's title.
fn section_title(section: Section) -> &'static str {
    match section {
        Section::Staged => "Staged changes",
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

/// Splits `available` between a file name and its parent path: the name
/// first, the path in what is left after `gap`, dropped when too narrow.
fn fit_path(available: f32, name: f32, dir: f32, gap: f32) -> (f32, f32) {
    let available = available.max(0.0);
    let name = name.min(available);
    let rest = available - name - gap;
    let dir = if dir > 0.0 && rest >= MIN_DIR_WIDTH.min(dir) { dir.min(rest) } else { 0.0 };
    (name, dir)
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
/// badge and bulk actions on hover. Returns the clicked bulk action.
fn section_header(
    ui: &mut Ui,
    theme: &Theme,
    key: &str,
    title: &str,
    count: Option<usize>,
    open: &mut bool,
    bulk: &[(Icon, &str)],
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
    if hovered && !bulk.is_empty() {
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

/// What a plain list row shows.
struct ListRow<'a> {
    icon: Icon,
    icon_color: Color32,
    /// Monospaced, before the label (a short hash).
    prefix: &'a str,
    label: &'a str,
    /// Right-aligned and dim; hidden while the row shows its actions.
    detail: &'a str,
    strong: bool,
}

/// A [`Size::TREE_ROW`] row under a section; returns the row and the
/// clicked hover action.
fn list_row(
    ui: &mut Ui,
    theme: &Theme,
    row: &ListRow,
    key: &str,
    actions: &[(Icon, &str)],
) -> (Response, Option<usize>) {
    let (rect, response, hovered) = allocate_row(ui, theme, Size::TREE_ROW);
    let mid = rect.center().y;
    let painter = ui.painter().clone();
    let mut x = row_indent(rect);
    paint_icon(&painter, pos2(x + IconSize::STANDARD / 2.0, mid), row.icon, IconSize::STANDARD, row.icon_color);
    x += IconSize::STANDARD + Space::SM;

    let mut right = rect.right() - Space::SM;
    let mut clicked = None;
    if hovered && !actions.is_empty() {
        let (hit, left) = inline_actions(ui, theme, rect.right() - Space::XS, mid, key, actions);
        clicked = hit;
        right = left - Space::XS;
    } else if !row.detail.is_empty() {
        let detail = painter.layout_no_wrap(row.detail.to_string(), Type::Caption.font(), theme.text_secondary);
        let width = detail.size().x.min((right - x) / 2.0);
        let detail = truncated(&painter, row.detail, Type::Caption.font(), theme.text_secondary, width);
        painter.galley(pos2(right - detail.size().x, mid - detail.size().y / 2.0), detail, theme.text_secondary);
        right -= width + Space::MD;
    }
    if !row.prefix.is_empty() {
        let prefix = truncated(&painter, row.prefix, Type::MonoCaption.font(), theme.text_secondary, right - x);
        let width = prefix.size().x;
        painter.galley(pos2(x, mid - prefix.size().y / 2.0), prefix, theme.text_secondary);
        x += width + Space::SM;
    }
    let font = if row.strong { Type::BodyStrong.font() } else { Type::Body.font() };
    let label = truncated(&painter, row.label, font, theme.text, right - x);
    painter.galley(pos2(x, mid - label.size().y / 2.0), label, theme.text);
    (response, clicked)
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
    title_bar(ui, theme, snapshot, busy, out);
    branch_line(ui, theme, snapshot, state, branch_picker::Busy { running: busy, error }, out);
    last_commit(ui, theme, snapshot, state);
    remotes(ui, theme, snapshot, out);
    ui.add_space(Space::MD);

    if let Some(error) = error {
        dismiss_error = error_card(ui, theme, error);
        ui.add_space(Space::MD);
    }
    commit_box(ui, theme, snapshot, state, out);
    ui.add_space(Space::LG);
    changes(ui, theme, snapshot, state, out);
    ui.add_space(Space::SM);
    branches(ui, theme, snapshot, state, out);
    stashes(ui, theme, snapshot, state, out);
    log(ui, theme, snapshot, state, out);
    dismiss_error
}

/// "Git" and the fetch, pull, push and refresh buttons.
fn title_bar(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, busy: Option<&str>, out: &mut Vec<Intent>) {
    let status = &snapshot.status;
    ui.horizontal(|ui| {
        ui.set_min_height(Size::ICON_BUTTON);
        ui.label(Type::Headline.rich("Git").color(theme.text));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = Space::XXS;
            if ui.add(Button::icon_only(Icon::RefreshCw).tooltip("Refresh git status")).clicked() {
                out.push(Intent::Refresh);
            }
            let push_tip = match &status.upstream {
                Some(up) if status.ahead > 0 => format!("Push {} to {up}", plural(status.ahead, "commit")),
                Some(up) => format!("Push ({up})"),
                None => "Push and set the upstream (git push -u)".to_string(),
            };
            let push = Button::icon_only(Icon::ArrowUp).tooltip(push_tip).selected(status.ahead > 0);
            if ui.add(push).clicked() {
                out.push(Intent::Push);
            }
            let pull_tip = if status.behind > 0 {
                format!("Pull {}", plural(status.behind, "commit"))
            } else {
                "Pull (git pull)".to_string()
            };
            let pull = Button::icon_only(Icon::ArrowDown).tooltip(pull_tip).selected(status.behind > 0);
            if ui.add(pull).clicked() {
                out.push(Intent::Pull);
            }
            if ui.add(Button::icon_only(Icon::Cloud).tooltip("Fetch (git fetch)")).clicked() {
                out.push(Intent::Fetch);
            }
            if let Some(label) = busy {
                // What runs, spelled out: a bare spinner leaves the user
                // guessing which click it answers.
                ui.add_space(Space::XS);
                ui.add(
                    egui::Label::new(Type::Caption.rich(format!("{label}\u{2026}")).color(theme.text_secondary))
                        .truncate(),
                );
                ui.add(egui::Spinner::new().size(IconSize::INLINE).color(theme.text_secondary));
            }
        });
    });
}

fn plural(n: u32, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// The branch as a chip (a click opens the branch picker) and the counts to
/// push and pull.
fn branch_line(
    ui: &mut Ui,
    theme: &Theme,
    snapshot: &Snapshot,
    state: &mut ViewState,
    busy: branch_picker::Busy,
    out: &mut Vec<Intent>,
) {
    let status = &snapshot.status;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::SM;
        let counts = ahead_behind(status);
        let reserve = if counts.is_some() { Size::CONTROL_LG + Space::LG } else { 0.0 };
        let chip = branch_chip(ui, theme, &status.branch, ui.available_width() - reserve);
        let tip = match &status.upstream {
            Some(up) => format!("{} \u{2192} {up}\nClick to switch branches", status.branch),
            None => format!("{} (no upstream)\nClick to switch branches", status.branch),
        };
        let chip = chip.on_hover_text(tip);
        let picked = egui::Popup::from_toggle_button_response(&chip)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(branch_picker::frame(theme, ui.ctx()))
            .show(|ui| branch_picker::show(ui, theme, snapshot, &mut state.picker, busy));
        if let Some(action) = picked.and_then(|r| r.inner) {
            out.push(Intent::Run(action));
        }
        if let Some(counts) = counts {
            let tip = format!("{} to push, {} to pull", status.ahead, status.behind);
            // Caption, not mono: only the proportional family falls back to
            // the icon font that draws the arrows.
            ui.label(Type::Caption.rich(counts).color(theme.text_secondary)).on_hover_text(tip);
        }
    });
}

/// A pill with the branch icon and name in [`Type::MonoCaption`].
fn branch_chip(ui: &mut Ui, theme: &Theme, branch: &str, max_width: f32) -> Response {
    let height = Size::CONTROL_SM;
    let chrome = Space::MD + IconSize::INLINE + Space::XS + Space::MD;
    let name = ui.painter().layout_no_wrap(branch.to_string(), Type::MonoCaption.font(), theme.text);
    let width = (chrome + name.size().x).min(max_width.max(chrome + MIN_DIR_WIDTH));
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if ui.is_rect_visible(rect) {
        let hover =
            ui.ctx().animate_bool_with_time(response.id, response.hovered(), Motion::secs(ui.ctx(), Motion::HOVER));
        let fill = theme.control_fill.lerp_to_gamma(theme.hover_fill, hover);
        let painter = ui.painter();
        painter.rect_filled(rect, height / 2.0, fill);
        let mut x = rect.left() + Space::MD;
        paint_icon(
            painter,
            pos2(x + IconSize::INLINE / 2.0, rect.center().y),
            Icon::GitBranch,
            IconSize::INLINE,
            theme.accent,
        );
        x += IconSize::INLINE + Space::XS;
        let name = truncated(painter, branch, Type::MonoCaption.font(), theme.text, rect.right() - Space::MD - x);
        painter.galley(pos2(x, rect.center().y - name.size().y / 2.0), name, theme.text);
        if response.has_focus() {
            painter.rect_stroke(rect, height / 2.0, Stroke::new(2.0, theme.focus_ring), egui::StrokeKind::Outside);
        }
    }
    response
}

fn last_commit(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, state: &mut ViewState) {
    let Some(commit) = snapshot.last_commit() else { return };
    let copied = state.copied_at.is_some_and(|t| t.elapsed() < COPIED_FOR);
    if state.copied_at.is_some() && !copied {
        state.copied_at = None;
    }
    let (text, color) = if copied { ("Copied!".to_string(), theme.accent) } else { (commit, theme.text_secondary) };
    ui.add_space(Space::XS);
    let response = ui
        .add(egui::Label::new(Type::MonoCaption.rich(text).color(color)).truncate().sense(Sense::click()))
        .on_hover_text("Click to copy commit hash");
    if response.clicked() {
        if let Some(c) = snapshot.log.first() {
            ui.ctx().copy_text(c.short.clone());
            state.copied_at = Some(Instant::now());
        }
    }
    if copied {
        ui.ctx().request_repaint_after(Duration::from_millis(300));
    }
}

fn remotes(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, out: &mut Vec<Intent>) {
    for remote in &snapshot.remotes {
        let web = remote.web_url();
        let label = format!("{}  {}", remote.name, remote.host());
        let color = if web.is_some() { theme.accent } else { theme.text_secondary };
        let response = ui
            .add(egui::Label::new(Type::Caption.rich(label).color(color)).truncate().sense(Sense::click()))
            .on_hover_text(&remote.url);
        if let (true, Some(url)) = (response.clicked(), web) {
            out.push(Intent::OpenUrl(url));
        }
        response.context_menu(|ui| {
            if ui.button("Copy URL").clicked() {
                out.push(Intent::Copy(remote.url.clone()));
            }
        });
    }
}

/// The last failure on an error-tinted card; returns true when dismissed.
fn error_card(ui: &mut Ui, theme: &Theme, error: &str) -> bool {
    let mut dismiss = false;
    egui::Frame::new()
        .fill(theme.error.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0, theme.error.gamma_multiply(0.4)))
        .corner_radius(Radius::INNER)
        .inner_margin(Space::margin_xy(Space::MD, Space::SM))
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = Space::SM;
                ui.label(icon_text(Icon::CircleAlert, IconSize::STANDARD, theme.error));
                let width = ui.available_width() - Size::CONTROL_SM - Space::SM;
                ui.allocate_ui_with_layout(vec2(width, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.add(egui::Label::new(Type::Body.rich(error).color(theme.text)).wrap());
                });
                let close = Button::icon_only(Icon::X).square(Size::CONTROL_SM, IconSize::INLINE).tooltip("Dismiss");
                if ui.add(close).clicked() {
                    dismiss = true;
                }
            });
        });
    dismiss
}

fn commit_box(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, state: &mut ViewState, out: &mut Vec<Intent>) {
    let staged = snapshot.status.staged_count();
    let has_commits = !snapshot.log.is_empty();
    if !has_commits {
        state.amend = false;
    }
    let hint = if state.amend { "Message for the amended commit" } else { "Commit message" };
    let edit = ui.add(
        egui::TextEdit::multiline(&mut state.message)
            .hint_text(Type::Body.rich(hint).color(theme.text_tertiary))
            .font(Type::Body.font())
            .margin(Space::margin_xy(Space::MD, Space::SM))
            .desired_rows(3)
            .desired_width(f32::INFINITY),
    );
    if state.focus_commit {
        edit.request_focus();
        state.focus_commit = false;
    }
    let submit = edit.has_focus() && ui.input(|i| i.modifiers.command && i.key_pressed(Key::Enter));
    let action = commit_action(snapshot, &state.message, state.amend);
    let tip = commit_tip(staged, state.amend, !state.message.trim().is_empty(), has_commits);
    ui.add_space(Space::SM);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::XS;
        let width = ui.available_width() - Size::CONTROL - Space::XS;
        let commit = Button::primary(commit_label(staged, state.amend))
            .icon(Icon::Check)
            .shortcut(shortcut_hint())
            .min_width(width)
            .enabled(action.is_some())
            .tooltip(tip);
        let clicked = ui.add(commit).clicked();
        let amend_tip = match (has_commits, state.amend) {
            (false, _) => "No commit to amend yet",
            (true, true) => "Amending the last commit; click to make a new one",
            (true, false) => "Amend the last commit",
        };
        let amend = Button::icon_only(Icon::Pencil)
            .square(Size::CONTROL, IconSize::STANDARD)
            .selected(state.amend)
            .enabled(has_commits)
            .tooltip(amend_tip);
        if ui.add(amend).clicked() {
            state.amend = !state.amend;
        }
        if let (true, Some(action)) = (clicked || submit, action) {
            out.push(Intent::Run(action));
        }
    });
    if staged == 0 && !state.amend && snapshot.status.files.iter().any(|f| !f.is_staged()) {
        ui.add_space(Space::XXS);
        ui.label(Type::Caption.rich("Nothing staged yet").color(theme.text_tertiary));
    }
}

/// A calm, centred note for a clean working tree.
fn clean_state(ui: &mut Ui, theme: &Theme) {
    ui.add_space(Space::XL);
    ui.vertical_centered(|ui| {
        ui.label(icon_text(Icon::CircleCheck, IconSize::HERO, theme.text_tertiary));
        ui.add_space(Space::SM);
        ui.label(Type::BodyStrong.rich("Working tree clean").color(theme.text_secondary));
        ui.label(Type::Caption.rich("No changes to commit").color(theme.text_tertiary));
    });
    ui.add_space(Space::XL);
}

fn changes(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, state: &mut ViewState, out: &mut Vec<Intent>) {
    let status = &snapshot.status;
    if status.files.is_empty() {
        clean_state(ui, theme);
        return;
    }
    for section in [Section::Staged, Section::Unstaged, Section::Untracked] {
        let files: Vec<&FileChange> = status.in_section(section).collect();
        if files.is_empty() {
            continue;
        }
        let bulk: (Icon, &str) = match section {
            Section::Staged => (Icon::Minus, "Unstage all"),
            Section::Unstaged => (Icon::Plus, "Stage all modified files"),
            Section::Untracked => (Icon::Plus, "Stage all untracked files"),
        };
        let open = match section {
            Section::Staged => &mut state.staged,
            Section::Unstaged => &mut state.unstaged,
            Section::Untracked => &mut state.untracked,
        };
        let key = format!("{section:?}");
        if section_header(ui, theme, &key, section_title(section), Some(files.len()), open, &[bulk]).is_some() {
            out.push(Intent::Run(match section {
                Section::Staged => Action::git("Unstage all", &["restore", "--staged", "--", "."]),
                Section::Unstaged => Action::git("Stage all", &["add", "-u"]),
                Section::Untracked => {
                    let mut args = vec!["add", "--"];
                    args.extend(files.iter().map(|f| f.path.as_str()));
                    Action::git("Stage untracked", &args)
                }
            }));
        }
        if !*open {
            continue;
        }
        for file in files {
            file_row(ui, theme, file, section, state, out);
        }
        ui.add_space(Space::XS);
    }
}

fn discard_confirm(file: &FileChange) -> Confirm {
    Confirm {
        title: format!("Discard changes to {}?", file.path),
        detail: "This cannot be undone.".into(),
        button: "Discard".into(),
        action: Action::git("Discard", &["checkout", "--", &file.path]),
    }
}

/// A file: its icon, name and dim parent path, a status badge, and its
/// actions on hover.
fn file_row(
    ui: &mut Ui,
    theme: &Theme,
    file: &FileChange,
    section: Section,
    state: &mut ViewState,
    out: &mut Vec<Intent>,
) {
    let (rect, response, hovered) = allocate_row(ui, theme, Size::TREE_ROW);
    let mid = rect.center().y;
    let painter = ui.painter().clone();
    let stage = |f: &FileChange| Action::git("Stage", &["add", "--", &f.path]);
    let unstage = |f: &FileChange| Action::git("Unstage", &["restore", "--staged", "--", &f.path]);

    let mut x = row_indent(rect);
    let deleted = file.status() == 'D';
    let name_color = if deleted { theme.text_secondary } else { theme.text };
    paint_icon(
        &painter,
        pos2(x + IconSize::STANDARD / 2.0, mid),
        file_icon(file.name()),
        IconSize::STANDARD,
        theme.text_secondary,
    );
    x += IconSize::STANDARD + Space::SM;

    // The status badge, right-aligned.
    let (letter, tone) = badge(file);
    let color = tone_color(theme, tone);
    let letter = painter.layout_no_wrap(letter.to_string(), Type::CaptionStrong.font(), color);
    let side = letter.size().y.max(letter.size().x + Space::XS);
    let badge_rect = Rect::from_center_size(pos2(rect.right() - Space::SM - side / 2.0, mid), vec2(side, side));
    painter.rect_filled(badge_rect, Radius::SM, color.gamma_multiply(0.16));
    painter.galley(badge_rect.center() - letter.size() / 2.0, letter, color);
    let mut right = badge_rect.left() - Space::SM;

    let mut action_clicked = false;
    if hovered {
        let actions = row_actions(section, deleted);
        let marks: Vec<(Icon, &str)> = actions.iter().map(|a| (a.icon(), a.tip())).collect();
        let key = format!("{section:?}{}", file.path);
        let (hit, left) = inline_actions(ui, theme, right + Space::XS, mid, &key, &marks);
        right = left - Space::XS;
        if let Some(i) = hit {
            action_clicked = true;
            match actions[i] {
                RowAction::OpenFile => out.push(Intent::OpenFile(file.path.clone())),
                RowAction::Discard => state.confirm = Some(discard_confirm(file)),
                RowAction::Diff => out.push(Intent::ShowDiff(file.clone(), section)),
                RowAction::Stage => out.push(Intent::Run(stage(file))),
                RowAction::Unstage => out.push(Intent::Run(unstage(file))),
            }
        }
    }

    let name_w = painter.layout_no_wrap(file.name().to_string(), Type::Body.font(), name_color).size().x;
    let dir_w = painter.layout_no_wrap(file.dir().to_string(), Type::Caption.font(), theme.text_secondary).size().x;
    let (name_w, dir_w) = fit_path(right - x, name_w, dir_w, Space::SM);
    let name = truncated(&painter, file.name(), Type::Body.font(), name_color, name_w);
    let name_size = name.size();
    painter.galley(pos2(x, mid - name_size.y / 2.0), name, name_color);
    if deleted {
        let y = mid + Space::XXS / 2.0;
        painter.hline(x..=x + name_size.x, y, Stroke::new(1.0, name_color));
    }
    if dir_w > 0.0 {
        let dir = truncated(&painter, file.dir(), Type::Caption.font(), theme.text_secondary, dir_w);
        painter.galley(pos2(x + name_size.x + Space::SM, mid - dir.size().y / 2.0), dir, theme.text_secondary);
    }

    let tip = match &file.orig_path {
        Some(orig) => format!("{orig} \u{2192} {}", file.path),
        None => file.path.clone(),
    };
    let response = response.on_hover_text(tip);
    if response.clicked() && !action_clicked {
        out.push(Intent::ShowDiff(file.clone(), section));
    }
    response.context_menu(|ui| {
        match section {
            Section::Staged => {
                if ui.button("Unstage").clicked() {
                    out.push(Intent::Run(unstage(file)));
                }
            }
            Section::Unstaged | Section::Untracked => {
                if ui.button("Stage").clicked() {
                    out.push(Intent::Run(stage(file)));
                }
            }
        }
        ui.separator();
        let diff = if section == Section::Staged { "Show Diff (staged)" } else { "Show Diff" };
        if ui.button(diff).clicked() {
            out.push(Intent::ShowDiff(file.clone(), section));
        }
        if ui.button("Open File").clicked() {
            out.push(Intent::OpenFile(file.path.clone()));
        }
        if ui.button("Copy Path").clicked() {
            out.push(Intent::Copy(file.path.clone()));
        }
        if ui.button("Reveal in File Manager").clicked() {
            out.push(Intent::Reveal(file.path.clone()));
        }
        if section == Section::Untracked {
            ui.separator();
            if ui.button("Add to .gitignore").clicked() {
                out.push(Intent::Run(Action::Ignore { entry: file.path.clone() }));
            }
        }
        if section == Section::Unstaged {
            ui.separator();
            if ui.button("Discard Changes").clicked() {
                state.confirm = Some(discard_confirm(file));
            }
        }
    });
}

fn branches(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, state: &mut ViewState, out: &mut Vec<Intent>) {
    section_header(ui, theme, "branches", "Branches", Some(snapshot.branches.len()), &mut state.branches, &[]);
    if !state.branches {
        return;
    }
    for branch in &snapshot.branches {
        let row = ListRow {
            icon: if branch.current { Icon::Check } else { Icon::GitBranch },
            icon_color: if branch.current { theme.accent } else { theme.text_tertiary },
            prefix: "",
            label: &branch.name,
            detail: &branch.track,
            strong: branch.current,
        };
        let (response, _) = list_row(ui, theme, &row, &branch.name, &[]);
        let tip = match &branch.upstream {
            Some(up) => format!("{} \u{2192} {up}", branch.name),
            None => format!("{} (no upstream)", branch.name),
        };
        let response = response.on_hover_text(if branch.current { tip } else { format!("{tip}\nClick to switch") });
        let switch = Action::git(&format!("Switch to {}", branch.name), &["switch", &branch.name]);
        if response.clicked() && !branch.current {
            out.push(Intent::Run(switch.clone()));
        }
        response.context_menu(|ui| {
            if ui.add_enabled(!branch.current, egui::Button::new("Switch")).clicked() {
                out.push(Intent::Run(switch.clone()));
            }
            if ui.button("Copy Name").clicked() {
                out.push(Intent::Copy(branch.name.clone()));
            }
            if !branch.current {
                ui.separator();
                if ui.button("Delete\u{2026}").clicked() {
                    state.confirm = Some(Confirm {
                        title: format!("Delete branch {}?", branch.name),
                        detail: "git branch -d refuses unmerged branches.".into(),
                        button: "Delete".into(),
                        action: Action::git("Delete branch", &["branch", "-d", "--", &branch.name]),
                    });
                }
            }
        });
    }
    ui.add_space(Space::XS);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::XS;
        let edit = ui.add(
            egui::TextEdit::singleline(&mut state.new_branch)
                .hint_text(Type::Body.rich("New branch").color(theme.text_tertiary))
                .font(Type::Body.font())
                .margin(Space::margin_xy(Space::SM, Space::XS))
                .desired_width(ui.available_width() - CREATE_BUTTON_WIDTH - Space::XS),
        );
        let name = state.new_branch.trim().to_string();
        let valid = model::valid_branch_name(&name);
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let create = Button::secondary("Create")
            .size(ButtonSize::Sm)
            .min_width(CREATE_BUTTON_WIDTH)
            .enabled(valid)
            .tooltip("git switch -c");
        let clicked = ui.add(create).clicked();
        if valid && (clicked || enter) {
            out.push(Intent::Run(Action::git("Create branch", &["switch", "-c", &name])));
            state.new_branch.clear();
        }
    });
    ui.add_space(Space::SM);
}

fn stashes(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, state: &mut ViewState, out: &mut Vec<Intent>) {
    let dirty = !snapshot.status.files.is_empty();
    let bulk: &[(Icon, &str)] =
        if dirty { &[(Icon::Archive, "Stash all changes (git stash push --include-untracked)")] } else { &[] };
    if section_header(ui, theme, "stashes", "Stashes", Some(snapshot.stashes.len()), &mut state.stashes, bulk).is_some()
    {
        out.push(Intent::Run(Action::git("Stash", &["stash", "push", "--include-untracked"])));
    }
    if !state.stashes {
        return;
    }
    if snapshot.stashes.is_empty() {
        empty_line(ui, theme, "No stashes");
    }
    for stash in &snapshot.stashes {
        let row = ListRow {
            icon: Icon::Archive,
            icon_color: theme.text_tertiary,
            prefix: "",
            label: &stash.message,
            detail: &stash.reference,
            strong: false,
        };
        let actions = [(Icon::ArrowUpRight, "Pop (git stash pop)"), (Icon::Trash, "Drop\u{2026}")];
        let (response, hit) = list_row(ui, theme, &row, &stash.reference, &actions);
        let response = response.on_hover_text(&stash.reference);
        let pop = Action::git("Pop stash", &["stash", "pop", &stash.reference]);
        let apply = Action::git("Apply stash", &["stash", "apply", &stash.reference]);
        let drop = Confirm {
            title: format!("Drop {}?", stash.reference),
            detail: stash.message.clone(),
            button: "Drop".into(),
            action: Action::git("Drop stash", &["stash", "drop", &stash.reference]),
        };
        match hit {
            Some(0) => out.push(Intent::Run(pop.clone())),
            Some(_) => state.confirm = Some(drop.clone()),
            None => {}
        }
        response.context_menu(|ui| {
            if ui.button("Apply").clicked() {
                out.push(Intent::Run(apply));
            }
            if ui.button("Pop").clicked() {
                out.push(Intent::Run(pop));
            }
            ui.separator();
            if ui.button("Drop\u{2026}").clicked() {
                state.confirm = Some(drop);
            }
        });
    }
    ui.add_space(Space::SM);
}

fn log(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, state: &mut ViewState, out: &mut Vec<Intent>) {
    section_header(ui, theme, "log", "Recent commits", None, &mut state.log, &[]);
    if !state.log {
        return;
    }
    if snapshot.log.is_empty() {
        empty_line(ui, theme, "No commits yet");
    }
    for commit in &snapshot.log {
        let row = ListRow {
            icon: Icon::GitCommit,
            icon_color: theme.text_tertiary,
            prefix: &commit.short,
            label: &commit.subject,
            detail: &commit.when,
            strong: false,
        };
        let (response, _) = list_row(ui, theme, &row, &commit.hash, &[]);
        let response = response.on_hover_text(format!(
            "{}\n{} \u{2014} {}\nClick for git show",
            commit.subject, commit.author, commit.when
        ));
        if response.clicked() {
            out.push(Intent::ShowCommit(commit.hash.clone()));
        }
        response.context_menu(|ui| {
            if ui.button("Show Commit").clicked() {
                out.push(Intent::ShowCommit(commit.hash.clone()));
            }
            if ui.button("Copy Hash").clicked() {
                out.push(Intent::Copy(commit.hash.clone()));
            }
            if ui.button("Copy Subject").clicked() {
                out.push(Intent::Copy(commit.subject.clone()));
            }
        });
    }
}

/// A dim line under a section with nothing in it.
fn empty_line(ui: &mut Ui, theme: &Theme, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), Size::TREE_ROW), Sense::hover());
    ui.painter().text(
        pos2(row_indent(rect), rect.center().y),
        Align2::LEFT_CENTER,
        text,
        Type::Body.font(),
        theme.text_tertiary,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Commit, Status};

    fn file(path: &str, x: char, y: char) -> FileChange {
        FileChange::new(path, x, y)
    }

    fn snapshot(staged: bool, commits: usize) -> Snapshot {
        let mut files = vec![file("src/a.rs", ' ', 'M')];
        if staged {
            files.push(file("b.txt", 'A', ' '));
        }
        let log = (0..commits)
            .map(|i| Commit {
                hash: format!("h{i}"),
                short: format!("s{i}"),
                subject: "x".into(),
                author: "a".into(),
                when: "now".into(),
            })
            .collect();
        Snapshot { status: Status { files, ..Default::default() }, log, ..Default::default() }
    }

    #[test]
    fn commits_need_a_message_and_staged_files() {
        assert_eq!(commit_action(&snapshot(true, 1), "  ", false), None);
        assert_eq!(commit_action(&snapshot(false, 1), "msg", false), None);
        assert_eq!(
            commit_action(&snapshot(true, 1), " msg ", false),
            Some(Action::git("Commit", &["commit", "-m", "msg"]))
        );
    }

    #[test]
    fn amends_need_a_commit_but_no_staged_files() {
        assert_eq!(commit_action(&snapshot(false, 0), "msg", true), None);
        let amend = commit_action(&snapshot(false, 1), "msg", true).expect("amend");
        assert_eq!(amend, Action::git("Amend", &["commit", "--amend", "-m", "msg"]));
        assert!(amend.is_commit(), "a successful amend clears the message too");
    }

    #[test]
    fn commit_labels_and_tips() {
        assert_eq!(commit_label(0, false), "Commit");
        assert_eq!(commit_label(1, false), "Commit 1 file");
        assert_eq!(commit_label(3, false), "Commit 3 files");
        assert_eq!(commit_label(3, true), "Amend");
        assert_eq!(commit_tip(0, false, true, true), "Stage changes first");
        assert_eq!(commit_tip(2, false, false, true), "Write a commit message first");
        assert_eq!(commit_tip(0, true, true, false), "No commit to amend yet");
        assert!(commit_tip(2, false, true, true).starts_with("Commit the staged changes"));
        assert!(commit_tip(0, true, true, true).starts_with("Amend the last commit"));
    }

    #[test]
    fn ahead_and_behind_read_as_arrows() {
        let mut status = Status::default();
        assert_eq!(ahead_behind(&status), None);
        status.ahead = 2;
        assert_eq!(ahead_behind(&status).as_deref(), Some(format!("{}2", Icon::ArrowUp).as_str()));
        status.behind = 1;
        assert_eq!(ahead_behind(&status).as_deref(), Some(format!("{}2 {}1", Icon::ArrowUp, Icon::ArrowDown).as_str()));
    }

    #[test]
    fn badges_follow_the_status() {
        assert_eq!(badge(&file("a", 'M', ' ')), ('M', Tone::Modified));
        assert_eq!(badge(&file("a", ' ', 'M')), ('M', Tone::Modified));
        assert_eq!(badge(&file("a", 'A', ' ')), ('A', Tone::Added));
        assert_eq!(badge(&file("a", ' ', 'D')), ('D', Tone::Deleted));
        assert_eq!(badge(&file("a", 'R', ' ')), ('R', Tone::Renamed));
        assert_eq!(badge(&file("a", '?', '?')), ('U', Tone::Untracked));
        let conflict = FileChange { conflict: true, ..file("a", 'U', 'U') };
        assert_eq!(badge(&conflict), ('!', Tone::Conflict));
        let theme = Theme::default();
        assert_eq!(tone_color(&theme, Tone::Added), theme.success);
        assert_eq!(tone_color(&theme, Tone::Deleted), theme.error);
        assert_eq!(tone_color(&theme, Tone::Modified), theme.warning);
    }

    #[test]
    fn row_actions_per_section() {
        use RowAction::*;
        assert_eq!(row_actions(Section::Staged, false), vec![OpenFile, Diff, Unstage]);
        assert_eq!(row_actions(Section::Unstaged, false), vec![OpenFile, Discard, Diff, Stage]);
        assert_eq!(row_actions(Section::Unstaged, true), vec![Discard, Diff, Stage]);
        assert_eq!(row_actions(Section::Untracked, false), vec![OpenFile, Stage]);
    }

    #[test]
    fn names_win_over_parent_paths() {
        // Room for both.
        assert_eq!(fit_path(200.0, 60.0, 80.0, 6.0), (60.0, 80.0));
        // The path shrinks first.
        assert_eq!(fit_path(100.0, 60.0, 80.0, 6.0), (60.0, 34.0));
        // Too little left for the path: it goes.
        assert_eq!(fit_path(80.0, 60.0, 80.0, 6.0), (60.0, 0.0));
        // Then the name shrinks.
        assert_eq!(fit_path(40.0, 60.0, 80.0, 6.0), (40.0, 0.0));
        // A short path shows whole if it fits.
        assert_eq!(fit_path(80.0, 60.0, 10.0, 6.0), (60.0, 10.0));
        assert_eq!(fit_path(-5.0, 60.0, 10.0, 6.0), (0.0, 0.0));
    }

    #[test]
    fn action_rects_run_right_to_left() {
        let rects = action_rects(100.0, 13.0, 3);
        assert_eq!(rects.len(), 3);
        assert_eq!(rects[2].right(), 100.0);
        assert!(rects[0].right() < rects[1].left() && rects[1].right() < rects[2].left());
        assert!(rects.iter().all(|r| r.width() == ACTION_SIDE && r.center().y == 13.0));
        assert!(action_rects(100.0, 13.0, 0).is_empty());
    }

    #[test]
    fn file_icons_by_kind() {
        assert_eq!(file_icon("main.rs"), Icon::FileCode);
        assert_eq!(file_icon("README.md"), Icon::FileText);
        assert_eq!(file_icon("logo.png"), Icon::FileImage);
        assert_eq!(file_icon("LICENSE"), Icon::File);
    }

    #[test]
    fn draws_without_panicking() {
        let ctx = egui::Context::default();
        let theme = Theme::default();
        let mut snap = snapshot(true, 2);
        snap.status.files.push(file("new.txt", '?', '?'));
        snap.status.files.push(FileChange { conflict: true, ..file("c.rs", 'U', 'U') });
        let mut state = ViewState { branches: true, stashes: true, log: true, ..Default::default() };
        let mut out = Vec::new();
        for _ in 0..2 {
            ctx.run_ui(Default::default(), |ui| {
                draw(ui, &theme, &snap, &mut state, Some("Fetch"), Some("boom"), &mut out);
            })
            .textures_delta
            .clear();
        }
        let clean = Snapshot::default();
        ctx.run_ui(Default::default(), |ui| {
            draw(ui, &theme, &clean, &mut state, None, None, &mut out);
        })
        .textures_delta
        .clear();
        assert!(out.is_empty());
    }
}
