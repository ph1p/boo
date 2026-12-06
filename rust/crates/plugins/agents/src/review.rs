//! The task review: every `boo run` task, its changes against the branch it
//! left, a colored unified diff, line comments for the agent, and Merge and
//! Discard through the backend (which asks the user first).

use std::sync::Arc;
use std::time::Duration;

use boo_core::review::FileDiff;
use boo_plugin::egui::{self, pos2, vec2, Align2, Color32, Rect, RichText, Sense, Stroke, Ui};
use boo_plugin::style::{Button, ButtonSize, Icon, IconSize, Radius, Size, Space, Type};
use boo_plugin::{poll, ui, NativeFrame, NativeWindow, PluginContext, Poller, Theme, Window};

use crate::fetch::{self, Review, Task};
use crate::model::{self, compose_review, diff_rows, split_hunk_header, split_path, DiffRow, LineComment, RowKind};
use crate::state::{Need, Shared};
use crate::widgets::{empty_state, feedback, tone_color};
use crate::{NEW_TASK_WINDOW, REVIEW_WINDOW};

/// The size the window opens at, and the smallest it gets.
const SIZE: [f32; 2] = [1040.0, 680.0];
const MIN_SIZE: [f32; 2] = [760.0, 460.0];
/// The sidebar island with the tasks and changed files.
const SIDEBAR_WIDTH: f32 = 260.0;
/// About the height of the empty state, to center it in the window.
const EMPTY_HEIGHT: f32 = 160.0;

const LINE_HEIGHT: f32 = 16.0;
const GUTTER: f32 = 38.0;
/// A changed file in the list: its name over its folder.
const FILE_ROW_HEIGHT: f32 = 34.0;

pub struct ReviewWindow {
    shared: Shared,
    tasks: Poller<Vec<Task>>,
    review: Poller<Arc<Review>>,
    /// The selected task's folder.
    selected: Option<String>,
    file: Option<String>,
    wrap: bool,
    rows: Option<(FileDiff, Vec<DiffRow>)>,
    comments: Vec<LineComment>,
    /// The comment being written: path, line, text.
    draft: Option<(String, u32, String)>,
    note: String,
    result: Option<Result<String, String>>,
}

impl ReviewWindow {
    pub fn new(shared: Shared) -> Self {
        ReviewWindow {
            shared,
            tasks: Poller::new(Duration::from_secs(10)),
            review: Poller::new(Duration::from_secs(5)),
            selected: None,
            file: None,
            wrap: false,
            rows: None,
            comments: Vec::new(),
            draft: None,
            note: String::new(),
            result: None,
        }
    }

    fn select(&mut self, folder: String) {
        if self.selected.as_deref() != Some(folder.as_str()) {
            self.selected = Some(folder);
            self.file = None;
            self.rows = None;
            self.comments.clear();
            self.draft = None;
            self.note.clear();
            self.result = None;
        }
    }

    fn task(&self) -> Option<&Task> {
        let folder = self.selected.as_deref()?;
        self.tasks.value()?.iter().find(|task| task.candidate.folder == folder)
    }

    /// The sidebar: tasks, then the selected task's changed files, each a
    /// panel that folds.
    fn sidebar(&mut self, ui: &mut Ui, theme: &Theme, files: Option<&[FileDiff]>) {
        egui::ScrollArea::vertical().id_salt("agents.review.sidebar").auto_shrink([false, false]).show(ui, |ui| {
            let count = self.tasks.value().map(Vec::len);
            if ui::collapsible(ui, theme, "agents.review.tasks", "Tasks", count) {
                self.task_list(ui, theme);
            }
            if let Some(files) = files.filter(|files| !files.is_empty()) {
                ui.add_space(Space::SM);
                if ui::collapsible(ui, theme, "agents.review.files", "Changed Files", Some(files.len())) {
                    self.file_list(ui, theme, files);
                }
            }
        });
    }

    fn task_list(&mut self, ui: &mut Ui, theme: &Theme) {
        let Some(tasks) = self.tasks.value() else {
            ui::empty(ui, theme, "Looking for tasks\u{2026}");
            return;
        };
        let mut clicked = None;
        for task in tasks {
            let selected = self.selected.as_deref() == Some(task.candidate.folder.as_str());
            let branch = task.info.branch.clone().unwrap_or_else(|| task.candidate.workspace.clone());
            let detail = task.candidate.agent.clone().unwrap_or_default();
            if ui::row(ui, theme, Icon::GitBranch, &branch, &detail, selected).clicked() {
                clicked = Some(task.candidate.folder.clone());
            }
        }
        if let Some(folder) = clicked {
            self.select(folder);
        }
    }

    /// The selected task: its branch and what changed on the left, its
    /// actions on the right (Merge the accented default, Discard red).
    fn header(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        let theme = cx.theme;
        let Some(task) = self.task().cloned() else { return };
        let review = self.review.value().cloned();
        let review = review.as_deref();
        ui.horizontal(|ui| {
            ui.set_min_height(Size::CONTROL_LG);
            ui.spacing_mut().item_spacing.x = Space::SM;
            ui.label(Icon::GitBranch.rich(IconSize::INLINE).color(theme.text_secondary));
            let branch = task.info.branch.clone().unwrap_or_else(|| "detached".into());
            ui.label(Type::Headline.rich(branch).color(theme.text));
            if let Some(Ok(changes)) = review.map(|review| &review.changes) {
                let added: usize = changes.files.iter().map(FileDiff::additions).sum();
                let removed: usize = changes.files.iter().map(FileDiff::deletions).sum();
                ui.label(Type::MonoCaption.rich(format!("+{added}")).color(theme.green));
                ui.label(Type::MonoCaption.rich(format!("\u{2212}{removed}")).color(theme.red));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let tab = task.candidate.tab_id.clone();
                let blocker = review.and_then(|review| review.blocker.clone());
                let merge = ui.add(Button::primary("Merge\u{2026}").size(ButtonSize::Lg).enabled(blocker.is_none()));
                let merge = match &blocker {
                    Some(blocker) => merge.on_disabled_hover_text(blocker),
                    None => merge.on_hover_text("Merge the branch into the main checkout"),
                };
                if merge.clicked() {
                    self.result = Some(self.shared.borrow_mut().task_action(cx.host, "merge_task", &tab));
                    self.tasks.refresh();
                    self.review.refresh();
                }
                let discard = Button::destructive("Discard\u{2026}")
                    .size(ButtonSize::Lg)
                    .tooltip("Delete the worktree and branch");
                if ui.add(discard).clicked() {
                    self.result = Some(self.shared.borrow_mut().task_action(cx.host, "discard_task", &tab));
                    self.tasks.refresh();
                    self.review.refresh();
                }
                ui.add_space(Space::SM);
                if ui::tool_button(ui, Icon::RefreshCw, "Refresh").clicked() {
                    self.review.refresh();
                }
                let wrap = if self.wrap { "Don't wrap lines" } else { "Wrap lines" };
                let toggle = ui.add(Button::icon_only(Icon::ScrollText).selected(self.wrap).tooltip(wrap));
                if toggle.clicked() {
                    self.wrap = !self.wrap;
                }
            });
        });
        if let Some(Ok(changes)) = review.map(|review| &review.changes) {
            let count = changes.files.len();
            let summary = format!("{count} file{} changed against {}", if count == 1 { "" } else { "s" }, changes.base);
            ui.label(Type::Caption.rich(summary).color(theme.text_secondary));
        }
        if let Some(blocker) = review.and_then(|review| review.blocker.as_deref()) {
            ui.add_space(Space::XS);
            ui.label(Type::Body.rich(blocker).color(theme.warning));
        }
        feedback(ui, theme, &self.result);
    }

    fn file_list(&mut self, ui: &mut Ui, theme: &Theme, files: &[FileDiff]) {
        for file in files {
            let (letter, tone) = model::status_letter(file.status);
            let (name, dir) = split_path(&file.path);
            let selected = self.file.as_deref() == Some(file.path.as_str());
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), FILE_ROW_HEIGHT), Sense::click());
            let painter = ui.painter_at(rect);
            if selected || response.hovered() {
                painter.rect_filled(rect, Radius::SM, theme.highlight);
            }
            let left = rect.left() + Space::SM;
            painter.text(
                egui::pos2(left, rect.top() + 10.0),
                Align2::LEFT_CENTER,
                letter,
                Type::MonoBody.font(),
                tone_color(theme, tone),
            );
            let counts = format!("+{} \u{2212}{}", file.additions(), file.deletions());
            let counts_galley = painter.layout_no_wrap(counts, Type::MonoCaption.font(), theme.text_secondary);
            let counts_width = counts_galley.size().x;
            painter.galley(
                egui::pos2(rect.right() - Space::SM - counts_width, rect.top() + 4.0),
                counts_galley,
                theme.text_secondary,
            );
            let clip = egui::Rect::from_min_max(
                egui::pos2(left + 16.0, rect.top()),
                egui::pos2(rect.right() - counts_width - 10.0, rect.bottom()),
            );
            let text = painter.with_clip_rect(clip);
            text.text(
                egui::pos2(left + 16.0, rect.top() + 10.0),
                Align2::LEFT_CENTER,
                name,
                Type::Body.font(),
                theme.foreground,
            );
            text.text(
                egui::pos2(left + 16.0, rect.top() + 25.0),
                Align2::LEFT_CENTER,
                dir,
                Type::Caption.font(),
                theme.text_secondary,
            );
            if response.on_hover_text(&file.path).clicked() {
                self.file = Some(file.path.clone());
                self.draft = None;
            }
        }
    }

    fn diff(&mut self, ui: &mut Ui, theme: &Theme, file: &FileDiff) {
        if file.is_binary {
            ui::empty(ui, theme, "Binary file, not shown");
            return;
        }
        if file.hunks.is_empty() {
            ui::empty(ui, theme, "No content changes");
            return;
        }
        if self.rows.as_ref().is_none_or(|(cached, _)| cached != file) {
            self.rows = Some((file.clone(), diff_rows(file)));
        }
        let Some((_, rows)) = &self.rows else { return };
        let mut clicked: Option<u32> = None;
        let scroll = egui::ScrollArea::both().id_salt(("agents.review.diff", &file.path)).auto_shrink([false, false]);
        if self.wrap {
            scroll.show(ui, |ui| {
                for row in rows {
                    if diff_row_wrapped(ui, theme, row).clicked() {
                        clicked = row.new.or(row.old);
                    }
                }
            });
        } else {
            scroll.show_rows(ui, LINE_HEIGHT, rows.len(), |ui, range| {
                for row in &rows[range] {
                    if diff_row(ui, theme, row).clicked() && row.kind != RowKind::Hunk {
                        clicked = row.new.or(row.old);
                    }
                }
            });
        }
        if let Some(line) = clicked {
            self.draft = Some((file.path.clone(), line, String::new()));
        }
    }

    /// Under the diff: the line comment being written, the comments so far
    /// as chips, and a note with Send to the agent.
    fn comment_box(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        let theme = cx.theme;
        let mut add = None;
        if let Some((path, line, text)) = &mut self.draft {
            ui.label(Type::Caption.rich(format!("Comment on {path}:{line}")).color(theme.text_secondary));
            ui.add_space(Space::XS);
            let edit = ui::text_field(ui, text, "What should change here? Return adds it, Escape drops it");
            // A fresh draft takes the keyboard unless another field has it.
            if text.is_empty() && ui.memory(|m| m.focused().is_none()) {
                edit.request_focus();
            }
            if edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                add = Some(true);
            }
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                add = Some(false);
            }
            ui.add_space(Space::SM);
        }
        match add {
            Some(true) => {
                if let Some((path, line, text)) = self.draft.take().filter(|(_, _, text)| !text.trim().is_empty()) {
                    self.comments.push(LineComment { path, line, text });
                }
            }
            Some(false) => self.draft = None,
            None => {}
        }
        let mut remove = None;
        for (index, comment) in self.comments.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = Space::SM;
                if ui::tool_button(ui, Icon::X, "Remove comment").clicked() {
                    remove = Some(index);
                }
                let place = format!("{}:{}", comment.path, comment.line);
                ui.label(Type::MonoCaption.rich(place).color(theme.text_secondary));
                ui.add(egui::Label::new(Type::Body.rich(&comment.text).color(theme.text)).truncate());
            });
        }
        if let Some(index) = remove {
            self.comments.remove(index);
        }
        if !self.comments.is_empty() {
            ui.add_space(Space::XS);
        }
        let tab = self.task().map(|task| task.candidate.tab_id.clone());
        let label = "Send to Agent";
        // The button's width is known up front, so the field takes the rest
        // and the button reads the note as of this frame.
        let button = Button::primary(label).size(ButtonSize::Lg);
        let label_width = ui.painter().layout_no_wrap(label.to_owned(), button.font(), egui::Color32::PLACEHOLDER);
        let send_width = button.desired_size(label_width.size().x, 0.0).x;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = Space::SM;
            let field_width = (ui.available_width() - send_width - Space::SM).max(0.0);
            ui.scope(|ui| {
                ui.set_width(field_width);
                ui::text_field(ui, &mut self.note, "A note for the agent; click a diff line to comment on it");
            });
            let message = compose_review(&self.comments, &self.note);
            let send = Button::primary(label).size(ButtonSize::Lg).enabled(message.is_some() && tab.is_some());
            if ui.add(send).clicked() {
                if let (Some(message), Some(tab)) = (message, tab) {
                    self.result = Some(
                        self.shared.borrow_mut().send(cx.host, &tab, &message).map(|()| "Sent to the agent.".into()),
                    );
                    if matches!(self.result, Some(Ok(_))) {
                        self.comments.clear();
                        self.note.clear();
                    }
                }
            }
        });
    }
}

fn gutter(number: Option<u32>) -> String {
    number.map_or_else(String::new, |n| n.to_string())
}

fn row_colors(theme: &Theme, kind: RowKind) -> (Option<Color32>, &'static str, Color32) {
    match kind {
        RowKind::Added => (Some(theme.green.gamma_multiply(0.12)), "+", theme.green),
        RowKind::Removed => (Some(theme.red.gamma_multiply(0.12)), "\u{2212}", theme.red),
        RowKind::Hunk => (Some(theme.blue.gamma_multiply(0.08)), "", theme.blue),
        RowKind::Context => (None, "", theme.muted),
    }
}

/// One diff line at a fixed height, painted directly.
fn diff_row(ui: &mut Ui, theme: &Theme, row: &DiffRow) -> egui::Response {
    let font = Type::MonoBody.font();
    let text_width = ui.fonts_mut(|fonts| fonts.glyph_width(&font, 'm')) * row.text.chars().count() as f32;
    let width = ui.available_width().max(GUTTER * 2.0 + 24.0 + text_width);
    let (rect, response) = ui.allocate_exact_size(vec2(width, LINE_HEIGHT), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    let (fill, marker, marker_color) = row_colors(theme, row.kind);
    if let Some(fill) = fill {
        painter.rect_filled(rect, 0.0, fill);
    }
    if response.hovered() && row.kind != RowKind::Hunk {
        painter.rect_filled(rect, 0.0, theme.highlight.gamma_multiply(0.5));
    }
    let y = rect.center().y;
    if row.kind == RowKind::Hunk {
        let (range, scope) = split_hunk_header(&row.text);
        let x = rect.left() + GUTTER * 2.0 + 8.0;
        let galley = painter.layout_no_wrap(range.to_string(), font.clone(), theme.text_secondary);
        let range_width = galley.size().x;
        painter.galley(egui::pos2(x, y - galley.size().y / 2.0), galley, theme.text_secondary);
        painter.text(egui::pos2(x + range_width + 8.0, y), Align2::LEFT_CENTER, scope, font, theme.blue);
        return response;
    }
    let small = Type::MonoCaption.font();
    painter.text(
        egui::pos2(rect.left() + GUTTER - 4.0, y),
        Align2::RIGHT_CENTER,
        gutter(row.old),
        small.clone(),
        theme.text_secondary,
    );
    painter.text(
        egui::pos2(rect.left() + GUTTER * 2.0 - 4.0, y),
        Align2::RIGHT_CENTER,
        gutter(row.new),
        small,
        theme.text_secondary,
    );
    painter.text(
        egui::pos2(rect.left() + GUTTER * 2.0 + 4.0, y),
        Align2::LEFT_CENTER,
        marker,
        font.clone(),
        marker_color,
    );
    painter.text(
        egui::pos2(rect.left() + GUTTER * 2.0 + 16.0, y),
        Align2::LEFT_CENTER,
        &row.text,
        font,
        theme.foreground,
    );
    response
}

/// One diff line that wraps at the window's width.
fn diff_row_wrapped(ui: &mut Ui, theme: &Theme, row: &DiffRow) -> egui::Response {
    let (fill, marker, marker_color) = row_colors(theme, row.kind);
    let frame = egui::Frame::new().fill(fill.unwrap_or(Color32::TRANSPARENT));
    frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = Space::XS;
                if row.kind == RowKind::Hunk {
                    let (range, scope) = split_hunk_header(&row.text);
                    ui.label(RichText::new(range).monospace().color(theme.text_secondary));
                    ui.label(RichText::new(scope).monospace().color(theme.blue));
                    return;
                }
                let gutter_label = |ui: &mut Ui, number: Option<u32>| {
                    ui.add_sized(
                        vec2(GUTTER - 4.0, LINE_HEIGHT),
                        egui::Label::new(Type::MonoCaption.rich(gutter(number)).color(theme.text_secondary)),
                    );
                };
                gutter_label(ui, row.old);
                gutter_label(ui, row.new);
                ui.label(RichText::new(marker).monospace().color(marker_color));
                ui.add(egui::Label::new(RichText::new(&row.text).monospace().color(theme.foreground)).wrap());
            });
        })
        .response
        .interact(Sense::click())
}

impl Window for ReviewWindow {
    fn id(&self) -> &'static str {
        REVIEW_WINDOW
    }

    fn title(&self) -> &'static str {
        "Agent Review"
    }

    fn command_title(&self) -> Option<&'static str> {
        Some("Agents: Review Tasks")
    }

    fn native(&self) -> Option<NativeWindow> {
        Some(NativeWindow::new(SIZE, MIN_SIZE))
    }

    fn opened(&mut self, _cx: &mut PluginContext) {
        self.shared.borrow_mut().invalidate();
        self.tasks.refresh();
        self.review.refresh();
    }

    fn show_native(&mut self, ui: &mut Ui, frame: NativeFrame, _open: &mut bool, cx: &mut PluginContext) {
        let waker = Some(poll::waker(ui.ctx()));
        let candidates = {
            let mut shared = self.shared.borrow_mut();
            shared.refresh(cx.host, Need { inbox: true, layout: true, events: false });
            let inbox = shared.inbox().cloned().unwrap_or_default();
            model::task_candidates(&shared.tabs, &inbox)
        };
        let key: Vec<&str> = candidates.iter().map(|candidate| candidate.folder.as_str()).collect();
        let key = key.join("\n");
        self.tasks.poll(&key, waker.clone(), move |_| fetch::load_tasks(candidates));

        // A focus request from the orchestrator picks its workspace's task.
        let focus = self.shared.borrow_mut().review_focus.take();
        if let (Some(focus), Some(tasks)) = (focus.as_deref(), self.tasks.value()) {
            if let Some(task) = tasks.iter().find(|task| task.candidate.workspace_id == focus) {
                let folder = task.candidate.folder.clone();
                self.select(folder);
            }
        } else if let Some(focus) = focus {
            // The tasks are still loading; ask again next frame.
            self.shared.borrow_mut().review_focus = Some(focus);
        }
        if self.task().is_none() {
            if let Some(first) = self.tasks.value().and_then(|tasks| tasks.first()) {
                let folder = first.candidate.folder.clone();
                self.select(folder);
            }
        }
        match self.selected.clone() {
            Some(folder) if self.task().is_some() => {
                self.review.poll(&folder, waker, |folder| Arc::new(fetch::load_review(&folder)));
            }
            _ => self.review.reset(),
        }

        let theme = cx.theme;
        let review = self.review.value().cloned();
        let changes = review.as_deref().map(|review| &review.changes);
        let files = match changes {
            Some(Ok(changes)) => Some(changes.files.as_slice()),
            _ => None,
        };

        let body = ui::native_backdrop(ui, frame, theme, self.title());
        let no_tasks = self.tasks.value().is_some_and(Vec::is_empty);
        if no_tasks {
            ui::island(ui, body, theme.surface, theme);
            ui::in_rect(ui, body.shrink(Space::CONTENT_INSET), |ui| {
                ui.add_space((ui.available_height() / 2.0 - EMPTY_HEIGHT / 2.0).max(0.0));
                if empty_state(ui, theme, "No agent tasks to review") {
                    cx.host.open_window(NEW_TASK_WINDOW);
                }
            });
            return;
        }
        let split = body.left() + SIDEBAR_WIDTH;
        let side = Rect::from_min_max(body.min, pos2(split, body.bottom()));
        let main = Rect::from_min_max(pos2(split + Space::GAP, body.top()), body.max);
        ui::island(ui, side, theme.surface.gamma_multiply(frame.island_alpha), theme);
        ui::island(ui, main, theme.surface, theme);
        ui::in_rect(ui, side.shrink(Space::SM), |ui| self.sidebar(ui, theme, files));

        ui::in_rect(ui, main.shrink(Space::CONTENT_INSET), |ui| {
            if self.task().is_none() {
                ui::empty(ui, theme, "Select a task");
                return;
            }
            self.header(ui, cx);
            ui.add_space(Space::SM);
            separator(ui, theme);
            let changes = match changes {
                None => {
                    ui::empty(ui, theme, "Loading changes\u{2026}");
                    return;
                }
                Some(Err(error)) => {
                    ui::error(ui, theme, error);
                    return;
                }
                Some(Ok(changes)) => changes,
            };
            if changes.files.is_empty() {
                ui.add_space(Space::LG);
                ui::empty(ui, theme, &format!("No changes against {}.", changes.base));
                return;
            }
            if self.file.as_ref().is_none_or(|path| !changes.files.iter().any(|file| &file.path == path)) {
                self.file = changes.files.first().map(|file| file.path.clone());
            }
            egui::Panel::bottom("agents.review.comments")
                .resizable(false)
                .frame(egui::Frame::NONE.inner_margin(Space::margin_xy(0.0, Space::SM)))
                .show(ui, |ui| {
                    separator(ui, theme);
                    ui.add_space(Space::SM);
                    self.comment_box(ui, cx);
                });
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                match changes.files.iter().find(|file| Some(&file.path) == self.file.as_ref()) {
                    Some(file) => self.diff(ui, theme, file),
                    None => ui::empty(ui, theme, "Select a file"),
                }
            });
        });
    }
}

/// A hairline across the content, between the header, the diff and the
/// comments.
fn separator(ui: &mut Ui, theme: &Theme) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0 / ui.ctx().pixels_per_point(), theme.separator),
    );
}
