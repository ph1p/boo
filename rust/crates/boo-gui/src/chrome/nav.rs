//! Window and focus navigation: windows, Undo Close, Broadcast Input, Pick
//! Pane, pane and workspace stepping, focus history, tab digits, bookmarks,
//! Save as Recipe and the orchestrator window.
//!
//! Every core window is an OS window (`crate::main_windows`): New Window and
//! Move to New Window add one and the app opens it; Next / Previous Window
//! make another the key window, which the app brings to the front.

use std::collections::HashMap;

use boo_core::broadcast::Broadcast;
use boo_core::closed::{ClosedItem, ClosedKind};
use boo_core::focus_history::FocusHistory;
use boo_core::recipe::{self, Recipe};
use boo_core::Id;
use boo_ipc::MessageExt;
use boo_plugin::style::{Radius, Size, Space, Type};
use eframe::egui::{self, Align2, Event, Key, Painter, Stroke, StrokeKind};
use serde_json::json;

use super::{Model, Tokens};
use crate::core::GuiCore;
use crate::keys::Action;
use crate::plugin_host::PluginHost;

/// The orchestrator plugin's window.
const ORCHESTRATOR: &str = "agents.orchestrator";
/// The bookmarks plugin's toggle command.
const BOOKMARK_TOGGLE: &str = "bookmarks.toggle";

/// A place focus went: workspace, pane and tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub workspace: Id,
    pub pane: Id,
    pub tab: Id,
}

/// What a key does while Pick Pane shows its labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Nothing picked yet.
    Stay,
    Cancel,
    Pane(Id),
}

#[derive(Default)]
pub struct Nav {
    /// Recently Closed, newest first (kind, name, when it closed), as of
    /// the last refresh.
    pub recently_closed: Vec<(ClosedKind, String, u64)>,
    history: FocusHistory<Place>,
    broadcast: Option<Broadcast>,
    /// Pick Pane shows its labels.
    pub picking: bool,
    /// The first letter typed of a two-letter Pick Pane label.
    typed: String,
    /// Model windows, as of the last refresh.
    windows: usize,
    /// Whether Focus Back / Forward can go, as of the last refresh.
    can_back: bool,
    can_forward: bool,
}

/// The label of the pane at `index` among `count` in Pick Pane: `a`..`z`,
/// or `aa`..`zz` when there are more than 26 panes.
pub fn pick_label(index: usize, count: usize) -> Option<String> {
    let letter = |i: usize| (b'a' + i as u8) as char;
    if count <= 26 {
        return (index < count).then(|| letter(index).to_string());
    }
    (index < count.min(26 * 26)).then(|| [letter(index / 26), letter(index % 26)].iter().collect())
}

/// What this frame's `events` pick among `panes` (in label order).
/// `typed` holds the first letter of a two-letter label between frames.
pub fn pick(events: &[Event], panes: &[Id], typed: &mut String) -> Pick {
    for event in events {
        match event {
            Event::Key { key: Key::Escape, pressed: true, .. } => {
                typed.clear();
                return Pick::Cancel;
            }
            Event::Text(text) => {
                for c in text.chars().map(|c| c.to_ascii_lowercase()) {
                    typed.push(c);
                    let labels = (0..panes.len()).filter_map(|i| pick_label(i, panes.len()).map(|l| (i, l)));
                    let matching: Vec<(usize, String)> =
                        labels.filter(|(_, l)| l.starts_with(typed.as_str())).collect();
                    match matching.as_slice() {
                        [] => {
                            typed.clear();
                            return Pick::Cancel;
                        }
                        [(i, label)] if *label == *typed => {
                            typed.clear();
                            return Pick::Pane(panes[*i]);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Pick::Stay
}

/// The pane `back` or forward of `active` in `order`, wrapping.
pub fn step_in<T: Copy + PartialEq>(order: &[T], active: T, back: bool) -> Option<T> {
    let at = order.iter().position(|item| *item == active)?;
    let n = order.len();
    (n > 1).then(|| order[if back { (at + n - 1) % n } else { (at + 1) % n }])
}

/// The index of tab digit `n` (1-based; 9 is the last tab) among `count`.
pub fn tab_for_digit(n: u8, count: usize) -> Option<usize> {
    match n {
        9 => count.checked_sub(1),
        1..=8 => Some(usize::from(n) - 1).filter(|i| *i < count),
        _ => None,
    }
}

/// `name`, or `name 2`, `name 3`... when `taken` says the file exists.
pub fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let name = if name.trim().is_empty() { "Workspace" } else { name.trim() };
    if !taken(&recipe::file_name(name)) {
        return name.to_string();
    }
    (2..).map(|n| format!("{name} {n}")).find(|candidate| !taken(&recipe::file_name(candidate))).unwrap_or_default()
}

impl Nav {
    /// Notes the tab `tab` of `model`'s workspace is about to close; the
    /// ids of the tabs Undo Close can bring back.
    pub fn closing_tab(&mut self, model: &Model, core: &GuiCore, tab: Id) -> Vec<Id> {
        let Some(item) = ClosedItem::closing_tab(&model.ws, tab) else { return Vec::new() };
        let ids = item.tab_ids();
        core.record_closed(item);
        ids
    }

    /// Notes the focused pane is about to close; the ids of the tabs Undo
    /// Close can bring back.
    pub fn closing_pane(&mut self, model: &Model, core: &GuiCore) -> Vec<Id> {
        let ws = &model.ws;
        let item = ClosedItem::closing_pane(ws, ws.active_pane_id())
            .or_else(|| model.focused_tab().and_then(|tab| ClosedItem::closing_tab(ws, tab)));
        let Some(item) = item else { return Vec::new() };
        let ids = item.tab_ids();
        core.record_closed(item);
        ids
    }

    /// The broadcast members of the shown workspace: (pane, front tab).
    pub fn members(&self, model: &Model) -> Vec<(Id, Id)> {
        match &self.broadcast {
            Some(b) if b.workspace == model.ws.id => {
                Broadcast::members(&model.ws, |tab| model.agents.iter().any(|row| row.tab == tab))
            }
            _ => Vec::new(),
        }
    }

    /// Takes the new state after a refresh: focus history, the broadcast
    /// group, what the menus enable.
    pub fn observe(&mut self, model: &mut Model, core: &GuiCore) {
        if let Some(tab) = model.focused_tab() {
            self.history.record(Place { workspace: model.ws.id, pane: model.ws.active_pane_id(), tab });
        }
        if let Some(b) = self.broadcast.as_mut() {
            if b.workspace == model.ws.id {
                let count = Broadcast::members(&model.ws, |tab| model.agents.iter().any(|row| row.tab == tab)).len();
                if b.shrank_to_one(count) {
                    self.broadcast = None;
                }
            }
        }
        model.broadcast = self.members(model);
        let (windows, tabs) = core.handler().with_state(|state| (state.windows.len(), state.tab_ids()));
        self.windows = windows;
        self.recently_closed = core.recently_closed();
        let valid = |place: &Place| tabs.contains(&place.tab);
        self.can_back = self.history.can_step(-1, valid);
        self.can_forward = self.history.can_step(1, valid);
    }

    /// Broadcast Input runs in the shown workspace.
    pub fn broadcasting(&self, model: &Model) -> bool {
        self.broadcast.as_ref().is_some_and(|b| b.workspace == model.ws.id)
    }

    /// Whether each navigation action can run now, for the menus.
    pub fn enabled(&self, model: &Model) -> Vec<(Action, bool)> {
        let panes = model.ws.split_tree().leaf_ids().len() + model.ws.floating_panes().len();
        let workspaces = model.workspaces.len();
        let movable = model.active.and_then(|i| model.workspaces.get(i)).is_some_and(|ws| !ws.pinned);
        let tabs = model.ws.pane(model.ws.active_pane_id()).map_or(0, |p| p.root_count());
        let eligible = Broadcast::members(&model.ws, |tab| model.agents.iter().any(|row| row.tab == tab)).len();
        let mut out = vec![
            (Action::UndoClose, !self.recently_closed.is_empty()),
            (Action::MoveWorkspaceToNewWindow, workspaces > 1 && movable),
            (Action::MergeAllWindows, self.windows > 1),
            (Action::CycleWindows { back: false }, self.windows > 1),
            (Action::CycleWindows { back: true }, self.windows > 1),
            (Action::ToggleBroadcast, self.broadcasting(model) || eligible > 1),
            (Action::PickPane, panes > 1),
            (Action::CyclePanes { back: false }, panes > 1),
            (Action::CyclePanes { back: true }, panes > 1),
            (Action::StepWorkspace { back: false }, workspaces > 1),
            (Action::StepWorkspace { back: true }, workspaces > 1),
            (Action::FocusHistory { back: true }, self.can_back),
            (Action::FocusHistory { back: false }, self.can_forward),
        ];
        out.extend((1..=9).map(|n| (Action::SelectTab(n), tab_for_digit(n, tabs).is_some())));
        out
    }

    /// Runs a navigation action; true when the model should refresh.
    pub fn run(
        &mut self,
        action: Action,
        model: &Model,
        core: &GuiCore,
        plugins: &mut PluginHost,
        ctx: &egui::Context,
    ) -> bool {
        match action {
            Action::NewWindow => {
                core.control("new_window", json!({}));
            }
            Action::MoveWorkspaceToNewWindow => {
                core.control("move_workspace_to_new_window", json!({}));
            }
            Action::MergeAllWindows => {
                core.control("merge_all_windows", json!({}));
            }
            Action::CycleWindows { back } => {
                core.handler().update(|state, _, events| {
                    let order: Vec<usize> = (0..state.windows.len()).collect();
                    if let Some(next) = step_in(&order, state.active_window, back) {
                        state.active_window = next;
                        if let Some(ws) = state.active_workspace() {
                            events.workspace_switched(ws.id);
                        }
                    }
                });
                core.wake();
            }
            Action::UndoClose => {
                if !core.reopen_closed(0) {
                    return false;
                }
                self.recently_closed = core.recently_closed();
            }
            Action::ToggleBroadcast => {
                self.broadcast = match &self.broadcast {
                    Some(b) if b.workspace == model.ws.id => None,
                    _ => Some(Broadcast::new(model.ws.id)),
                };
            }
            Action::PickPane => {
                self.picking = model.panes.len() > 1;
                self.typed.clear();
                return false;
            }
            Action::CyclePanes { back } => {
                // The control command cycles tiled then floating panes, skipping
                // minimised ones, and keeps floating z order stable while cycling.
                let direction = if back { "previous" } else { "next" };
                core.control("focus_pane", json!({ "direction": direction }));
            }
            Action::StepWorkspace { back } => {
                let order: Vec<usize> = (0..model.workspaces.len()).collect();
                let Some(index) = model.active.and_then(|active| step_in(&order, active, back)) else { return false };
                core.control("switch_workspace", json!({ "index": index }));
            }
            Action::FocusHistory { back } => {
                let tabs = core.handler().with_state(|state| state.tab_ids());
                let Some(place) = self.history.step(if back { -1 } else { 1 }, |p| tabs.contains(&p.tab)) else {
                    return false;
                };
                core.focus_tab(place.tab);
            }
            Action::SelectTab(n) => {
                let pane = model.ws.active_pane_id();
                // Digits count the tabs the bar shows: helpers take none.
                let roots = model.ws.pane(pane).map_or_else(Vec::new, |p| p.crew_roots());
                let Some(place) = tab_for_digit(n, roots.len()) else { return false };
                core.select_tab(pane, roots[place]);
            }
            Action::SaveAsRecipe => {
                let (text, kind) = match save_recipe(model, core, &suggested_recipe_name(model)) {
                    Ok(path) => (format!("Saved recipe {path}"), boo_plugin::ToastKind::Success),
                    Err(error) => (format!("Could not save the recipe: {error}"), boo_plugin::ToastKind::Error),
                };
                plugins.toast_kind(&text, kind);
                return false;
            }
            Action::SaveLayout { global } => {
                let reply = core.control("save_layout", json!({ "global": global }));
                let (text, kind) = match reply.str("path") {
                    Some(_) if global => {
                        ("New workspaces open with this layout".to_string(), boo_plugin::ToastKind::Success)
                    }
                    Some(_) => (
                        "New workspaces in this folder open with this layout".to_string(),
                        boo_plugin::ToastKind::Success,
                    ),
                    None => {
                        let error = reply.str("error").unwrap_or_default();
                        (format!("Could not save the layout: {error}"), boo_plugin::ToastKind::Error)
                    }
                };
                plugins.toast_kind(&text, kind);
                return false;
            }
            Action::ForgetLayout { global } => {
                let reply = core.control("forget_layout", json!({ "global": global }));
                let text = match (reply.bool("forgot"), global) {
                    (Some(true), true) => "Forgot the default layout",
                    (Some(true), false) => "Forgot this folder's layout",
                    _ => "There was no saved layout to forget",
                };
                plugins.toast(text);
                return false;
            }
            Action::RevertLayout => {
                core.control("revert_layout", json!({}));
                plugins.toast("Reverted the sidebar layout");
                return true;
            }
            Action::ToggleOrchestrator => {
                // An island: opens its tab, or focuses the one showing it.
                plugins.open_window(ORCHESTRATOR, core, ctx);
                return true;
            }
            Action::BookmarkFolder => return plugins.run_command(BOOKMARK_TOGGLE, core, ctx).1,
            Action::JumpToBookmark(n) => return plugins.run_command(&format!("bookmarks.jump.{n}"), core, ctx).1,
            _ => return false,
        }
        true
    }

    /// Answers this frame's keys while Pick Pane shows; true while it
    /// holds the keyboard.
    pub fn pick_input(&mut self, events: &[Event], model: &Model, core: &GuiCore) -> bool {
        if !self.picking {
            return false;
        }
        let panes: Vec<Id> = model.panes.iter().map(|area| area.pane).collect();
        match pick(events, &panes, &mut self.typed) {
            Pick::Stay => {}
            Pick::Cancel => self.picking = false,
            Pick::Pane(pane) => {
                self.picking = false;
                core.control("focus_pane", json!({ "pane_id": pane.to_string() }));
            }
        }
        true
    }

    /// Draws the broadcast frame and badge on member panes, and Pick
    /// Pane's labels over every pane.
    pub fn paint(&self, ctx: &egui::Context, painter: &Painter, model: &Model, tokens: &Tokens) {
        let members: Vec<Id> = model.broadcast.iter().map(|(pane, _)| *pane).collect();
        for area in model.panes.iter().filter(|area| members.contains(&area.pane)) {
            painter.rect_stroke(
                area.body,
                Radius::corners(Radius::INNER),
                Stroke::new(Size::ACTIVE_RING, tokens.warning),
                StrokeKind::Inside,
            );
            let galley = painter.layout_no_wrap("Broadcast".into(), Type::CaptionStrong.font(), tokens.on_warning);
            let size = galley.size() + egui::vec2(Space::SM * 2.0, Space::XXS * 2.0);
            let at = area.body.right_top() + egui::vec2(-Space::SM - size.x, Space::SM);
            let badge = egui::Rect::from_min_size(at, size);
            painter.rect_filled(badge, Radius::corners(Radius::SM), tokens.warning);
            painter.galley(badge.center() - galley.size() / 2.0, galley, tokens.on_warning);
        }
        if !self.picking {
            return;
        }
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.pick_pane"));
        let top = ctx.layer_painter(layer);
        for (index, area) in model.panes.iter().enumerate() {
            let Some(label) = pick_label(index, model.panes.len()) else { break };
            top.rect_filled(area.body, Radius::corners(Radius::INNER), tokens.scrim);
            // A typed first letter dims the labels it rules out.
            let fill =
                if label.starts_with(self.typed.as_str()) { tokens.accent } else { tokens.accent.gamma_multiply(0.3) };
            let galley = top.layout_no_wrap(label.clone(), Type::Display.font(), tokens.on_accent);
            let side = galley.size().max_elem() + Space::LG * 2.0;
            let tile = egui::Rect::from_center_size(area.body.center(), egui::vec2(side, side));
            top.rect_filled(tile, Radius::corners(Radius::ISLAND), fill);
            top.text(tile.center(), Align2::CENTER_CENTER, label, Type::Display.font(), tokens.on_accent);
        }
    }
}

fn recipe_paths() -> boo_app::BooPaths {
    boo_app::BooPaths::from_env().unwrap_or_else(|| boo_app::BooPaths::new("."))
}

/// A recipe file for `name` already exists.
pub fn recipe_taken(name: &str) -> bool {
    !name.trim().is_empty() && recipe_paths().recipes_dir().join(recipe::file_name(name.trim())).exists()
}

/// The name Save as Recipe suggests: the shown workspace's, not yet taken.
pub fn suggested_recipe_name(model: &Model) -> String {
    let dir = recipe_paths().recipes_dir();
    let name = model.active.and_then(|i| model.workspaces.get(i)).map(|ws| ws.name.clone()).unwrap_or_default();
    free_name(&name, |file| dir.join(file).exists())
}

/// Saves the shown workspace's layout as recipe `name` (the workspace's
/// name when blank); returns the file.
pub fn save_recipe(model: &Model, core: &GuiCore, name: &str) -> std::io::Result<String> {
    let paths = recipe_paths();
    let dir = paths.recipes_dir();
    let name = if name.trim().is_empty() { suggested_recipe_name(model) } else { name.trim().to_string() };
    let mut last = HashMap::new();
    for record in core.command_log_since(0) {
        last.insert(record.tab, record.command);
    }
    let home = paths.home().to_string_lossy().into_owned();
    Recipe::from_workspace(&model.ws, Some(name.clone()), &home, &last).save(&name, &dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Event {
        Event::Text(s.into())
    }

    #[test]
    fn pick_takes_a_label_and_escape_cancels() {
        let panes = [Id::new(), Id::new(), Id::new()];
        let mut typed = String::new();
        assert_eq!(pick(&[], &panes, &mut typed), Pick::Stay);
        assert_eq!(pick(&[text("B")], &panes, &mut typed), Pick::Pane(panes[1]));
        assert_eq!(pick(&[text("c")], &panes, &mut typed), Pick::Pane(panes[2]));
        assert_eq!(pick(&[text("z")], &panes, &mut typed), Pick::Cancel, "no such pane");
        let escape = Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(pick(&[escape], &panes, &mut typed), Pick::Cancel);
        assert_eq!(pick_label(0, 3).as_deref(), Some("a"));
        assert_eq!(pick_label(3, 3), None);
    }

    #[test]
    fn more_than_26_panes_take_two_letters() {
        let panes: Vec<Id> = (0..30).map(|_| Id::new()).collect();
        assert_eq!(pick_label(0, 30).as_deref(), Some("aa"));
        assert_eq!(pick_label(27, 30).as_deref(), Some("bb"));
        assert_eq!(pick_label(30, 30), None);
        let mut typed = String::new();
        assert_eq!(pick(&[text("b")], &panes, &mut typed), Pick::Stay, "first letter waits");
        assert_eq!(typed, "b");
        assert_eq!(pick(&[text("c")], &panes, &mut typed), Pick::Pane(panes[28]));
        assert!(typed.is_empty());
        assert_eq!(pick(&[text("a"), text("d")], &panes, &mut typed), Pick::Pane(panes[3]), "both in one frame");
        assert_eq!(pick(&[text("z")], &panes, &mut typed), Pick::Cancel, "no label starts with z");
    }

    /// Pick Pane over 30 panes, `b` typed. `#[ignore]`d: needs a GPU.
    #[test]
    #[ignore]
    fn pick_pane_snapshots() {
        use super::super::panes::PaneArea;
        use super::super::snapshot::Shot;
        let mut model = super::super::snapshot::model();
        let (w, h) = (110.0, 70.0);
        model.panes = (0..30)
            .map(|i| {
                let min = egui::pos2((i % 6) as f32 * w, (i / 6) as f32 * h);
                let body = egui::Rect::from_min_size(min, egui::vec2(w, h)).shrink(2.0);
                PaneArea { pane: Id::new(), bar: egui::Rect::NOTHING, body, inner: body, footer: egui::Rect::NOTHING }
            })
            .collect();
        let nav = Nav { picking: true, typed: "b".into(), ..Nav::default() };
        for (theme, tag) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
            let shot = Shot {
                name: &format!("pick-pane-two-letters-{tag}"),
                theme,
                size: egui::vec2(w * 6.0, h * 5.0),
                pointer: None,
            };
            shot.render(&model, |ui, cx| nav.paint(ui.ctx(), ui.painter(), cx.model, cx.tokens));
        }
    }

    #[test]
    fn steps_wrap_around() {
        let order = [1, 2, 3];
        assert_eq!(step_in(&order, 3, false), Some(1));
        assert_eq!(step_in(&order, 1, true), Some(3));
        assert_eq!(step_in(&order, 2, false), Some(3));
        assert_eq!(step_in(&[1], 1, false), None, "one item: nowhere to go");
        assert_eq!(step_in(&order, 9, false), None);
    }

    #[test]
    fn tab_digits_and_nine_is_last() {
        assert_eq!(tab_for_digit(1, 3), Some(0));
        assert_eq!(tab_for_digit(3, 3), Some(2));
        assert_eq!(tab_for_digit(4, 3), None);
        assert_eq!(tab_for_digit(9, 3), Some(2));
        assert_eq!(tab_for_digit(9, 0), None);
        assert_eq!(tab_for_digit(0, 3), None);
    }

    #[test]
    fn recipe_names_do_not_overwrite() {
        let taken = ["api.json".to_string(), "api 2.json".to_string()];
        assert_eq!(free_name("api", |f| taken.contains(&f.to_string())), "api 3");
        assert_eq!(free_name("web", |f| taken.contains(&f.to_string())), "web");
        assert_eq!(free_name("  ", |_| false), "Workspace");
    }

    #[test]
    fn undo_close_records_and_menus_follow() {
        let mut model = super::super::snapshot::model();
        let mut nav = Nav::default();
        let enabled = |nav: &Nav, model: &Model, action: Action| {
            nav.enabled(model).iter().find(|(a, _)| *a == action).map(|(_, on)| *on)
        };
        assert_eq!(enabled(&nav, &model, Action::UndoClose), Some(false));
        let tab = model.focused_tab().unwrap();
        let core = super::super::snapshot::core();
        nav.closing_tab(&model, core, tab);
        nav.recently_closed = core.recently_closed();
        assert_eq!(enabled(&nav, &model, Action::UndoClose), Some(true));
        assert_eq!(enabled(&nav, &model, Action::SelectTab(9)), Some(true));
        assert_eq!(enabled(&nav, &model, Action::MergeAllWindows), Some(false));
        model.broadcast.clear();
        assert!(!nav.broadcasting(&model));
    }
}
