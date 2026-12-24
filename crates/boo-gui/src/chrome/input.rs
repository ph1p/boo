//! Input routing: the frame's keys, text, wheel and mouse go to the terminals
//! under the pointer or in focus. Terminal bytes are written here; whatever
//! changes the app (focus, shortcuts, a divider drag) comes back as
//! [`ChromeAction`]s, which the app runs after each event so later events see
//! the result.

use std::time::Duration;

use boo_core::{Id, SplitDirection, SplitTree};
use boo_term::{SelectionKind, Side, TermSize};
use eframe::egui::{self, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2};

use super::{ChromeAction, Model, PaneLayout, TermMode};
use crate::keys::{encode_text, Action};
use crate::layout::{autoscroll_lines, cell_at, CellHit, CellMetrics, Divider};
use crate::mouse::{encode_mouse, Button, ClickCounter, MouseAction, MouseMods, MouseReport};
use crate::term_view::TabView;

/// Who holds the keyboard and the mouse this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct Gate {
    /// Keys, text and paste go to a part (a rename field, a dialog).
    pub typing: bool,
    /// A dialog takes the mouse too.
    pub modal: bool,
    /// A text field has focus: shortcuts work, nothing reaches a terminal.
    pub widget: bool,
}

/// What routing reads.
pub struct InputCx<'a> {
    pub model: &'a Model,
    pub layout: &'a dyn PaneLayout,
    pub mode: Option<&'a dyn TermMode>,
    pub cell: CellMetrics,
    /// Input time, for double and triple clicks.
    pub time: f64,
}

/// What a held mouse button is doing.
#[derive(Clone, Debug)]
enum Drag {
    /// `grab`: how far from the border the press landed, along the split,
    /// so the border does not jump under the pointer. `before`: the tree
    /// Escape puts back.
    Divider { divider: Divider, grab: f32, before: SplitTree },
    Select {
        tab: Id,
        inner: egui::Rect,
        cell: CellMetrics,
        /// A plain single click: released without selecting, it moves the
        /// cursor there on the shell's command line.
        click: Option<CellHit>,
    },
    /// The program gets the mouse; `last` is the cell last reported.
    Report { tab: Id, inner: egui::Rect, cell: CellMetrics, button: Button, last: (usize, usize) },
}

/// Mouse state across frames.
#[derive(Debug, Default)]
pub struct InputRouter {
    /// Wheel movement not yet sent as whole lines.
    scroll: f32,
    drag: Option<Drag>,
    clicks: ClickCounter,
    /// The cell last reported to a program tracking all motion (mode 1003).
    hover: Option<(Id, (usize, usize))>,
    /// When and which divider was last pressed, for a double click.
    divider_press: Option<(f64, Vec<bool>)>,
}

/// What a clipboard event does: Copy and Cut copy the terminal selection (a
/// terminal cuts nothing), unless a text field holds the keyboard; that field
/// reads the event itself.
pub fn clipboard_action(event: &Event, gate: Gate) -> Option<Action> {
    match event {
        Event::Copy | Event::Cut if !gate.typing && !gate.widget => Some(Action::Copy),
        _ => None,
    }
}

/// The app shortcut for a key, from the keymap (defaults plus the user's
/// overrides). `physical` is the key's US position.
pub fn resolve_key(key: Key, physical: Option<Key>, mods: Modifiers, mac: bool) -> Option<Action> {
    crate::keymap::keymap_for(mac).resolve(key, physical, mods)
}

impl InputRouter {
    /// Routes one event.
    pub fn event(&mut self, ctx: &egui::Context, event: Event, gate: Gate, cx: &InputCx) -> Vec<ChromeAction> {
        // A plugin window (or any popup) under the pointer takes the mouse.
        let over_window = |pos: Option<Pos2>| {
            pos.and_then(|p| ctx.layer_id_at(p)).is_some_and(|layer| layer.order != egui::Order::Background)
        };
        let model = cx.model;
        // Text the input method composed (a dead key and its letter) is typed text.
        let event = match event {
            Event::Ime(egui::ImeEvent::Commit(text)) => Event::Text(text),
            event => event,
        };
        match event {
            Event::Key { .. } | Event::Text(_) | Event::Paste(_) if gate.typing => Vec::new(),
            Event::MouseWheel { .. } | Event::PointerButton { .. } | Event::PointerMoved(_) if gate.modal => Vec::new(),
            Event::MouseWheel { .. }
                if over_window(ctx.input(|i| i.pointer.latest_pos()))
                    && !ctx
                        .input(|i| i.pointer.latest_pos())
                        .and_then(|p| ctx.layer_id_at(p))
                        .is_some_and(|layer| super::scrollback::passes_wheel(ctx, layer)) =>
            {
                Vec::new()
            }
            Event::PointerButton { pos, pressed: true, .. } if over_window(Some(pos)) => Vec::new(),
            // Escape lets go of a dragged border where it was before.
            Event::Key { key: egui::Key::Escape, pressed: true, .. } if self.dragging_divider() => {
                let Some(Drag::Divider { before, .. }) = self.drag.take() else { return Vec::new() };
                vec![ChromeAction::SetSplitTree(before)]
            }
            Event::Key { key, physical_key, pressed: true, modifiers, .. } => {
                vec![ChromeAction::Key { key, physical: physical_key, mods: modifiers, to_terminal: !gate.widget }]
            }
            Event::Text(_) | Event::Paste(_) if gate.widget => Vec::new(),
            Event::Text(text) if cx.mode.is_some() => {
                let mods = ctx.input(|i| i.modifiers);
                if mods.ctrl || mods.mac_cmd {
                    return Vec::new();
                }
                vec![ChromeAction::ModeText(text, mods.shift)]
            }
            Event::Paste(_) if cx.mode.is_some() => Vec::new(),
            Event::Copy | Event::Cut => clipboard_action(&event, gate).map(ChromeAction::Run).into_iter().collect(),
            Event::Text(text) => {
                let mods = ctx.input(|i| i.modifiers);
                if let Some(view) = model.focused_view() {
                    // Typing replaces what is selected on the command line.
                    if let Some(edit) = view.take_selection_edit(model.mac) {
                        view.write_input(&edit);
                    }
                    model.write_typed(&encode_text(&text, mods, view.key_mode(model.mac)));
                }
                Vec::new()
            }
            Event::Paste(text) => vec![ChromeAction::Paste(text)],
            Event::MouseWheel { unit, delta, modifiers, .. } => {
                let end = cx.mode.is_some_and(|mode| mode.ends_on_wheel());
                let pos = ctx.input(|i| i.pointer.latest_pos());
                self.wheel(unit, delta.y, modifiers, pos, cx);
                if end {
                    vec![ChromeAction::EndMode]
                } else {
                    Vec::new()
                }
            }
            Event::PointerButton { pos, button, pressed: true, modifiers } => {
                let mut actions = vec![ChromeAction::EndMode];
                actions.extend(self.press(pos, button, modifiers, cx));
                actions
            }
            Event::PointerButton { pos, modifiers, pressed: false, .. } => {
                self.release(pos, modifiers, cx);
                Vec::new()
            }
            Event::PointerMoved(pos) => {
                let mods = ctx.input(|i| i.modifiers);
                self.pointer_moved(pos, mods, cx)
            }
            _ => Vec::new(),
        }
    }

    /// The wheel scrolls history, or goes to the program: as wheel reports when it
    /// tracks the mouse (Shift keeps it for scrolling), or as arrow keys in a
    /// full-screen program with alternate scroll on (less, vim).
    fn wheel(&mut self, unit: MouseWheelUnit, dy: f32, mods: Modifiers, pos: Option<Pos2>, cx: &InputCx) {
        let model = cx.model;
        let area = pos.and_then(|p| model.area_at(p));
        // Over the chrome (sidebar, bars) the wheel belongs to the chrome.
        if pos.is_some() && area.is_none() {
            return;
        }
        let pane = area.map_or(model.ws.active_pane_id(), |a| a.pane);
        let Some((_, view)) = model.pane_view(pane) else {
            self.scroll = 0.0;
            return;
        };
        let size = term_size(view);
        let cell = model.cell_of(pane, cx.cell);
        self.scroll += match unit {
            MouseWheelUnit::Point => dy / cell.height.max(1.0),
            MouseWheelUnit::Line => dy,
            MouseWheelUnit::Page => dy * size.rows as f32,
        };
        let lines = self.scroll.trunc();
        self.scroll -= lines;
        if lines == 0.0 {
            return;
        }
        let up = lines > 0.0;
        let count = lines.abs() as usize;
        let protocol = view.mouse_protocol();
        if protocol.active() && !mods.shift {
            let hit = match (area, pos) {
                (Some(area), Some(pos)) => grid_hit(area.inner, pos, cell, size),
                _ => CellHit { row: 0, col: 0, left: true },
            };
            let button = if up { Button::WheelUp } else { Button::WheelDown };
            if let Some(bytes) = encode_mouse(report(button, MouseAction::Press, hit, mods), protocol) {
                view.write(&bytes.repeat(count));
            }
        } else if view.alt_screen() {
            if view.wheel_sends_arrows() {
                let key = if up { Key::ArrowUp } else { Key::ArrowDown };
                let bytes = view.encode_key(key, Modifiers::NONE, model.mac).unwrap_or_default();
                view.write(&bytes.repeat(count));
            }
        } else {
            view.scroll_lines(lines as i32);
        }
    }

    /// A press grabs a divider, or focuses the pane under it and then reports the
    /// click to a program tracking the mouse (unless Shift is held) or starts a
    /// selection: one click selects cells, two a word, three a line.
    fn press(&mut self, pos: Pos2, button: PointerButton, mods: Modifiers, cx: &InputCx) -> Vec<ChromeAction> {
        let model = cx.model;
        if self.drag.is_some() {
            return Vec::new();
        }
        if over_floating(model, pos) {
            // The corner handle belongs to the floating pane's own widget.
            if let Some(area) = model.area_at(pos).filter(|a| model.ws.is_floating(a.pane)) {
                if super::panes::resize_handle(area.body).contains(pos) {
                    return Vec::new();
                }
            }
        }
        if button == PointerButton::Primary && !over_floating(model, pos) {
            if let Some(divider) = cx.layout.divider_at(&model.dividers, pos) {
                // A double click shares the room evenly between all panes.
                // The sidebars sit outside the split tree, so they keep
                // their widths: only the panes between them move.
                let again = self
                    .divider_press
                    .take()
                    .is_some_and(|(t, path)| path == divider.path && cx.time - t <= crate::mouse::MULTI_CLICK);
                if again {
                    return vec![ChromeAction::SetSplitTree(model.ws.split_tree().equalized())];
                }
                self.divider_press = Some((cx.time, divider.path.clone()));
                let along = match divider.direction {
                    SplitDirection::Horizontal => pos.x,
                    SplitDirection::Vertical => pos.y,
                };
                let grab = along - divider.position as f32;
                self.drag =
                    Some(Drag::Divider { divider: divider.clone(), grab, before: model.ws.split_tree().clone() });
                return Vec::new();
            }
        }
        let Some(area) = model.area_at(pos) else { return Vec::new() };
        let mut actions = Vec::new();
        if area.pane != model.ws.active_pane_id() {
            actions.push(ChromeAction::FocusPane(area.pane));
        }
        let Some((tab, view)) = model.pane_view(area.pane) else { return actions };
        let Some(button) = mouse_button(button) else { return actions };
        let size = term_size(view);
        let cell = model.cell_of(area.pane, cx.cell);
        let hit = grid_hit(area.inner, pos, cell, size);
        // Cmd+click (Ctrl+click elsewhere) opens the link under the pointer.
        if button == Button::Left && mods.command {
            // An OSC 8 hyperlink first, then a URL in the text.
            let url = view.with_terminal(|t| {
                t.hyperlink_at(hit.row, hit.col)
                    .or_else(|| crate::quick_select::url_at(&t.screen_row(t.viewport_top() + hit.row), hit.col))
            });
            if let Some(url) = url.flatten() {
                actions.push(ChromeAction::OpenLink(url));
                return actions;
            }
        }
        let protocol = view.mouse_protocol();
        if protocol.active() && !mods.shift {
            if let Some(bytes) = encode_mouse(report(button, MouseAction::Press, hit, mods), protocol) {
                view.write(&bytes);
            }
            self.drag = Some(Drag::Report { tab, inner: area.inner, cell, button, last: (hit.row, hit.col) });
            return actions;
        }
        if button != Button::Left {
            return actions;
        }
        let kind = match self.clicks.press(cx.time, (hit.row, hit.col)) {
            2 => SelectionKind::Semantic,
            3 => SelectionKind::Lines,
            _ => SelectionKind::Simple,
        };
        view.with_terminal(|t| t.start_selection(kind, hit.row, hit.col, side(hit)));
        // A click that focuses the pane only focuses it.
        let focused = area.pane == model.ws.active_pane_id();
        let click = (kind == SelectionKind::Simple && !mods.any() && focused).then_some(hit);
        self.drag = Some(Drag::Select { tab, inner: area.inner, cell, click });
        actions
    }

    fn release(&mut self, pos: Pos2, mods: Modifiers, cx: &InputCx) {
        match self.drag.take() {
            Some(Drag::Report { tab, inner, cell, button, .. }) => {
                let Some(view) = cx.model.views.get(&tab) else { return };
                let hit = grid_hit(inner, pos, cell, term_size(view));
                if let Some(bytes) =
                    encode_mouse(report(button, MouseAction::Release, hit, mods), view.mouse_protocol())
                {
                    view.write(&bytes);
                }
            }
            // A click that selected nothing moves the cursor, as in an editor.
            Some(Drag::Select { tab, click: Some(hit), .. }) => {
                let Some(view) = cx.model.views.get(&tab) else { return };
                if view.with_terminal(|t| t.has_selection()).unwrap_or(true) {
                    return;
                }
                if let Some(keys) = view.click_to_move(hit.row, hit.col, !hit.left, cx.model.mac) {
                    view.write(&keys);
                }
            }
            _ => {}
        }
    }

    fn pointer_moved(&mut self, pos: Pos2, mods: Modifiers, cx: &InputCx) -> Vec<ChromeAction> {
        let model = cx.model;
        match self.drag.clone() {
            Some(Drag::Divider { divider, grab, .. }) => {
                let pos = match divider.direction {
                    SplitDirection::Horizontal => pos - egui::vec2(grab, 0.0),
                    SplitDirection::Vertical => pos - egui::vec2(0.0, grab),
                };
                let tree = cx.layout.resize(model.ws.split_tree(), &divider, pos);
                // A pane of only the workspace list keeps its minimum.
                let list_only = |id: Id| {
                    model.ws.pane(id).is_some_and(|pane| {
                        pane.tabs()
                            .iter()
                            .all(|tab| tab.state.content_state.panel() == Some(boo_core::sidebar_layout::WORKSPACES))
                    })
                };
                let tree = super::panes::hold_list_min(tree, &divider, list_only);
                return vec![ChromeAction::SetSplitTree(tree)];
            }
            Some(Drag::Select { tab, inner, cell, .. }) => {
                let Some(view) = model.views.get(&tab) else { return Vec::new() };
                let hit = grid_hit(inner, pos, cell, term_size(view));
                view.with_terminal(|t| t.update_selection(hit.row, hit.col, side(hit)));
            }
            Some(Drag::Report { tab, inner, cell, button, last }) => {
                let Some(view) = model.views.get(&tab) else { return Vec::new() };
                let hit = grid_hit(inner, pos, cell, term_size(view));
                let protocol = view.mouse_protocol();
                if (hit.row, hit.col) == last || !protocol.reports(MouseAction::Motion, true) {
                    return Vec::new();
                }
                if let Some(bytes) = encode_mouse(report(button, MouseAction::Motion, hit, mods), protocol) {
                    view.write(&bytes);
                }
                if let Some(Drag::Report { last, .. }) = &mut self.drag {
                    *last = (hit.row, hit.col);
                }
            }
            None => {
                // Mode 1003 reports motion with no button held, over the pane under the pointer.
                let Some(area) = model.area_at(pos) else { return Vec::new() };
                let Some((tab, view)) = model.pane_view(area.pane) else { return Vec::new() };
                let protocol = view.mouse_protocol();
                if !protocol.reports(MouseAction::Motion, false) || mods.shift {
                    return Vec::new();
                }
                let cell = model.cell_of(area.pane, cx.cell);
                let hit = grid_hit(area.inner, pos, cell, term_size(view));
                if self.hover == Some((tab, (hit.row, hit.col))) {
                    return Vec::new();
                }
                if let Some(bytes) = encode_mouse(report(Button::None, MouseAction::Motion, hit, mods), protocol) {
                    view.write(&bytes);
                }
                self.hover = Some((tab, (hit.row, hit.col)));
            }
        }
        Vec::new()
    }

    /// Scrolls while a selection is dragged past the top or bottom of its pane
    /// and stretches the selection to the edge row, frame after frame.
    pub fn autoscroll(&mut self, ctx: &egui::Context, model: &Model) {
        let Some(Drag::Select { tab, inner, cell, .. }) = self.drag.clone() else { return };
        let Some(pos) = ctx.input(|i| i.pointer.latest_pos()) else { return };
        let lines = autoscroll_lines(pos.y, inner.top(), inner.bottom(), cell.height);
        if lines == 0 {
            return;
        }
        let Some(view) = model.views.get(&tab) else { return };
        view.scroll_lines(lines);
        let hit = grid_hit(inner, pos, cell, term_size(view));
        view.with_terminal(|t| t.update_selection(hit.row, hit.col, side(hit)));
        ctx.request_repaint_after(Duration::from_millis(50));
    }

    /// A split border is being dragged: terminals hold their grids until
    /// it is let go, so the shells get one resize, not one per cell crossed.
    pub fn dragging_divider(&self) -> bool {
        matches!(self.drag, Some(Drag::Divider { .. }))
    }

    /// The divider being dragged (`true`) or under the pointer (`false`),
    /// as laid out this frame.
    pub fn active_divider(
        &self,
        ctx: &egui::Context,
        model: &Model,
        layout: &dyn PaneLayout,
    ) -> Option<(Divider, bool)> {
        match &self.drag {
            Some(Drag::Divider { divider, .. }) => {
                let now = model.dividers.iter().find(|d| d.path == divider.path).unwrap_or(divider);
                Some((now.clone(), true))
            }
            Some(_) => None,
            None => ctx
                .input(|i| i.pointer.hover_pos().filter(|_| !i.pointer.any_down()))
                .filter(|pos| !over_floating(model, *pos))
                .and_then(|pos| layout.divider_at(&model.dividers, pos))
                .map(|d| (d.clone(), false)),
        }
    }

    /// The direction of the split border dragged or under the pointer, for
    /// the resize cursor.
    pub fn divider_direction(
        &self,
        ctx: &egui::Context,
        model: &Model,
        layout: &dyn PaneLayout,
    ) -> Option<SplitDirection> {
        self.active_divider(ctx, model, layout).map(|(divider, _)| divider.direction)
    }
}

/// Whether a floating pane (frame, grip strip and all) covers `pos`, so the
/// dividers of the tiled layout beneath must not react.
fn over_floating(model: &Model, pos: Pos2) -> bool {
    model.panes.iter().any(|a| {
        model.ws.is_floating(a.pane)
            && a.body
                .union(a.bar)
                .union(egui::Rect::from_min_size(
                    a.bar.min - egui::vec2(0.0, super::panes::STRIP_HEIGHT),
                    egui::vec2(a.bar.width(), super::panes::STRIP_HEIGHT),
                ))
                .contains(pos)
    })
}

fn term_size(view: &TabView) -> TermSize {
    view.with_terminal(|t| t.size()).unwrap_or(TermSize::new(80, 24))
}

/// The grid cell under `pos` in a terminal drawn at `inner`, clamped to the grid.
fn grid_hit(inner: egui::Rect, pos: Pos2, cell: CellMetrics, size: TermSize) -> CellHit {
    cell_at(pos.x - inner.left(), pos.y - inner.top(), cell, size)
}

fn side(hit: CellHit) -> Side {
    if hit.left {
        Side::Left
    } else {
        Side::Right
    }
}

fn report(button: Button, action: MouseAction, hit: CellHit, mods: Modifiers) -> MouseReport {
    let mods = MouseMods { shift: mods.shift, alt: mods.alt, ctrl: mods.ctrl };
    MouseReport { button, action, col: hit.col, row: hit.row, mods }
}

fn mouse_button(button: PointerButton) -> Option<Button> {
    match button {
        PointerButton::Primary => Some(Button::Left),
        PointerButton::Middle => Some(Button::Middle),
        PointerButton::Secondary => Some(Button::Right),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_shortcuts_come_first() {
        let cmd = Modifiers { command: true, mac_cmd: true, ..Modifiers::NONE };
        assert_eq!(resolve_key(Key::Equals, Some(Key::Equals), cmd, true), Some(Action::FontBigger));
        assert_eq!(resolve_key(Key::T, None, cmd, true), Some(Action::NewTab));
        assert_eq!(resolve_key(Key::T, None, Modifiers::NONE, true), None);
    }

    #[test]
    fn copy_and_cut_copy_the_selection_unless_a_field_types() {
        let free = Gate::default();
        assert_eq!(clipboard_action(&Event::Copy, free), Some(Action::Copy));
        assert_eq!(clipboard_action(&Event::Cut, free), Some(Action::Copy));
        assert_eq!(clipboard_action(&Event::Paste("x".into()), free), None);
        for gate in [Gate { typing: true, ..free }, Gate { widget: true, ..free }] {
            assert_eq!(clipboard_action(&Event::Copy, gate), None);
            assert_eq!(clipboard_action(&Event::Cut, gate), None);
        }
    }

    #[test]
    fn mouse_buttons_map() {
        assert_eq!(mouse_button(PointerButton::Primary), Some(Button::Left));
        assert_eq!(mouse_button(PointerButton::Extra1), None);
    }
}
