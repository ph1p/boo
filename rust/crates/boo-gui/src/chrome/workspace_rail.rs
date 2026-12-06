//! The workspace rail: a [`Size::SIDEBAR_RAIL`] column with one
//! [`Size::RAIL_TILE`] tile per workspace, then a new-workspace tile. A tile
//! shows the workspace colour and initial (a pin when pinned), a ring when
//! shown, and a badge when an agent in it waits for the user. A click shows
//! the workspace; a right click opens the workspace menu.
//!
//! It is its own part for `workspacesSlot = rail`, beside the sidebar, and
//! what a sidebar collapsed to its rail draws for `workspacesSlot = sidebar`.

use boo_core::settings::WorkspacesSlot;
use boo_plugin::style::{paint_icon, Icon, IconSize, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Rect, Sense, Stroke};

use super::agent_status::{paint_badge, Status};
use super::text::cap_top;
use super::workspace_list::clamp_scroll;
use super::workspace_menu::{group_of_each, rgb, workspace_menu};
use super::{ChromeAction, Cx, Part, Slot};
use crate::plugin_host::PluginHost;

/// The space between tiles, and above the first.
const GAP: f32 = Space::SM;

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

/// Draws the rail into `rect`; `scroll` is the caller's offset. True when
/// the empty space under the tiles was double-clicked.
pub fn draw(ui: &mut egui::Ui, rect: Rect, cx: &Cx, scroll: &mut f32, actions: &mut Vec<ChromeAction>) -> bool {
    let model = cx.model;
    let tokens = cx.tokens;
    let tiles = model.workspaces.len() + 1;
    let content = content_height(tiles);
    crate::digits::mark(ui, rect, crate::digits::Level::Workspaces);
    if ui.rect_contains_pointer(rect) {
        *scroll -= ui.input(|i| i.smooth_scroll_delta.y);
    }
    *scroll = clamp_scroll(*scroll, content, rect.height());
    let painter = ui.painter().with_clip_rect(rect);

    // The rail's own background click: a double click reopens a collapsed
    // sidebar. Tiles registered after it sit on top.
    let background = ui.interact(rect, egui::Id::unique("boo.workspace_rail.bg"), Sense::CLICK);

    let statuses = Status::each(&model.workspaces, &model.agents);
    let mut groups = None;
    let x = rect.center().x;
    for index in 0..tiles {
        let top = rect.top() + tile_top(index) - *scroll;
        let tile = Rect::from_center_size(pos2(x, top + Size::RAIL_TILE / 2.0), vec2(Size::RAIL_TILE, Size::RAIL_TILE));
        if !tile.intersects(rect) {
            continue;
        }
        let id = egui::Id::unique(("boo.workspace_rail.tile", index));
        let response = ui.interact(tile.intersect(rect), id, Sense::CLICK);
        let Some(ws) = model.workspaces.get(index) else {
            // The new-workspace tile.
            if response.hovered() {
                painter.rect_filled(tile, Radius::CONTROL, tokens.hover);
            }
            paint_icon(&painter, tile.center(), Icon::Plus, IconSize::STANDARD, tokens.text_muted);
            if response.on_hover_text(Type::Body.rich("New Workspace")).clicked() {
                actions.push(ChromeAction::NewWorkspace);
            }
            continue;
        };
        let active = model.active == Some(index);
        let fill = ws.color.map(rgb).unwrap_or(tokens.theme.subtle_fill);
        painter.rect_filled(tile, Radius::CONTROL, fill);
        if response.hovered() {
            painter.rect_filled(tile, Radius::CONTROL, tokens.hover);
        }
        if active {
            let ring = Stroke::new(Size::ACTIVE_RING, tokens.accent);
            painter.rect_stroke(
                tile.expand(Size::ACTIVE_RING),
                Radius::CONTROL + Size::ACTIVE_RING,
                ring,
                egui::StrokeKind::Inside,
            );
        }
        // Text on a colour fill takes the on-accent ink.
        let ink = if ws.color.is_some() { tokens.on_accent } else { tokens.text };
        if ws.pinned {
            paint_icon(&painter, tile.center(), Icon::Pin, IconSize::STANDARD, ink);
        } else {
            let style = if active { Type::ControlStrong } else { Type::Control };
            let galley = painter.layout_no_wrap(initial(&ws.name), style.font(), ink);
            let at = pos2(tile.center().x - galley.size().x / 2.0, cap_top(&galley, style.size(), tile.center().y));
            painter.galley(at, galley, ink);
        }
        // Input, an error or done: a badge in the top-right corner, ringed
        // in the window colour so it reads over a colour fill.
        let status = statuses.get(index).copied().unwrap_or_default();
        if status.badges() {
            let center = pos2(tile.right() - Space::XXS, tile.top() + Space::XXS);
            paint_badge(&painter, center, Size::DOT, status, tokens.window, tokens);
        }
        let tip = match ws.branch.as_deref() {
            Some(branch) => format!("{}  ({branch})", ws.name),
            None => ws.name.clone(),
        };
        let response = response.on_hover_text(Type::Body.rich(tip));
        if response.clicked() && !active {
            actions.push(ChromeAction::Switch(index));
        }
        if response.secondary_clicked() {
            let groups = groups.get_or_insert_with(|| cx.core.read_settings(|settings| settings.workspace_groups()));
            let group = group_of_each(&model.workspaces, groups).get(index).copied().flatten();
            workspace_menu(&response, &model.workspaces, index, group, groups);
        }
    }
    background.double_clicked()
}

/// The rail as its own part, for `workspacesSlot = rail`.
#[derive(Debug, Default)]
pub struct WorkspaceRail {
    scroll: f32,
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

    fn show(&mut self, ui: &mut egui::Ui, rect: Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let mut actions = Vec::new();
        draw(ui, rect, cx, &mut self.scroll, &mut actions);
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
}
