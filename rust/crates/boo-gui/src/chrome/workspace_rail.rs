//! The workspace rail: a [`Size::SIDEBAR_RAIL`] column of [`Size::RAIL_TILE`]
//! tiles in the list's order, then a new-workspace tile. A workspace tile
//! shows its colour and initial (a pin when pinned), a ring when shown, and
//! a badge when an agent in it waits for the user. A click shows the
//! workspace; a right click opens the workspace menu.
//!
//! A group is a tray behind a folder tile and its members' tiles; a
//! collapsed group shows only its active member. A click on the folder
//! collapses or expands it, a right click opens the group's menu.
//!
//! Tiles drag: a line marks where one lands, a wash on a tray it joins
//! (dropped on the folder or between two members), a ring on a tile it
//! stacks onto. A folder drags its whole group. A double click on a tile,
//! or Rename… in a folder's menu, renames it in a field beside the rail.
//!
//! It is its own part for `workspacesSlot = rail`, beside the sidebar, and
//! what a sidebar collapsed to its rail draws for `workspacesSlot = sidebar`.

use std::ops::Range;

use boo_core::settings::WorkspacesSlot;
use boo_core::workspace::WorkspaceGroup;
use boo_plugin::style::{paint_icon, Icon, IconSize, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Rect, Sense, Stroke, StrokeKind};

use super::agent_status::{paint_badge, Status};
use super::inline_rename::{self, Rename, Target};
use super::text::cap_top;
use super::workspace_drop::{self as rules, Drop, Laid, Segment};
use super::workspace_list::{clamp_scroll, Entry};
use super::workspace_menu::{group_menu, group_of_each, group_tint, rgb, workspace_menu};
use super::workspace_ops::WorkspaceOp;
use super::{ChromeAction, Cx, Keyboard, Part, Slot};
use crate::plugin_host::PluginHost;

/// The space between tiles, and above the first.
const GAP: f32 = Space::SM;
/// How far a tray reaches past its tiles.
const TRAY_PAD: f32 = Space::XXS;
/// The tint of a tray, and of a drop's wash.
const WASH: f32 = 0.15;
/// The rename field beside the rail.
const FIELD_WIDTH: f32 = 180.0;

/// The top of tile `index`, from the top of the rail's content.
pub fn tile_top(index: usize) -> f32 {
    GAP + index as f32 * (Size::RAIL_TILE + GAP)
}

/// How tall `tiles` tiles stand, with the gap above each and below the last.
pub fn content_height(tiles: usize) -> f32 {
    tile_top(tiles)
}

/// The tile at offset `y` from the top of the content, if any.
pub fn tile_at(y: f32, tiles: usize) -> Option<usize> {
    if y < GAP {
        return None;
    }
    let step = Size::RAIL_TILE + GAP;
    let index = ((y - GAP) / step) as usize;
    let within = (y - GAP) - index as f32 * step;
    (index < tiles && within < Size::RAIL_TILE).then_some(index)
}

/// A tile's initial: the name's first letter or digit, upper-cased.
pub fn initial(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map_or_else(|| "·".to_string(), |c| c.to_uppercase().collect())
}

/// One tile of the rail, top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub enum Tile {
    /// A workspace, and the run it sits in.
    Workspace { index: usize, run: Option<usize> },
    /// A group's folder: its run (counted among the groups shown), group
    /// and members.
    Folder { run: usize, group: usize, members: Range<usize> },
    /// The new-workspace tile.
    New,
}

/// The rail's tiles for `entries` in model order: loose workspaces and
/// groups interleave; a group is its folder and its members, or only its
/// active member while `collapsed`. The new-workspace tile ends it.
pub fn tiles(entries: &[Entry], collapsed: &[bool]) -> Vec<Tile> {
    let mut out = Vec::new();
    let mut run = 0;
    for segment in rules::segments(entries, collapsed.len()) {
        match segment {
            Segment::Single(index) => out.push(Tile::Workspace { index, run: None }),
            Segment::Group(group, members) => {
                out.push(Tile::Folder { run, group, members: members.clone() });
                let shut = collapsed[group];
                out.extend(
                    members
                        .filter(|&i| !shut || entries[i].active)
                        .map(|index| Tile::Workspace { index, run: Some(run) }),
                );
                run += 1;
            }
        }
    }
    out.push(Tile::New);
    out
}

/// What the rail keeps between frames: its scroll and an open rename.
#[derive(Debug, Default)]
pub struct Rail {
    pub scroll: f32,
    renaming: Option<Rename>,
}

impl Rail {
    /// Whether a rename field is open: the part then claims the keyboard.
    pub fn renaming(&self) -> bool {
        self.renaming.is_some()
    }
}

/// What is being dragged: a workspace or a whole group.
#[derive(Clone, Copy, Debug)]
enum Dragged {
    Workspace(usize),
    Group(usize),
}

/// A drag this frame: what moves, and whether it was let go.
#[derive(Clone, Copy, Debug)]
struct Drag {
    what: Dragged,
    released: bool,
}

/// What a drop would do, as the rail shows it.
enum Shown {
    /// A wash on the tray of this run.
    Tray(usize),
    /// A ring on this workspace's tile.
    Ring(usize),
    /// A line at this height, and the tray it joins, if any.
    Line(f32, Option<usize>),
}

/// The drop layout of `tiles` whose tops (in screen points) are `tops`:
/// a loose tile is an item, a folder and its shown members one group whose
/// span is its tray.
fn laid(tiles: &[Tile], tops: &[f32]) -> Vec<Laid> {
    let span = |p: usize| tops[p]..tops[p] + Size::RAIL_TILE;
    let mut out = Vec::new();
    for (p, tile) in tiles.iter().enumerate() {
        match tile {
            Tile::Workspace { index, run: None } => out.push(Laid::Item { index: *index, span: span(p) }),
            Tile::Workspace { index, run: Some(_) } => {
                if let Some(Laid::Group { span: tray, items, .. }) = out.last_mut() {
                    tray.end = span(p).end + TRAY_PAD;
                    items.push((*index, span(p)));
                }
            }
            Tile::Folder { run, group, members } => out.push(Laid::Group {
                run: *run,
                group: *group,
                members: members.clone(),
                span: tops[p] - TRAY_PAD..span(p).end + TRAY_PAD,
                head: span(p),
                items: Vec::new(),
            }),
            Tile::New => {}
        }
    }
    out
}

/// A tray's rect: `span` tall, a little wider than the tiles at `x`.
fn tray_rect(x: f32, span: &Range<f32>) -> Rect {
    let half = Size::RAIL_TILE / 2.0 + TRAY_PAD;
    Rect::from_x_y_ranges(x - half..=x + half, span.start..=span.end)
}

/// Paints a workspace tile's face: its colour, a ring when `active`, and
/// its initial or pin.
fn paint_workspace(painter: &egui::Painter, tile: Rect, ws: &crate::workspaces::WorkspaceInfo, active: bool, cx: &Cx) {
    let tokens = cx.tokens;
    let fill = ws.color.map(rgb).unwrap_or(tokens.theme.subtle_fill);
    painter.rect_filled(tile, Radius::CONTROL, fill);
    if active {
        let ring = Stroke::new(Size::ACTIVE_RING, tokens.accent);
        painter.rect_stroke(
            tile.expand(Size::ACTIVE_RING),
            Radius::CONTROL + Size::ACTIVE_RING,
            ring,
            StrokeKind::Inside,
        );
    }
    // Text on a colour fill takes the on-accent ink.
    let ink = if ws.color.is_some() { tokens.on_accent } else { tokens.text };
    if ws.pinned {
        paint_icon(painter, tile.center(), Icon::Pin, IconSize::STANDARD, ink);
    } else {
        let style = if active { Type::ControlStrong } else { Type::Control };
        let galley = painter.layout_no_wrap(initial(&ws.name), style.font(), ink);
        let at = pos2(tile.center().x - galley.size().x / 2.0, cap_top(&galley, style.size(), tile.center().y));
        painter.galley(at, galley, ink);
    }
}

/// Paints a group's folder: open when expanded, in the group's tint.
fn paint_folder(painter: &egui::Painter, tile: Rect, group: &WorkspaceGroup, cx: &Cx) {
    let icon = if group.is_collapsed { Icon::Folder } else { Icon::FolderOpen };
    let ink = group_tint(group).unwrap_or(cx.tokens.text_muted);
    paint_icon(painter, tile.center(), icon, IconSize::STANDARD, ink);
}

/// Draws the rail into `rect`, keeping its scroll and rename in `rail`.
/// True when the empty space under the tiles was double-clicked.
pub fn draw(ui: &mut egui::Ui, rect: Rect, cx: &Cx, rail: &mut Rail, actions: &mut Vec<ChromeAction>) -> bool {
    let model = cx.model;
    let tokens = cx.tokens;
    let groups = cx.core.read_settings(|settings| settings.workspace_groups());
    let group_of = group_of_each(&model.workspaces, &groups);
    let entries: Vec<Entry> = model
        .workspaces
        .iter()
        .enumerate()
        .map(|(i, ws)| Entry {
            pinned: ws.pinned,
            group: group_of[i],
            active: model.active == Some(i),
            ..Entry::default()
        })
        .collect();
    let collapsed: Vec<bool> = groups.iter().map(|g| g.is_collapsed).collect();
    let tiles = tiles(&entries, &collapsed);
    crate::digits::mark(ui, rect, crate::digits::Level::Workspaces);
    if ui.rect_contains_pointer(rect) {
        rail.scroll -= ui.input(|i| i.smooth_scroll_delta.y);
    }
    rail.scroll = clamp_scroll(rail.scroll, content_height(tiles.len()), rect.height());
    let painter = ui.painter().with_clip_rect(rect);

    // The rail's own background click: a double click reopens a collapsed
    // sidebar. Tiles registered after it sit on top.
    let background = ui.interact(rect, egui::Id::unique("boo.workspace_rail.bg"), Sense::CLICK);

    let x = rect.center().x;
    let tops: Vec<f32> = (0..tiles.len()).map(|p| rect.top() + tile_top(p) - rail.scroll).collect();
    let rects: Vec<Rect> = tops
        .iter()
        .map(|&top| Rect::from_min_size(pos2(x - Size::RAIL_TILE / 2.0, top), vec2(Size::RAIL_TILE, Size::RAIL_TILE)))
        .collect();
    let laid = laid(&tiles, &tops);

    // Trays first, under their tiles.
    for item in &laid {
        if let Laid::Group { group, span, .. } = item {
            let fill = group_tint(&groups[*group]).map_or(tokens.hover, |tint| tint.gamma_multiply(WASH));
            painter.rect_filled(tray_rect(x, span), Radius::CONTROL + TRAY_PAD, fill);
        }
    }

    let statuses = Status::each(&model.workspaces, &model.agents);
    let mut drag: Option<Drag> = None;
    let mut field: Option<Rect> = None;
    for (p, tile) in tiles.iter().enumerate() {
        let r = rects[p];
        let target = match tile {
            Tile::Workspace { index, .. } => Some(Target::Workspace(model.workspaces[*index].id)),
            Tile::Folder { group, .. } => Some(Target::Group(groups[*group].id.clone())),
            Tile::New => None,
        };
        if target.as_ref().is_some_and(|t| rail.renaming.as_ref().is_some_and(|open| open.is(t))) {
            field = Some(r);
        }
        if !r.intersects(rect) {
            continue;
        }
        match tile {
            Tile::New => {
                let id = egui::Id::unique("boo.workspace_rail.new");
                let response = ui.interact(r.intersect(rect), id, Sense::CLICK);
                if response.hovered() {
                    painter.rect_filled(r, Radius::CONTROL, tokens.hover);
                }
                paint_icon(&painter, r.center(), Icon::Plus, IconSize::STANDARD, tokens.text_muted);
                if response.on_hover_text(Type::Body.rich("New Workspace")).clicked() {
                    actions.push(ChromeAction::NewWorkspace);
                }
            }
            Tile::Workspace { index, .. } => {
                let index = *index;
                let ws = &model.workspaces[index];
                let sense = if ws.pinned { Sense::CLICK } else { Sense::click_and_drag() };
                let id = egui::Id::unique(("boo.workspace_rail.tile", ws.id));
                let response = ui.interact(r.intersect(rect), id, sense);
                let active = model.active == Some(index);
                let dragged = response.dragged();
                if dragged {
                    // The origin keeps a hollow slot while the ghost follows.
                    let hollow = tokens.text_faint.gamma_multiply(0.5);
                    painter.rect_stroke(r, Radius::CONTROL, Stroke::new(1.0, hollow), StrokeKind::Inside);
                } else {
                    paint_workspace(&painter, r, ws, active, cx);
                    if response.hovered() {
                        painter.rect_filled(r, Radius::CONTROL, tokens.hover);
                    }
                    // Input, an error or done: a badge in the top-right
                    // corner, ringed in the window colour so it reads over
                    // a colour fill.
                    let status = statuses.get(index).copied().unwrap_or_default();
                    if status.badges() {
                        let center = pos2(r.right() - Space::XXS, r.top() + Space::XXS);
                        paint_badge(&painter, center, Size::DOT, status, tokens.window, tokens);
                    }
                }
                if dragged || response.drag_stopped() {
                    drag = Some(Drag { what: Dragged::Workspace(index), released: response.drag_stopped() });
                }
                let tip = match ws.branch.as_deref() {
                    Some(branch) => format!("{}  ({branch})", ws.name),
                    None => ws.name.clone(),
                };
                let response = response.on_hover_text(Type::Body.rich(tip));
                if response.double_clicked() {
                    rail.renaming = Some(Rename::workspace(ws.id, &ws.name));
                    field = Some(r);
                } else if response.clicked() && !active {
                    actions.push(ChromeAction::Switch(index));
                }
                if response.secondary_clicked() {
                    workspace_menu(&response, &model.workspaces, index, group_of[index], &groups);
                }
            }
            Tile::Folder { group: g, members, .. } => {
                let group = &groups[*g];
                let id = egui::Id::unique(("boo.workspace_rail.folder", group.id.as_str()));
                let response = ui.interact(r.intersect(rect), id, Sense::click_and_drag());
                let dragged = response.dragged();
                if dragged {
                    let hollow = tokens.text_faint.gamma_multiply(0.5);
                    painter.rect_stroke(r, Radius::CONTROL, Stroke::new(1.0, hollow), StrokeKind::Inside);
                } else {
                    if response.hovered() {
                        painter.rect_filled(r, Radius::CONTROL, tokens.hover);
                    }
                    paint_folder(&painter, r, group, cx);
                    // A collapsed group badges for the members it hides.
                    let hidden = members.clone().filter(|&i| group.is_collapsed && model.active != Some(i));
                    if let Some(status) =
                        hidden.map(|i| statuses.get(i).copied().unwrap_or_default()).find(|s| s.badges())
                    {
                        let center = pos2(r.right() - Space::XXS, r.top() + Space::XXS);
                        paint_badge(&painter, center, Size::DOT, status, tokens.window, tokens);
                    }
                }
                if dragged || response.drag_stopped() {
                    drag = Some(Drag { what: Dragged::Group(*g), released: response.drag_stopped() });
                }
                let count = members.len();
                let noun = if count == 1 { "workspace" } else { "workspaces" };
                let response = response.on_hover_text(Type::Body.rich(format!("{} · {count} {noun}", group.name)));
                // A click folds or unfolds at once; Rename… in its menu renames.
                if inline_rename::requested(ui.ctx(), &Target::Group(group.id.clone())) {
                    rail.renaming = Some(Rename::group(&group.id, &group.name));
                    field = Some(r);
                } else if response.clicked() {
                    actions.push(ChromeAction::Workspace(WorkspaceOp::ToggleGroup(group.id.clone())));
                }
                group_menu(&response, group);
            }
        }
    }

    if let Some(drag) = drag {
        let scene = Scene { ui, rect, cx, groups: &groups, tiles: &tiles, rects: &rects, laid: &laid };
        scene.drop(drag, &entries, actions);
    }

    match field {
        Some(tile) => rename_field(ui, rect, tile, cx, rail, actions),
        // The target scrolled into a collapsed group or went away.
        None => rail.renaming = None,
    }
    background.double_clicked()
}

/// The rename field, floating beside the rail level with `tile`, on the
/// side away from the window's edge.
fn rename_field(
    ui: &mut egui::Ui,
    rail_rect: Rect,
    tile: Rect,
    cx: &Cx,
    rail: &mut Rail,
    actions: &mut Vec<ChromeAction>,
) {
    let height = Size::RAIL_TILE - Space::XS;
    let pad = Space::XXS;
    let top = tile.center().y - height / 2.0 - pad;
    let left = if cx.model.sidebar_left {
        rail_rect.right() + Space::XS
    } else {
        rail_rect.left() - Space::XS - FIELD_WIDTH - 2.0 * pad
    };
    let fill = cx.tokens.floating;
    egui::Area::new(egui::Id::unique("boo.workspace_rail.rename"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(left, top))
        .show(ui.ctx(), |ui| {
            egui::Frame::new().fill(fill).corner_radius(Radius::CONTROL).inner_margin(pad).show(ui, |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(FIELD_WIDTH, height), Sense::hover());
                inline_rename::show(&mut rail.renaming, ui, rect, Type::Control, actions);
            });
        });
}

/// What a drop needs of this frame's layout.
struct Scene<'a> {
    ui: &'a egui::Ui,
    rect: Rect,
    cx: &'a Cx<'a>,
    groups: &'a [WorkspaceGroup],
    tiles: &'a [Tile],
    rects: &'a [Rect],
    laid: &'a [Laid],
}

impl Scene<'_> {
    /// Paints the ghost and where `drag` would land, or runs the drop when
    /// it was let go.
    fn drop(&self, drag: Drag, entries: &[Entry], actions: &mut Vec<ChromeAction>) {
        let ctx = self.ui.ctx();
        let tokens = self.cx.tokens;
        let Some(pointer) = ctx.pointer_interact_pos() else { return };
        if !drag.released {
            self.ghost(drag.what);
        }
        if !self.rect.expand(Space::MD).contains(pointer) {
            // Out of every window: the workspace gets one of its own there.
            if let (true, Dragged::Workspace(index)) = (drag.released, drag.what) {
                if let Some(frame) = super::drag::detach_frame(ctx, pointer) {
                    actions.push(ChromeAction::DetachWorkspace { index, frame });
                }
            }
            return;
        }
        let top_only = matches!(drag.what, Dragged::Group(_));
        let Some((hover, nearest)) = rules::aim(self.laid, pointer.y, GAP, top_only) else { return };
        let runs: Vec<(usize, Range<usize>)> = self
            .laid
            .iter()
            .filter_map(|item| match item {
                Laid::Group { group, members, .. } => Some((*group, members.clone())),
                Laid::Item { .. } => None,
            })
            .collect();
        let ranges: Vec<Range<usize>> = runs.iter().map(|(_, run)| run.clone()).collect();
        let (op, shown) = match drag.what {
            Dragged::Workspace(from) => match rules::resolve(hover, from, entries) {
                Some(Drop::JoinGroup(run)) => {
                    let Some((g, _)) = runs.get(run) else { return };
                    (WorkspaceOp::JoinGroup { from, group: self.groups[*g].id.clone() }, Shown::Tray(run))
                }
                Some(Drop::Stack(onto)) => (WorkspaceOp::Stack { from, onto }, Shown::Ring(onto)),
                Some(Drop::Reorder(to)) => {
                    (WorkspaceOp::Reorder { from, to }, Shown::Line(nearest.pos, rules::joined_run(&ranges, from, to)))
                }
                None => return,
            },
            Dragged::Group(g) => {
                let Some((_, moving)) = runs.iter().find(|(rg, _)| *rg == g) else { return };
                let Some(to) = rules::group_drop_index(hover.insertion, moving.clone(), &ranges, entries) else {
                    return;
                };
                // The snapped index may differ from the nearest boundary.
                let line = rules::boundaries(self.laid, GAP, true)
                    .into_iter()
                    .find(|b| b.at == to)
                    .map_or(nearest.pos, |b| b.pos);
                (WorkspaceOp::MoveGroup { group: self.groups[g].id.clone(), to }, Shown::Line(line, None))
            }
        };
        if drag.released {
            actions.push(ChromeAction::Workspace(op));
            return;
        }
        let painter = self.ui.painter().with_clip_rect(self.rect);
        let x = self.rect.center().x;
        let wash = |run: usize| {
            let tray = self.laid.iter().find_map(|item| match item {
                Laid::Group { run: r, span, .. } if *r == run => Some(span.clone()),
                _ => None,
            });
            if let Some(span) = tray {
                let rect = tray_rect(x, &span);
                painter.rect_filled(rect, Radius::CONTROL + TRAY_PAD, tokens.accent.gamma_multiply(WASH));
                painter.rect_stroke(
                    rect,
                    Radius::CONTROL + TRAY_PAD,
                    Stroke::new(1.0, tokens.focus_border),
                    StrokeKind::Inside,
                );
            }
        };
        match shown {
            Shown::Tray(run) => wash(run),
            Shown::Ring(onto) => {
                if let Some(tile) = self.tile_of(onto) {
                    painter.rect_filled(tile, Radius::CONTROL, tokens.accent.gamma_multiply(WASH));
                    painter.rect_stroke(
                        tile,
                        Radius::CONTROL,
                        Stroke::new(1.0, tokens.focus_border),
                        StrokeKind::Inside,
                    );
                }
            }
            Shown::Line(y, run) => {
                if let Some(run) = run {
                    wash(run);
                }
                let bar = Rect::from_center_size(pos2(x, y), vec2(Size::RAIL_TILE, Size::DROP_LINE));
                painter.rect_filled(bar, Size::DROP_LINE / 2.0, tokens.accent);
            }
        }
    }

    /// The rect of workspace `index`'s tile, when it shows.
    fn tile_of(&self, index: usize) -> Option<Rect> {
        self.tiles
            .iter()
            .position(|t| matches!(t, Tile::Workspace { index: i, .. } if *i == index))
            .map(|p| self.rects[p])
    }

    /// The rect of group `g`'s folder.
    fn folder_of(&self, g: usize) -> Option<Rect> {
        self.tiles.iter().position(|t| matches!(t, Tile::Folder { group, .. } if *group == g)).map(|p| self.rects[p])
    }

    /// The dragged tile, under the pointer.
    fn ghost(&self, what: Dragged) {
        let ctx = self.ui.ctx();
        let floating = self.cx.tokens.floating;
        match what {
            Dragged::Workspace(index) => {
                let Some(origin) = self.tile_of(index) else { return };
                let ghost = follow(ctx, origin);
                let ws = &self.cx.model.workspaces[index];
                let active = self.cx.model.active == Some(index);
                super::drag::paint_ghost(ctx, "workspace_tile", ghost, Radius::CONTROL, |painter| {
                    painter.rect_filled(ghost, Radius::CONTROL, floating);
                    paint_workspace(painter, ghost, ws, active, self.cx);
                });
            }
            Dragged::Group(g) => {
                let Some(origin) = self.folder_of(g) else { return };
                let ghost = follow(ctx, origin);
                super::drag::paint_ghost(ctx, "workspace_folder", ghost, Radius::CONTROL, |painter| {
                    painter.rect_filled(ghost, Radius::CONTROL, floating);
                    paint_folder(painter, ghost, &self.groups[g], self.cx);
                });
            }
        }
    }
}

/// `rect` moved with the pointer since the press.
fn follow(ctx: &egui::Context, rect: Rect) -> Rect {
    let press = ctx.input(|i| i.pointer.press_origin());
    match (press, ctx.pointer_interact_pos()) {
        (Some(press), Some(pointer)) => rect.translate(pointer - press),
        _ => rect,
    }
}

/// The rail as its own part, for `workspacesSlot = rail`.
#[derive(Debug, Default)]
pub struct WorkspaceRail {
    rail: Rail,
}

impl Part for WorkspaceRail {
    fn id(&self) -> &'static str {
        super::islands::part::WORKSPACE_RAIL
    }

    fn slot(&self, cx: &Cx) -> Slot {
        if cx.model.sidebar_left {
            Slot::Left
        } else {
            Slot::Right
        }
    }

    fn extent(&self, cx: &Cx) -> f32 {
        if cx.model.workspaces_slot == WorkspacesSlot::Rail {
            Size::SIDEBAR_RAIL
        } else {
            0.0
        }
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        if self.rail.renaming() {
            Keyboard::Exclusive
        } else {
            Keyboard::None
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, rect: Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let mut actions = Vec::new();
        draw(ui, rect, cx, &mut self.rail, &mut actions);
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_stack_with_a_gap_and_hit_only_on_tiles() {
        let step = Size::RAIL_TILE + GAP;
        assert_eq!(tile_top(0), GAP);
        assert_eq!(tile_top(2), GAP + 2.0 * step);
        assert_eq!(content_height(3), GAP + 3.0 * step);
        assert_eq!(tile_at(GAP + 1.0, 3), Some(0));
        assert_eq!(tile_at(GAP + step + 1.0, 3), Some(1));
        // The gap between tiles, above the first, and past the last.
        assert_eq!(tile_at(GAP + Size::RAIL_TILE + 1.0, 3), None);
        assert_eq!(tile_at(1.0, 3), None);
        assert_eq!(tile_at(GAP + 3.0 * step + 1.0, 3), None);
    }

    #[test]
    fn initials_skip_symbols_and_upper_case() {
        assert_eq!(initial("boo"), "B");
        assert_eq!(initial("  ~/src"), "S");
        assert_eq!(initial("2fa"), "2");
        assert_eq!(initial("..."), "·");
    }

    fn entry(group: Option<usize>, active: bool) -> Entry {
        Entry { group, active, ..Entry::default() }
    }

    #[test]
    fn groups_interleave_with_loose_workspaces_behind_a_folder() {
        // ws0, group 0 (1, 2), ws3, group 1 (4)
        let entries = [
            entry(None, false),
            entry(Some(0), false),
            entry(Some(0), false),
            entry(None, false),
            entry(Some(1), false),
        ];
        assert_eq!(
            tiles(&entries, &[false, false]),
            [
                Tile::Workspace { index: 0, run: None },
                Tile::Folder { run: 0, group: 0, members: 1..3 },
                Tile::Workspace { index: 1, run: Some(0) },
                Tile::Workspace { index: 2, run: Some(0) },
                Tile::Workspace { index: 3, run: None },
                Tile::Folder { run: 1, group: 1, members: 4..5 },
                Tile::Workspace { index: 4, run: Some(1) },
                Tile::New,
            ]
        );
    }

    #[test]
    fn a_collapsed_group_shows_only_its_active_member() {
        let entries = [entry(Some(0), false), entry(Some(0), true), entry(Some(1), false)];
        assert_eq!(
            tiles(&entries, &[true, true]),
            [
                Tile::Folder { run: 0, group: 0, members: 0..2 },
                Tile::Workspace { index: 1, run: Some(0) },
                Tile::Folder { run: 1, group: 1, members: 2..3 },
                Tile::New,
            ]
        );
    }

    #[test]
    fn a_drop_between_members_joins_and_the_tray_edges_stay_outside() {
        let entries = [entry(None, false), entry(Some(0), false), entry(Some(0), false), entry(None, false)];
        let tiles = tiles(&entries, &[false]);
        let tops: Vec<f32> = (0..tiles.len()).map(tile_top).collect();
        let laid = laid(&tiles, &tops);
        let Laid::Group { span, head, items, .. } = &laid[1] else { panic!("no group") };
        assert_eq!(*head, tops[1]..tops[1] + Size::RAIL_TILE);
        assert_eq!(items.len(), 2);
        assert_eq!(span.end, tops[3] + Size::RAIL_TILE + TRAY_PAD);
        // Between the two members: inside the group.
        let between = (tops[2] + Size::RAIL_TILE + tops[3]) / 2.0;
        let (hover, at) = rules::aim(&laid, between, GAP, false).unwrap();
        assert_eq!(at.at, 2);
        assert_eq!(rules::resolve(hover, 0, &entries), Some(Drop::Reorder(2)));
        // Below the tray: before workspace 3, outside the group.
        let below = (tops[3] + Size::RAIL_TILE + tops[4]) / 2.0;
        let (_, at) = rules::aim(&laid, below, GAP, false).unwrap();
        assert_eq!(at.at, 3);
        assert_eq!(rules::joined_run(std::slice::from_ref(&(1..3)), 0, 3), None);
        // On the folder: join.
        let (hover, _) = rules::aim(&laid, tops[1] + 2.0, GAP, false).unwrap();
        assert_eq!(rules::resolve(hover, 3, &entries), Some(Drop::JoinGroup(0)));
    }
}
