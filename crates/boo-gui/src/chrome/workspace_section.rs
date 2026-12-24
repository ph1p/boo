//! The workspace section at the top of the sidebar card (`workspacesSlot =
//! sidebar`): pinned workspaces under a "Pinned" heading, then the rest,
//! with groups as folders. Rows are [`Size::ROW`] tall. A click shows a
//! workspace, a middle click or the hover close button asks to close it, a
//! double click renames it (a folder too, [`super::inline_rename`]), a
//! right click opens the workspace menu the strip uses. A drag reorders,
//! stacks or moves into and out of groups by the strip's rules
//! ([`super::workspace_drop`]); loose rows and folders mix in any order. The
//! insertion line takes a folder's indent, and the folder lights up, when a
//! drop lands between its members. In the sidebar it is a panel of the
//! column: it fills the card it gets, which resizes and moves like any
//! island, and scrolls on its own.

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
use super::workspace_strip::metrics::{FILL_INK, SLIDE_SECS};
use super::workspace_strip::Slide;
use super::{ChromeAction, Cx};
use crate::workspaces::attention_counts;
use crate::workspaces::pull_request::Tone;

/// The widest the rows get: a wide pane centres them at this width.
const LIST_MAX: f32 = 420.0;
/// Between two folder islands that follow each other.
const ISLAND_GAP: f32 = Space::XS;
/// From a folder island's right edge to its members' fills.
const ISLAND_INSET: f32 = Space::XXS;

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
        // A nested row sits inside its folder's island: kept off its edge.
        let (indent, inset) = if nested { (Space::XL, ISLAND_INSET) } else { (0.0, 0.0) };
        Rect::from_min_max(
            pos2(self.view.left() + indent, self.origin + top),
            pos2(self.view.right() - inset, self.origin + top + Size::ROW),
        )
    }
}

impl WorkspaceSection {
    /// A rename field has the keyboard.
    pub fn renaming(&self) -> bool {
        self.renaming.is_some()
    }

    /// The list inside its card: the "+" on the header row, then the rows.
    /// The same in the sidebar column and in a pane of panels.
    pub fn show_card(
        &mut self,
        ui: &mut egui::Ui,
        card: &crate::plugin_host::WorkspacesCard,
        cx: &Cx,
        actions: &mut Vec<ChromeAction>,
    ) {
        if card.row.width() >= Size::CONTROL_SM {
            new_button(ui, card.row, actions);
        }
        self.show(ui, card.body, cx, actions);
        crate::digits::mark(ui, card.body, crate::digits::Level::Workspaces);
    }

    /// Draws the section from the top of `rect` and returns the height it
    /// took, separator included.
    pub fn show(&mut self, ui: &mut egui::Ui, rect: Rect, cx: &Cx, actions: &mut Vec<ChromeAction>) {
        let model = cx.model;
        let groups =
            crate::chrome::tmux_session::with_sessions(cx.core.read_settings(|settings| settings.workspace_groups()));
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

        let section = rect;
        // In a wide pane the rows keep a readable width, centred, so a
        // status stays beside its name instead of across the pane.
        let view = section.shrink2(vec2(Space::SM, Space::XS));
        let view = Rect::from_center_size(view.center(), vec2(view.width().min(LIST_MAX), view.height()));
        let hovered = ui.rect_contains_pointer(section);
        if hovered {
            self.scroll -= ui.input(|i| i.smooth_scroll_delta.y);
        }
        self.drag = controller().dragging(ui.ctx());
        // A workspace or tab dragged near the list's ends scrolls it, so a
        // row out of view can still take the drop.
        if self.drag.is_some() {
            self.scroll += drag::edge_autoscroll(ui.ctx(), view, true);
        }
        #[cfg(feature = "tab-drag")]
        {
            self.scroll += super::tab_drag::autoscroll(ui.ctx(), view, true);
        }
        self.scroll = list::clamp_scroll(self.scroll, layout.height(), view.height());
        let frame = Frame { cx, groups, entries, layout, states, view, origin: view.top() - self.scroll };

        let painter = ui.painter().with_clip_rect(section);
        let pointer = ui.ctx().pointer_interact_pos();
        let drop = self.drop_op(&frame, pointer);
        // A workspace dragged in another window, over this list: where it
        // lands. Among the top level after the pinned, as on the strip: a
        // drop between pinned ones lands just after them.
        let ctx = ui.ctx().clone();
        let lead = frame.cx.model.workspaces.iter().take_while(|ws| ws.pinned).count();
        let incoming = self
            .drag
            .is_none()
            .then(|| drag::incoming(&ctx))
            .flatten()
            .filter(|incoming| frame.view.expand(Space::SM).contains(incoming.at))
            .map(|incoming| (frame.layout.hover_at(incoming.at.y - frame.origin).insertion.max(lead), incoming.name));
        drag::offer(&ctx, incoming.as_ref().map(|(at, _)| *at));
        let shown = drop.as_ref().map(|(_, shown)| shown.clone()).or(incoming.as_ref().map(|(at, _)| Shown::Line(*at)));
        let gap = open_gap(&frame, self.drag.as_ref(), shown.as_ref());
        let lift = self.drag.as_ref().and_then(|drag| Lift::new(&ctx, &frame, drag, &gap));
        let room = Room { gap, lift, incoming: incoming.map(|(_, name)| name) };
        self.draw_rows(ui, &painter, &frame, shown.as_ref(), &room, actions);
        self.finish_drag(ui, &frame, drop, actions);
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
        shown: Option<&Shown>,
        room: &Room,
        actions: &mut Vec<ChromeAction>,
    ) {
        let ctx = ui.ctx().clone();
        let clip = painter.clip_rect();
        let tokens = frame.cx.tokens;
        let lifted = |i: usize| room.lift.as_ref().filter(|lift| lift.rows.contains(&i));
        // Where each row stands this frame: slid aside for room a drag
        // opens, or carried with the lifted rows.
        let tops: Vec<f32> = frame
            .layout
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| match lifted(i) {
                Some(lift) => row.top + lift.offset,
                None => row.top + room.gap.shift(&ctx, i, row.top),
            })
            .collect();
        // A line between two members of a folder: the drop joins it.
        let joins = match shown {
            Some(Shown::Line(to)) => frame.layout.runs.iter().position(|r| r.start < *to && *to < r.end),
            _ => None,
        };
        // A lone row lifted out of a folder takes the indent of where it
        // lands.
        let nests = |i: usize, nested: bool| match room.lift.as_ref() {
            Some(lift) if lift.rows == (i..i + 1) && room.gap.moving() => joins.is_some(),
            _ => nested,
        };
        // The lifted rows float on one faint panel.
        if let Some(lift) = room.lift.as_ref().filter(|lift| lift.fade > 0.0) {
            let (_, height) = span(frame, &lift.rows);
            let first = &frame.layout.rows[lift.rows.start];
            let nested = matches!(first.kind, RowKind::Workspace { nested: true, .. });
            let indent = if nests(lift.rows.start, nested) { Space::XL } else { 0.0 };
            let top = frame.origin + tops[lift.rows.start];
            let rect =
                Rect::from_min_max(pos2(frame.view.left() + indent, top), pos2(frame.view.right(), top + height));
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover.gamma_multiply(lift.fade));
        }
        // A workspace from another window: a faint row where it would land.
        if let (Some(name), Some((line, _))) = (&room.incoming, room.gap.open) {
            let id = egui::Id::unique("boo.workspaces.incoming").with(ctx.viewport_id());
            let top = Motion::ease(&ctx, id, line, SLIDE_SECS);
            let rect = frame.row_rect(top, joins.is_some());
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover);
            let mut ink = painter.clone();
            ink.multiply_opacity(FILL_INK);
            let mid = rect.center().y;
            ink.circle_filled(
                pos2(rect.left() + Space::XS + IconSize::LARGE / 2.0, mid),
                Size::DOT / 2.0,
                tokens.neutral,
            );
            let font = Type::Control.font();
            let name = ink.layout_no_wrap(drawable(&ctx, &font, name).into_owned(), font, tokens.text);
            let at =
                pos2(rect.left() + Space::XS + IconSize::LARGE + Space::SM, cap_top(&name, Type::Control.size(), mid));
            ink.with_clip_rect(rect.intersect(clip)).galley(at, name, tokens.text);
            ctx.request_repaint();
        }
        // An open folder and its members sit on one soft island.
        let mut island: Option<(f32, f32, f32)> = None;
        let paint_island = |(top, bottom, ink): (f32, f32, f32)| {
            // Kept apart from a neighbouring island by a small gap.
            let rect = Rect::from_min_max(
                pos2(frame.view.left(), frame.origin + top + ISLAND_GAP / 2.0),
                pos2(frame.view.right(), frame.origin + bottom - ISLAND_GAP / 2.0),
            );
            if rect.intersects(clip) {
                painter.rect_filled(rect, Radius::CONTROL, tokens.theme.subtle_fill.gamma_multiply(ink));
            }
        };
        for (i, (row, top)) in frame.layout.rows.iter().zip(&tops).enumerate() {
            let ink = lifted(i).map_or(1.0, Lift::ink);
            match &row.kind {
                RowKind::Folder { collapsed: false, .. } => {
                    if let Some(span) = island.take() {
                        paint_island(span);
                    }
                    island = Some((*top, top + row.height, ink));
                }
                // A member lifted out of its folder leaves the island.
                RowKind::Workspace { nested: true, .. }
                    if room.lift.as_ref().is_some_and(|lift| lift.rows == (i..i + 1)) => {}
                RowKind::Workspace { nested: true, .. } => {
                    if let Some(span) = island.as_mut() {
                        span.1 = top + row.height;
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
        for (i, (row, top)) in frame.layout.rows.iter().zip(&tops).enumerate() {
            let top = *top;
            // The lifted rows draw faint, wherever they float.
            let mut painter = painter.clone();
            if let Some(lift) = lifted(i) {
                painter.multiply_opacity(lift.ink());
            }
            match &row.kind {
                RowKind::Heading(heading) => {
                    let rect = frame.row_rect(top, false);
                    if rect.intersects(clip) {
                        Self::heading(&painter, frame, rect, *heading);
                    }
                }
                RowKind::Folder { run, group, count, collapsed, hidden_attention } => {
                    let rect = frame.row_rect(top, false);
                    if !rect.intersects(clip) {
                        continue;
                    }
                    let target = shown == Some(&Shown::Folder(*run)) || joins == Some(*run);
                    let folder = Folder { run: *run, group: *group, count: *count, collapsed: *collapsed };
                    self.folder(ui, &painter, frame, rect, folder, *hidden_attention, target, actions);
                }
                RowKind::Workspace { index, nested } => {
                    let rect = frame.row_rect(top, nests(i, *nested));
                    if !rect.intersects(clip) {
                        continue;
                    }
                    let ring = shown == Some(&Shown::Ring(*index));
                    if row.height >= Size::ROW {
                        self.workspace(ui, &painter, frame, rect, *index, ring, actions);
                        continue;
                    }
                    // Half folded: the part of the row its share leaves,
                    // fading with it.
                    let band = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + row.height.min(Size::ROW)));
                    let mut part = painter.with_clip_rect(band.intersect(clip));
                    part.multiply_opacity(row.height.min(Size::ROW) / Size::ROW);
                    self.workspace(ui, &part, frame, rect, *index, ring, actions);
                }
            }
        }
    }

    /// "Pinned", or "Workspaces" with a new-workspace button.
    fn heading(painter: &egui::Painter, frame: &Frame, rect: Rect, heading: Heading) {
        let tokens = frame.cx.tokens;
        let text = match heading {
            Heading::Pinned => "Pinned",
            Heading::Workspaces => {
                let y = rect.top() + Size::ROW * list::RULE_SHARE / 2.0;
                let x = rect.left() + Space::XS..=rect.right() - Space::XS;
                painter.hline(x, y, Stroke::new(Size::HAIRLINE, tokens.border));
                return;
            }
        };
        let job = egui::text::LayoutJob::single_section(text.to_string(), Type::Section.format(tokens.text_muted));
        let galley = painter.layout_job(job);
        let at = pos2(rect.left() + Space::XS, cap_top(&galley, Type::Section.size(), rect.center().y));
        painter.galley(at, galley, tokens.text_muted);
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

        // While folded, its count (and a badge for a hidden member that needs
        // the user) on the right. An open folder shows its members instead,
        // as the titlebar tray does.
        let mut right = rect.right() - Space::SM;
        if folder.collapsed {
            let font = Type::Caption.font();
            let count = painter.layout_no_wrap(folder.count.to_string(), font, tokens.text_muted);
            let count_at = pos2(right - count.size().x, cap_top(&count, Type::Caption.size(), mid));
            right = count_at.x - Space::SM;
            painter.galley(count_at, count, tokens.text_muted);
        }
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
        drag::grab_on_hover(&response);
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
            painter.rect_filled(rect, Radius::CONTROL, tokens.selected);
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
            // Painted at the close size, it takes clicks on a control's
            // square: an 18pt target is easy to miss.
            let target = Rect::from_center_size(slot.center(), vec2(Size::CONTROL_SM, Size::CONTROL_SM));
            let close =
                ui.interact(target.intersect(clip), egui::Id::unique(("boo.workspaces.close", ws.id)), Sense::CLICK);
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
        let mut right = slot.left() - Space::XS;
        let renaming = self.renaming.as_ref().is_some_and(|r| r.is(&Target::Workspace(ws.id)));

        // The branch's pull request; a click opens it.
        let mut on_pull_request = false;
        if let Some(pr) = ws.pull_request().filter(|_| !renaming) {
            let spot = Rect::from_min_max(pos2(right - Size::CLOSE, rect.top()), pos2(right, rect.bottom()));
            right = spot.left() - Space::XS;
            let id = egui::Id::unique(("boo.workspaces.pull_request", ws.id));
            let link = ui.interact(spot.intersect(clip), id, Sense::CLICK);
            on_pull_request = link.hovered();
            let color = match pr.tone() {
                Tone::Bad => tokens.error,
                Tone::Waiting => tokens.warning,
                Tone::Good => tokens.success,
                Tone::Quiet if on_pull_request => tokens.text,
                Tone::Quiet => tokens.text_muted,
            };
            paint_icon(painter, spot.center(), pr.icon(), IconSize::INLINE, color);
            if link.clicked() {
                actions.push(ChromeAction::OpenLink(pr.url.clone()));
            }
            if self.drag.is_none() {
                link.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(Type::Body.rich(format!(
                    "#{} {}\n{}",
                    pr.number,
                    pr.title,
                    pr.status()
                )));
            }
        }

        if renaming {
            let field =
                Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom())).shrink2(vec2(0.0, Space::XS));
            inline_rename::show(&mut self.renaming, ui, field, Type::Control, actions);
            return;
        }

        // The name, then the branch in mono, muted.
        // Regular weight when active too: bold would widen and shift the name.
        let ink = tokens.text;
        let font = Type::Control.font();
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
            .galley(pos2(left, cap_top(&name, Type::Control.size(), mid)), name, ink);
        if let Some(branch) = ws.branch_name().filter(|_| !truncated) {
            let x = left + name_width + Space::SM;
            if x < right {
                let font = Type::MonoCaption.font();
                // Cut short, it ends in "…" instead of a hard clip.
                let text = drawable(ui.ctx(), &font, branch).into_owned();
                let mut job = egui::text::LayoutJob::simple_singleline(text, font, tokens.text_muted);
                job.wrap = egui::text::TextWrapping::truncate_at_width(right - x);
                let label = painter.layout_job(job);
                let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(right, rect.bottom())).intersect(clip);
                painter.with_clip_rect(clip).galley(
                    pos2(x, cap_top(&label, Type::MonoCaption.size(), mid)),
                    label,
                    tokens.text_muted,
                );
            }
        }

        if close_hovered || on_pull_request {
            return;
        }
        let response =
            if truncated && self.drag.is_none() { response.on_hover_text(Type::Body.rich(&ws.name)) } else { response };
        if !ws.pinned {
            controller().arm(&response, Dragging::Workspace(index));
            drag::grab_on_hover(&response);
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
        let (drag, ghost, pointer) = match controller().update(ctx) {
            Step::Idle => return,
            Step::Dropped { payload, pointer } => {
                actions.extend(drop.map(|(op, _)| ChromeAction::Workspace(op)));
                // Far from the list: onto another window, or into one of its own.
                if let Dragging::Workspace(index) = payload {
                    actions.extend(drag::drop_away(ctx, pointer, index, frame.view));
                }
                return;
            }
            Step::Dragging { payload, ghost, pointer } => {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
                (payload, ghost, Some(pointer))
            }
            Step::Returning { payload, ghost } => {
                drag::end_flight(ctx);
                (payload, ghost, None)
            }
        };
        // Far from the list, a release opens a window: the ghost shows one.
        let window = match (&drag, pointer) {
            (Dragging::Workspace(index), Some(pointer)) => {
                let name = frame.cx.model.workspaces.get(*index).map_or("", |ws| ws.name.as_str());
                Some((pointer, drag::follow_away(ctx, pointer, frame.view, name)))
            }
            _ => None,
        };
        let label = match &drag {
            Dragging::Workspace(index) => frame.cx.model.workspaces.get(*index).map(|ws| ws.name.clone()),
            Dragging::Group(run) => {
                frame.layout.run_groups.get(*run).and_then(|g| frame.groups.get(*g)).map(|g| g.name.clone())
            }
        };
        if let Some(label) = label {
            paint_ghost(ctx, frame, ghost, &label, window);
        }
    }
}

/// The rows a drag lifts: a workspace row, or a folder with its members.
fn lifted_rows(frame: &Frame, drag: &Dragging) -> Option<std::ops::Range<usize>> {
    let rows = &frame.layout.rows;
    let first = rows.iter().position(|row| match (&row.kind, drag) {
        (RowKind::Workspace { index, .. }, Dragging::Workspace(from)) => index == from,
        (RowKind::Folder { run, .. }, Dragging::Group(from)) => run == from,
        _ => false,
    })?;
    let Dragging::Group(run) = drag else { return Some(first..first + 1) };
    let members = frame.layout.runs.get(*run)?.clone();
    let end = (first + 1..rows.len())
        .find(|i| !matches!(rows[*i].kind, RowKind::Workspace { index, .. } if members.contains(&index)))
        .unwrap_or(rows.len());
    Some(first..end)
}

/// Where `rows` rest and how much room they take, up to the next row.
fn span(frame: &Frame, rows: &std::ops::Range<usize>) -> (f32, f32) {
    let layout = &frame.layout;
    let top = layout.rows[rows.start].top;
    let end = layout.rows.get(rows.end).map_or(layout.height(), |row| row.top);
    (top, end - top)
}

/// The room a drop line opens: the lifted rows' size, which leave a hole
/// where they rest, or one row for a workspace from another window.
fn open_gap(frame: &Frame, drag: Option<&Dragging>, shown: Option<&Shown>) -> Slide {
    let rest = Slide::at_rest(frame.cx.model.workspaces.iter().map(|ws| ws.id));
    let Some(Shown::Line(to)) = shown else { return rest };
    let line = frame.layout.indicator_y(*to);
    let hole = drag.and_then(|drag| lifted_rows(frame, drag)).map(|rows| span(frame, &rows));
    let room = hole.map_or(Size::ROW, |(_, room)| room);
    Slide { open: Some((line, room)), hole, ..rest }
}

/// The rows a drag lifts, sliding as one faint panel into the room it
/// opens.
struct Lift {
    rows: std::ops::Range<usize>,
    /// How far they stand from where they rest.
    offset: f32,
    /// 0 at rest, 1 once they float.
    fade: f32,
}

impl Lift {
    fn new(ctx: &egui::Context, frame: &Frame, drag: &Dragging, gap: &Slide) -> Option<Self> {
        let rows = lifted_rows(frame, drag)?;
        let (top, _) = span(frame, &rows);
        // The room opens below the line when the hole sits above it.
        let target = match (gap.open, gap.moving()) {
            (Some((line, room)), true) if line > top => line - room - top,
            (Some((line, _)), true) => line - top,
            _ => 0.0,
        };
        // One id per window; a new drag (a new press) starts the slide
        // over, so it begins where its rows rest, not where the last ended.
        let press = ctx.input(|i| i.pointer.press_origin()).unwrap_or_default();
        let drag = u64::from(press.x.to_bits()) << 32 | u64::from(press.y.to_bits());
        let id = egui::Id::unique("boo.workspaces.lift").with(ctx.viewport_id());
        let offset = super::workspace_strip::tween(ctx, id, target, SLIDE_SECS, drag);
        let fade = ctx.animate_bool_with_time(id.with("fade"), gap.moving(), Motion::secs(ctx, SLIDE_SECS));
        Some(Lift { rows, offset, fade })
    }

    fn ink(&self) -> f32 {
        1.0 - self.fade * (1.0 - FILL_INK)
    }
}

/// What moves this frame: the room a drop opens, the rows a drag lifts and
/// the name of a workspace dragged in from another window.
struct Room {
    gap: Slide,
    lift: Option<Lift>,
    incoming: Option<String>,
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

/// A copy of the dragged row at `rect`; with `window`, the pointer and how
/// far it grew into a window a release would open.
fn paint_ghost(ctx: &egui::Context, frame: &Frame, rect: Rect, label: &str, window: Option<(Pos2, f32)>) {
    let tokens = frame.cx.tokens;
    if let Some(away) = window.filter(|(_, t)| *t > 0.0) {
        return drag::paint_window_ghost(ctx, "workspace_row", away, rect, Radius::CONTROL, label, tokens);
    }
    drag::paint_ghost(ctx, "workspace_row", rect, Radius::CONTROL, |painter| {
        painter.rect_filled(rect, Radius::CONTROL, tokens.floating);
        painter.rect_stroke(
            rect,
            Radius::CONTROL,
            Stroke::new(Size::HAIRLINE, tokens.border),
            egui::StrokeKind::Inside,
        );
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

/// "+" for a new workspace at the right of `row`, the card header's room
/// for actions: a plugin header action, so it lines up and looks like one.
pub fn new_button(ui: &mut egui::Ui, row: Rect, actions: &mut Vec<ChromeAction>) {
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(row)
            .layout(egui::Layout::right_to_left(egui::Align::Center))
            .id_salt("boo.workspaces.new"),
    );
    ui.set_clip_rect(row);
    if boo_plugin::ui::action(&mut ui, Icon::Plus, "New Workspace\u{2026}").clicked() {
        // Asks for the folder, like Open Folder.
        actions.push(ChromeAction::Run(crate::keys::Action::OpenFolder));
    }
}

/// Pictures of the list as a card in a pane; `#[ignore]`d (they need a
/// GPU), see [`super::snapshot`].
#[cfg(test)]
mod snapshots {
    use boo_core::agents::State;
    use boo_core::pane::WorkspaceColor;
    use boo_core::workspace::WorkspaceGroup;
    use boo_core::Id;
    use boo_plugin::style::{Radius, Space, Type};
    use eframe::egui::{pos2, vec2, Align2, Rect, Stroke, StrokeKind};

    use super::super::snapshot::{self, Shot};
    use super::*;
    use crate::workspaces::pull_request::{self, Checks, PullRequest, Review};
    use crate::workspaces::{AgentRow, WorkspaceInfo};

    fn workspace(name: &str, color: Option<[u8; 3]>, branch: Option<&str>, pinned: bool) -> WorkspaceInfo {
        WorkspaceInfo {
            id: Id::new(),
            name: name.into(),
            color,
            pinned,
            branch: branch.map(Into::into),
            panes: 1,
            tabs: vec![Id::new()],
            folder: "/tmp".into(),
        }
    }

    #[test]
    #[ignore]
    fn snapshot_workspaces_card() {
        let roster = vec![
            workspace("boo", Some([0x4c, 0x8d, 0xf6]), Some("main"), true),
            workspace("api", None, Some("feat/auth"), false),
            workspace("docs", Some([0xe0, 0x6c, 0x75]), None, false),
            workspace("web", Some([0x98, 0xc3, 0x79]), None, false),
            workspace("design-system", Some([0xc6, 0x78, 0xdd]), None, false),
            workspace("infra", None, None, false),
            workspace("release", Some([0xe5, 0xc0, 0x7b]), Some("release/1.78"), false),
        ];
        let group = |id: &str, name: &str, members: &[usize]| WorkspaceGroup {
            id: id.into(),
            name: name.into(),
            is_collapsed: false,
            members: members.iter().map(|&i| roster[i].id.to_string()).collect(),
            color: WorkspaceColor::None,
            custom_color_hex: None,
        };
        let groups = [group("g1", "frontend", &[3, 4]), group("g2", "ops", &[5, 6])];
        // "ops" folded: its count and the badge for its failed member show.
        let folded = [groups[0].clone(), WorkspaceGroup { is_collapsed: true, ..groups[1].clone() }];
        // (case, size, groups, active)
        for (case, size, shown, active) in [
            ("wide", vec2(560.0, 420.0), &groups[..], 1),
            ("narrow", vec2(240.0, 420.0), &groups[..], 1),
            ("nested-active", vec2(300.0, 420.0), &groups[..], 3),
            ("collapsed", vec2(300.0, 360.0), &folded[..], 1),
            ("flat", vec2(320.0, 300.0), &[][..], 1),
        ] {
            snapshot::core().write_settings(|s| s.set_workspace_groups(shown));
            for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
                let mut model = snapshot::model();
                model.workspaces = roster.clone();
                let pulls = [(1, Checks::Failed), (6, Checks::Passed)];
                for (i, checks) in pulls {
                    model.workspaces[i].branch.as_mut().unwrap().pull_request = Some(PullRequest {
                        number: 42,
                        title: "Sign in with a passkey".into(),
                        url: "https://github.com/acme/api/pull/42".into(),
                        state: pull_request::State::Open,
                        checks,
                        review: Review::Open,
                    });
                }
                model.active = Some(active);
                let states = [(1, State::Working), (2, State::NeedsInput), (5, State::Error), (4, State::Done)];
                model.agents = states
                    .iter()
                    .map(|&(i, state)| AgentRow {
                        tab: model.workspaces[i].tabs[0],
                        handle: String::new(),
                        name: String::new(),
                        state,
                        attention: false,
                        detail: String::new(),
                    })
                    .collect::<Vec<_>>()
                    .into();
                let name = format!("ws-card-{case}-{suffix}");
                let shot = Shot { name: &name, theme, size, pointer: None };
                let mut section = WorkspaceSection::default();
                let path = shot.render(&model, |ui, cx| {
                    let painter = ui.painter().clone();
                    let card = Rect::from_min_size(pos2(8.0, 8.0), size - vec2(16.0, 16.0));
                    painter.rect_filled(card, Radius::ISLAND, cx.tokens.pane);
                    painter.rect_stroke(card, Radius::ISLAND, Stroke::new(1.0, cx.tokens.border), StrokeKind::Inside);
                    let head = Rect::from_min_size(card.min, vec2(card.width(), 32.0));
                    painter.text(
                        pos2(head.left() + Space::MD, head.center().y),
                        Align2::LEFT_CENTER,
                        "Workspaces",
                        Type::Body.font(),
                        cx.tokens.text_muted,
                    );
                    painter.hline(head.x_range(), head.bottom(), Stroke::new(1.0, cx.tokens.border));
                    let body = Rect::from_min_max(pos2(card.left(), head.bottom()), card.max);
                    let mut actions = Vec::new();
                    section.show(ui, body, cx, &mut actions);
                });
                eprintln!("{}", path.display());
            }
        }
        snapshot::core().write_settings(|s| s.set_workspace_groups(&[]));
    }
}
