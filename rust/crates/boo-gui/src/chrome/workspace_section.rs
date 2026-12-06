//! The workspace section at the top of the sidebar card (`workspacesSlot =
//! sidebar`): pinned workspaces under a "Pinned" heading, then the rest,
//! with groups as folders. Rows are [`Size::ROW`] tall. A click shows a
//! workspace, a middle click or the hover close button asks to close it, a
//! double click renames it (a folder too, [`super::inline_rename`]), a
//! right click opens the workspace menu the strip uses. A drag reorders,
//! stacks or moves into and out of groups by the strip's rules
//! ([`super::workspace_drop`]); loose rows and folders mix in any order. The
//! insertion line takes a folder's indent, and the folder lights up, when a
//! drop lands between its members. The section takes at most
//! [`Size::SIDEBAR_WORKSPACES_SHARE`] of the sidebar and scrolls on its own.

use boo_core::agents::State;
use boo_core::workspace::WorkspaceGroup;
use boo_plugin::style::{paint_icon, Icon, IconSize, Motion, Radius, Size, Space, Type};
use eframe::egui::{
    self, emath::easing, epaint::TextShape, pos2, vec2, Align2, Color32, CursorIcon, Pos2, Rect, Sense, Stroke,
};

use super::agent_status::{self, Status};
use super::drag::{self, DragController, Step};
use super::inline_rename::{self, Rename, Target};
use super::text::{cap_top, drawable};
use super::workspace_drop::{self as rules, Drop};
use super::workspace_list::{self as list, Entry, Heading, ListLayout, RowKind};
use super::workspace_menu::{group_menu, group_of_each, group_tint, rgb, workspace_menu};
use super::workspace_ops::WorkspaceOp;
use super::{ChromeAction, Cx};
use crate::workspaces::attention_counts;

/// What a drag in the section carries.
#[derive(Clone, Debug, PartialEq)]
enum Dragging {
    Workspace(usize),
    /// A folder, by its run.
    Group(usize),
}

/// The section's own state; the sidebar owns it.
#[derive(Debug, Default)]
pub struct WorkspaceSection {
    scroll: f32,
    /// The open rename field: a workspace row or a folder.
    renaming: Option<Rename>,
    /// This frame's drag, from [`controller`].
    drag: Option<Dragging>,
}

/// The section's drags: workspace rows and folders.
fn controller() -> DragController<Dragging> {
    DragController::new("workspace_row")
}

/// One frame's measurements.
struct Frame<'a> {
    cx: &'a Cx<'a>,
    groups: Vec<WorkspaceGroup>,
    entries: Vec<Entry>,
    layout: ListLayout,
    /// The most urgent agent state per workspace.
    states: Vec<Option<State>>,
    /// The visible list, inside the section's padding.
    view: Rect,
    /// Screen y of the list's top (scrolled).
    origin: f32,
}

impl Frame<'_> {
    fn row_rect(&self, top: f32, nested: bool) -> Rect {
        let indent = if nested { Space::XL } else { 0.0 };
        Rect::from_min_max(
            pos2(self.view.left() + indent, self.origin + top),
            pos2(self.view.right(), self.origin + top + Size::ROW),
        )
    }
}

impl WorkspaceSection {
    /// A rename field has the keyboard.
    pub fn renaming(&self) -> bool {
        self.renaming.is_some()
    }

    /// Draws the section from the top of `rect` and returns the height it
    /// took, separator included.
    pub fn show(&mut self, ui: &mut egui::Ui, rect: Rect, cx: &Cx, actions: &mut Vec<ChromeAction>) -> f32 {
        let model = cx.model;
        let groups = cx.core.read_settings(|settings| settings.workspace_groups());
        let group_of = group_of_each(&model.workspaces, &groups);
        let badges = attention_counts(&model.workspaces, &model.agents);
        let entries: Vec<Entry> = model
            .workspaces
            .iter()
            .enumerate()
            .map(|(i, ws)| Entry {
                pinned: ws.pinned,
                group: group_of[i],
                active: model.active == Some(i),
                attention: badges.get(i).copied().unwrap_or(0) > 0,
            })
            .collect();
        let collapsed: Vec<bool> = groups.iter().map(|g| g.is_collapsed).collect();
        // Each group opens and closes over [`Motion::FOLD`]: its members
        // shrink or grow in place instead of vanishing.
        let fold = Motion::secs(ui.ctx(), Motion::FOLD);
        let open: Vec<f32> = groups
            .iter()
            .map(|g| {
                let id = egui::Id::unique(("boo.workspaces.fold", &g.id));
                ui.ctx().animate_bool_with_time_and_easing(id, !g.is_collapsed, fold, easing::cubic_out)
            })
            .collect();
        let layout = ListLayout::folding(&entries, &collapsed, &open);
        let states = model
            .workspaces
            .iter()
            .map(|ws| list::most_urgent(model.agents.iter().filter(|a| ws.tabs.contains(&a.tab)).map(|a| a.state)))
            .collect();

        let pad = Space::XS;
        let content = layout.height() + 2.0 * pad;
        let height = list::section_height(content, rect.height(), Size::SIDEBAR_WORKSPACES_SHARE);
        let section = Rect::from_min_size(rect.min, vec2(rect.width(), height));
        let view = section.shrink2(vec2(Space::SM, pad));
        let hovered = ui.rect_contains_pointer(section);
        if hovered {
            self.scroll -= ui.input(|i| i.smooth_scroll_delta.y);
        }
        self.scroll = list::clamp_scroll(self.scroll, layout.height(), view.height());
        let frame = Frame { cx, groups, entries, layout, states, view, origin: view.top() - self.scroll };

        let painter = ui.painter().with_clip_rect(section);
        self.drag = controller().dragging(ui.ctx());
        let pointer = ui.ctx().pointer_interact_pos();
        let drop = self.drop_op(&frame, pointer);
        self.draw_rows(ui, &painter, &frame, drop.as_ref(), actions);
        self.finish_drag(ui, &frame, drop, actions);

        // A hairline between the section and the panels below.
        let y = section.bottom() + Space::XS;
        painter.with_clip_rect(rect).hline(view.x_range(), y, Stroke::new(1.0, cx.tokens.border));
        height + 2.0 * Space::XS
    }

    /// The op a release at `pointer` would run, with what to show for it.
    fn drop_op(&self, frame: &Frame, pointer: Option<Pos2>) -> Option<(WorkspaceOp, Shown)> {
        let drag = self.drag.as_ref()?;
        let pointer = pointer.filter(|p| frame.view.expand(Space::SM).contains(*p))?;
        let hover = frame.layout.hover_at(pointer.y - frame.origin);
        match drag {
            Dragging::Workspace(from) => {
                let from = *from;
                match rules::resolve(hover, from, &frame.entries)? {
                    Drop::JoinGroup(run) => {
                        let group = frame.groups.get(*frame.layout.run_groups.get(run)?)?.id.clone();
                        Some((WorkspaceOp::JoinGroup { from, group }, Shown::Folder(run)))
                    }
                    Drop::Stack(onto) => Some((WorkspaceOp::Stack { from, onto }, Shown::Ring(onto))),
                    Drop::Reorder(to) => Some((WorkspaceOp::Reorder { from, to }, Shown::Line(to))),
                }
            }
            Dragging::Group(run) => {
                let moving = frame.layout.runs.get(*run)?.clone();
                let group = frame.groups.get(*frame.layout.run_groups.get(*run)?)?.id.clone();
                let to = rules::group_drop_index(hover.insertion, moving, &frame.layout.runs, &frame.entries)?;
                Some((WorkspaceOp::MoveGroup { group, to }, Shown::Line(to)))
            }
        }
    }

    fn draw_rows(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        frame: &Frame,
        drop: Option<&(WorkspaceOp, Shown)>,
        actions: &mut Vec<ChromeAction>,
    ) {
        let shown = drop.map(|(_, shown)| shown);
        let clip = painter.clip_rect();
        // A line between two members of a folder: the drop joins it.
        let joins = match shown {
            Some(Shown::Line(to)) => frame.layout.runs.iter().position(|r| r.start < *to && *to < r.end),
            _ => None,
        };
        // An open folder and its members sit on one soft island.
        let mut island: Option<(f32, f32)> = None;
        let paint_island = |span: (f32, f32)| {
            let rect = Rect::from_min_max(
                pos2(frame.view.left(), frame.origin + span.0),
                pos2(frame.view.right(), frame.origin + span.1),
            );
            if rect.intersects(clip) {
                painter.rect_filled(rect, Radius::CONTROL, frame.cx.tokens.theme.subtle_fill);
            }
        };
        for row in &frame.layout.rows {
            match &row.kind {
                RowKind::Folder { collapsed: false, .. } => {
                    if let Some(span) = island.take() {
                        paint_island(span);
                    }
                    island = Some((row.top, row.bottom()));
                }
                RowKind::Workspace { nested: true, .. } => {
                    if let Some(span) = island.as_mut() {
                        span.1 = row.bottom();
                    }
                }
                _ => {
                    if let Some(span) = island.take() {
                        paint_island(span);
                    }
                }
            }
        }
        if let Some(span) = island.take() {
            paint_island(span);
        }
        for row in &frame.layout.rows {
            match &row.kind {
                RowKind::Heading(heading) => {
                    let rect = frame.row_rect(row.top, false);
                    if rect.intersects(clip) {
                        self.heading(ui, painter, frame, rect, *heading, actions);
                    }
                }
                RowKind::Folder { run, group, count, collapsed, hidden_attention } => {
                    let rect = frame.row_rect(row.top, false);
                    if !rect.intersects(clip) {
                        continue;
                    }
                    let target = shown == Some(&Shown::Folder(*run)) || joins == Some(*run);
                    let folder = Folder { run: *run, group: *group, count: *count, collapsed: *collapsed };
                    self.folder(ui, painter, frame, rect, folder, *hidden_attention, target, actions);
                }
                RowKind::Workspace { index, nested } => {
                    let rect = frame.row_rect(row.top, *nested);
                    if !rect.intersects(clip) {
                        continue;
                    }
                    let ring = shown == Some(&Shown::Ring(*index));
                    if row.height >= Size::ROW {
                        self.workspace(ui, painter, frame, rect, *index, ring, actions);
                        continue;
                    }
                    // Half folded: the part of the row its share leaves,
                    // fading with it.
                    let band = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + row.height));
                    let mut part = painter.with_clip_rect(band.intersect(clip));
                    part.multiply_opacity(row.height / Size::ROW);
                    self.workspace(ui, &part, frame, rect, *index, ring, actions);
                }
            }
        }
        if let Some(Shown::Line(index)) = shown {
            let y = frame.origin + frame.layout.indicator_y(*index);
            // Inside a folder the line takes the members' indent.
            let left = frame.view.left() + if joins.is_some() { Space::XL } else { 0.0 };
            let line = Rect::from_min_max(
                pos2(left, y - Size::DROP_LINE / 2.0),
                pos2(frame.view.right(), y + Size::DROP_LINE / 2.0),
            );
            painter.rect_filled(line, Size::DROP_LINE / 2.0, frame.cx.tokens.accent);
        }
    }

    /// "Pinned", or "Workspaces" with a new-workspace button.
    fn heading(
        &self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        frame: &Frame,
        rect: Rect,
        heading: Heading,
        actions: &mut Vec<ChromeAction>,
    ) {
        let tokens = frame.cx.tokens;
        let text = match heading {
            Heading::Pinned => "Pinned",
            Heading::Workspaces => "Workspaces",
        };
        let job = egui::text::LayoutJob::single_section(text.to_string(), Type::Section.format(tokens.text_muted));
        let galley = painter.layout_job(job);
        let at = pos2(rect.left() + Space::XS, cap_top(&galley, Type::Section.size(), rect.center().y));
        painter.galley(at, galley, tokens.text_muted);
        if heading != Heading::Workspaces {
            return;
        }
        let button = Rect::from_center_size(
            pos2(rect.right() - Space::XS - Size::CLOSE / 2.0, rect.center().y),
            vec2(Size::CLOSE, Size::CLOSE),
        );
        let response = ui
            .interact(button.intersect(painter.clip_rect()), egui::Id::unique("boo.workspaces.new"), Sense::CLICK)
            .on_hover_text(Type::Body.rich("New Workspace"));
        let ink = if response.hovered() {
            painter.rect_filled(button, Radius::SM, tokens.hover);
            tokens.text
        } else {
            tokens.text_muted
        };
        paint_icon(painter, button.center(), Icon::Plus, IconSize::INLINE, ink);
        if response.clicked() {
            actions.push(ChromeAction::NewWorkspace);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn folder(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        frame: &Frame,
        rect: Rect,
        folder: Folder,
        hidden_attention: bool,
        target: bool,
        actions: &mut Vec<ChromeAction>,
    ) {
        let tokens = frame.cx.tokens;
        let Some(group) = frame.groups.get(folder.group) else { return };
        let id = egui::Id::unique(("boo.workspaces.folder", &group.id));
        let response = ui.interact(rect.intersect(painter.clip_rect()), id, Sense::click_and_drag());
        if target {
            painter.rect_filled(rect, Radius::CONTROL, tokens.theme.accent_selection_fill);
        } else if response.hovered() && self.drag.is_none() {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover);
        }
        let mid = rect.center().y;
        let mut x = rect.left() + Space::XS;

        // The chevron turns from right to down as the folder opens.
        let open = ui.ctx().animate_bool_with_time(
            id.with("chevron"),
            !folder.collapsed,
            Motion::secs(ui.ctx(), Motion::CHEVRON),
        );
        let chevron = pos2(x + IconSize::INLINE / 2.0, mid);
        paint_rotated_icon(painter, chevron, Icon::ChevronRight, open * std::f32::consts::FRAC_PI_2, tokens.text_muted);
        x += IconSize::INLINE + Space::XS;

        let icon = pos2(x + IconSize::LARGE / 2.0, mid);
        paint_icon(painter, icon, Icon::Folder, IconSize::STANDARD, group_tint(group).unwrap_or(tokens.text_muted));
        x += IconSize::LARGE + Space::SM;

        // Count (and a badge for a hidden member that needs the user) on the right.
        let font = Type::Caption.font();
        let count = painter.layout_no_wrap(folder.count.to_string(), font, tokens.text_faint);
        let mut right = rect.right() - Space::SM;
        let count_at = pos2(right - count.size().x, cap_top(&count, Type::Caption.size(), mid));
        right = count_at.x - Space::SM;
        painter.galley(count_at, count, tokens.text_faint);
        if hidden_attention {
            painter.circle_filled(pos2(right - Size::DOT / 2.0, mid), Size::DOT / 2.0, tokens.warning);
            right -= Size::DOT + Space::SM;
        }

        let name_rect = Rect::from_min_max(pos2(x, rect.top()), pos2(right.max(x), rect.bottom()));
        if self.renaming.as_ref().is_some_and(|r| r.is(&Target::Group(group.id.clone()))) {
            let field = name_rect.shrink2(vec2(0.0, Space::XS));
            inline_rename::show(&mut self.renaming, ui, field, Type::Control, actions);
            return;
        }
        let font = Type::Control.font();
        let name = painter.layout_no_wrap(drawable(ui.ctx(), &font, &group.name).into_owned(), font, tokens.text);
        painter.with_clip_rect(name_rect.intersect(painter.clip_rect())).galley(
            pos2(x, cap_top(&name, Type::Control.size(), mid)),
            name,
            tokens.text,
        );

        controller().arm(&response, Dragging::Group(folder.run));
        // A release that ends a drag is not a click.
        if !drag::any_active(ui.ctx()) {
            // A click folds or unfolds at once; Rename… in its menu renames.
            if inline_rename::requested(ui.ctx(), &Target::Group(group.id.clone())) {
                self.renaming = Some(Rename::group(&group.id, &group.name));
            } else if response.clicked() {
                actions.push(ChromeAction::Workspace(WorkspaceOp::ToggleGroup(group.id.clone())));
            }
        }
        group_menu(&response, group);
    }

    #[allow(clippy::too_many_arguments)]
    fn workspace(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        frame: &Frame,
        rect: Rect,
        index: usize,
        ring: bool,
        actions: &mut Vec<ChromeAction>,
    ) {
        let tokens = frame.cx.tokens;
        let model = frame.cx.model;
        let Some(ws) = model.workspaces.get(index) else { return };
        let active = model.active == Some(index);
        let clip = painter.clip_rect();
        let response =
            ui.interact(rect.intersect(clip), egui::Id::unique(("boo.workspaces.row", ws.id)), Sense::click_and_drag());
        // The pointer, not `response`: the close button on top takes the row's hover.
        let hovered = ui.rect_contains_pointer(rect.intersect(clip)) && self.drag.is_none();
        // A tab dropped on the row moves to this workspace.
        #[cfg(feature = "tab-drag")]
        super::tab_drag::publish_workspace(ui.ctx(), index, rect.intersect(clip));
        if active {
            painter.rect_filled(rect, Radius::CONTROL, tokens.tab_active);
        } else if hovered {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover);
        }
        if ring {
            painter.rect_stroke(
                rect,
                Radius::CONTROL,
                Stroke::new(Size::DROP_LINE, tokens.accent),
                egui::StrokeKind::Inside,
            );
        }
        let mid = rect.center().y;
        let icon = pos2(rect.left() + Space::XS + IconSize::LARGE / 2.0, mid);
        let color = ws.color.map(rgb);
        if ws.pinned {
            paint_icon(painter, icon, Icon::Pin, IconSize::STANDARD, color.unwrap_or(tokens.text_muted));
        } else {
            painter.circle_filled(icon, Size::DOT / 2.0, color.unwrap_or(tokens.neutral));
        }
        let left = icon.x + IconSize::LARGE / 2.0 + Space::SM;

        // The trailing slot: close on hover, else the agents' state.
        let slot = Rect::from_center_size(
            pos2(rect.right() - Space::XS - Size::CLOSE / 2.0, mid),
            vec2(Size::CLOSE, Size::CLOSE),
        );
        let closable = !ws.pinned && model.workspaces.len() > 1 && self.renaming.is_none();
        let mut close_hovered = false;
        if closable && hovered {
            let close =
                ui.interact(slot.intersect(clip), egui::Id::unique(("boo.workspaces.close", ws.id)), Sense::CLICK);
            close_hovered = close.hovered();
            if close_hovered {
                painter.rect_filled(slot, Radius::SM, tokens.hover_strong);
            }
            paint_icon(
                painter,
                slot.center(),
                Icon::X,
                IconSize::INLINE,
                if close_hovered { tokens.text } else { tokens.text_muted },
            );
            if close.clicked() {
                actions.push(ChromeAction::AskClose(ws.id));
            }
        } else if let Some(state) = frame.states.get(index).copied().flatten() {
            let id = egui::Id::unique(("boo.workspaces.status", ws.id));
            agent_status::paint(ui.ctx(), painter, id, slot.center(), Status::from_state(state), None, tokens);
        }
        let right = slot.left() - Space::XS;

        if self.renaming.as_ref().is_some_and(|r| r.is(&Target::Workspace(ws.id))) {
            let field =
                Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom())).shrink2(vec2(0.0, Space::XS));
            inline_rename::show(&mut self.renaming, ui, field, Type::Control, actions);
            return;
        }

        // The name, then the branch in mono, faint.
        let (style, ink) = if active { (Type::ControlStrong, tokens.text) } else { (Type::Control, tokens.text) };
        let font = style.font();
        let name = painter.layout_no_wrap(drawable(ui.ctx(), &font, &ws.name).into_owned(), font.clone(), ink);
        let room = (right - left).max(0.0);
        let truncated = name.size().x > room + 0.5;
        let name = if truncated {
            let text = drawable(ui.ctx(), &font, &ws.name).into_owned();
            let mut job = egui::text::LayoutJob::simple_singleline(text, font, ink);
            job.wrap = egui::text::TextWrapping::truncate_at_width(room);
            ui.fonts_mut(|fonts| fonts.layout_job(job))
        } else {
            name
        };
        let name_width = name.size().x;
        painter
            .with_clip_rect(Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom())).intersect(clip))
            .galley(pos2(left, cap_top(&name, style.size(), mid)), name, ink);
        if let Some(branch) = ws.branch.as_deref().filter(|_| !truncated) {
            let x = left + name_width + Space::SM;
            if x < right {
                let font = Type::MonoCaption.font();
                let label =
                    painter.layout_no_wrap(drawable(ui.ctx(), &font, branch).into_owned(), font, tokens.text_faint);
                let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(right, rect.bottom())).intersect(clip);
                painter.with_clip_rect(clip).galley(
                    pos2(x, cap_top(&label, Type::MonoCaption.size(), mid)),
                    label,
                    tokens.text_faint,
                );
            }
        }

        if close_hovered {
            return;
        }
        let response =
            if truncated && self.drag.is_none() { response.on_hover_text(Type::Body.rich(&ws.name)) } else { response };
        if !ws.pinned {
            controller().arm(&response, Dragging::Workspace(index));
        }
        // A release that ends a drag is not a click.
        let settled = !drag::any_active(ui.ctx());
        if !settled {
            // The release ended a drag.
        } else if response.double_clicked() {
            self.renaming = Some(Rename::workspace(ws.id, &ws.name));
        } else if response.clicked() && !active {
            actions.push(ChromeAction::Switch(index));
        } else if response.middle_clicked() && closable {
            actions.push(ChromeAction::AskClose(ws.id));
        }
        let group = frame.entries.get(index).and_then(|e| e.group);
        workspace_menu(&response, &model.workspaces, index, group, &frame.groups);
    }

    /// Follows a drag: the ghost under the pointer (sliding back on Escape),
    /// and the drop on release.
    fn finish_drag(
        &mut self,
        ui: &egui::Ui,
        frame: &Frame,
        drop: Option<(WorkspaceOp, Shown)>,
        actions: &mut Vec<ChromeAction>,
    ) {
        let ctx = ui.ctx();
        let (drag, ghost) = match controller().update(ctx) {
            Step::Idle => return,
            Step::Dropped { payload, pointer } => {
                actions.extend(drop.map(|(op, _)| ChromeAction::Workspace(op)));
                // Out of every window: the workspace gets one of its own there.
                if let (Dragging::Workspace(index), Some(frame)) = (payload, super::drag::detach_frame(ctx, pointer)) {
                    actions.push(ChromeAction::DetachWorkspace { index, frame });
                }
                return;
            }
            Step::Dragging { payload, ghost, .. } => {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
                (payload, ghost)
            }
            Step::Returning { payload, ghost } => (payload, ghost),
        };
        let label = match &drag {
            Dragging::Workspace(index) => frame.cx.model.workspaces.get(*index).map(|ws| ws.name.clone()),
            Dragging::Group(run) => {
                frame.layout.run_groups.get(*run).and_then(|g| frame.groups.get(*g)).map(|g| g.name.clone())
            }
        };
        if let Some(label) = label {
            paint_ghost(ctx, frame, ghost, &label);
        }
    }
}

/// What a pending drop shows.
#[derive(Clone, Debug, PartialEq)]
enum Shown {
    /// The insertion line before this index.
    Line(usize),
    /// This folder (run) takes the workspace.
    Folder(usize),
    /// This workspace takes it as a stack.
    Ring(usize),
}

#[derive(Clone, Copy)]
struct Folder {
    run: usize,
    group: usize,
    count: usize,
    collapsed: bool,
}

/// An icon turned by `angle` radians about its center.
fn paint_rotated_icon(painter: &egui::Painter, center: Pos2, icon: Icon, angle: f32, color: Color32) {
    let galley = painter.layout_no_wrap(icon.char().to_string(), Icon::font(IconSize::INLINE), color);
    let half = galley.size() / 2.0;
    let rot = egui::emath::Rot2::from_angle(angle);
    let pos = center - rot * half;
    painter.add(TextShape::new(pos, galley, color).with_angle(angle));
}

/// A copy of the dragged row at `rect`.
fn paint_ghost(ctx: &egui::Context, frame: &Frame, rect: Rect, label: &str) {
    let tokens = frame.cx.tokens;
    drag::paint_ghost(ctx, "workspace_row", rect, Radius::CONTROL, |painter| {
        painter.rect_filled(rect, Radius::CONTROL, tokens.floating);
        painter.rect_stroke(rect, Radius::CONTROL, Stroke::new(1.0, tokens.border), egui::StrokeKind::Inside);
        let font = Type::Control.font();
        let label = drawable(ctx, &font, label).into_owned();
        painter.with_clip_rect(rect.shrink(Space::XS)).text(
            pos2(rect.left() + Space::MD, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            font,
            tokens.text,
        );
    });
}
