//! The window header when nothing else fills it: a strip under the macOS
//! traffic lights that moves the window. The island layout gives it its
//! height (the compact toolbar when the workspaces sit in a side strip, the
//! sidebar or the rail); it paints no fill, so the window backdrop shows, as
//! in Swift. When the workspace list lives in the sidebar or the rail, the
//! header names the shown workspace and its branch, centred, with the jump
//! button at its end. In the title bar slot,
//! and for a hidden sidebar, it holds the workspace strip instead
//! ([`super::workspace_row`]): pinned pills, recents, group trays, "N more",
//! the jump button and "+". The active pill carries its own branch.

use boo_app::themes::chrome::metrics;
use boo_core::settings::WorkspacesSlot;
use boo_plugin::style::{paint_icon, Button, Icon, IconSize, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Rect};

use super::text::{cap_top, drawable};
use super::workspace_dock;
use super::workspace_menu::rgb;
use super::workspace_row::{self, Row};
use super::{ChromeAction, Cx, Keyboard, Part, Slot};
use crate::keys::Action;
use crate::native::window::{leading_inset, DragArea};
use crate::plugin_host::PluginHost;

mod branch;

#[derive(Debug, Default)]
pub struct Header {
    row: Row,
    branch: branch::Switcher,
}

impl Part for Header {
    fn id(&self) -> &'static str {
        super::islands::part::HEADER
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Top
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        if self.row.renaming() {
            Keyboard::Exclusive
        } else if self.branch.is_open() {
            Keyboard::Field
        } else {
            Keyboard::None
        }
    }

    /// Always a compact strip: it holds the workspace row or names the shown
    /// workspace.
    fn extent(&self, _cx: &Cx) -> f32 {
        metrics::COMPACT_TOOLBAR_HEIGHT
    }

    fn show(&mut self, ui: &mut egui::Ui, rect: Rect, cx: &Cx, plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let drag = DragArea::new(ui, rect, egui::Id::unique("boo.header"));
        let mut occupied = Vec::new();
        let mut actions = Vec::new();
        self.branch.poll(plugins, &mut actions);
        // The plugin switcher, when the sidebar layout puts it here: at the
        // end, the row in what is left.
        let mut rect = rect;
        if cx.model.sidebar_visible {
            if let Some((pill, used)) = plugins.draw_toolbar_switcher(ui, rect, cx.core, &cx.model.ws) {
                occupied.push(used);
                // The row ends where the pill's grip pops out, not past
                // the grip's wider hit area: the row's own end margin
                // makes up the rest.
                rect.max.x = (pill.left() - Space::GAP + Space::SM).max(rect.left());
                if plugins.take_refresh() {
                    actions.push(ChromeAction::Refresh);
                }
            }
        } else {
            // A hidden sidebar leaves a button at the end to bring it back.
            let button = show_sidebar(ui, rect, cx, &mut actions);
            occupied.push(button);
            rect.max.x = (button.left() - Space::XS).max(rect.left());
        }
        let elsewhere = cx.model.workspaces_in_pane();
        if shows_switcher(cx.model.workspaces_slot, cx.model.sidebar_visible) && !elsewhere {
            self.branch.close(ui.ctx());
            show_row(&mut self.row, ui, rect, cx, &mut occupied, &mut actions);
        } else {
            self.row.stop_renaming();
            workspace_row::clear_order(ui.ctx());
            // The jump button stays at the top, at the row's end.
            let button = jump(ui, rect, cx, &mut actions);
            occupied.push(button);
            rect.max.x = (button.left() - Space::SM).max(rect.left());
            match paint_title(ui, rect, cx) {
                Some(at) => occupied.extend(self.branch.show(ui, rect, at, cx, || branch::folder(cx))),
                None => self.branch.close(ui.ctx()),
            }
        }
        // The title is not a control: a drag on it still moves the window.
        // The row's pills and buttons are.
        drag.finish(ui, &occupied);
        actions
    }
}

/// Whether the header holds the workspace row: always for
/// `workspacesSlot = titlebar`, and for `sidebar` while the sidebar is
/// hidden, so the workspaces stay one click away.
pub fn shows_switcher(slot: WorkspacesSlot, sidebar_visible: bool) -> bool {
    match slot {
        WorkspacesSlot::Titlebar => true,
        WorkspacesSlot::Sidebar => !sidebar_visible,
    }
}

/// Where the header's content starts: clear of the traffic lights.
fn leading(ctx: &egui::Context, rect: Rect) -> f32 {
    rect.left() + leading_inset(ctx) + Space::LG
}

/// The workspace strip, from clear of the traffic lights to the end.
fn show_row(
    row: &mut Row,
    ui: &mut egui::Ui,
    rect: Rect,
    cx: &Cx,
    occupied: &mut Vec<Rect>,
    actions: &mut Vec<ChromeAction>,
) {
    let start = leading(ui.ctx(), rect);
    // A grip in the gap before the strip lifts the whole list.
    let handle = Rect::from_x_y_ranges(start - Space::LG..=start - Space::XS, rect.y_range());
    // Shown only near its own handle: across the whole bar it reads as a
    // stray divider beside the traffic lights.
    let near = handle.expand2(egui::vec2(Space::LG, 0.0));
    let grip = workspace_dock::Grip { handle, bar: Some(handle.center()), vertical: true, near, id: "title-bar" };
    grip.show(ui, cx, actions);
    occupied.push(handle);
    let span = start..row_end(ui.ctx().content_rect(), rect);
    row.show(ui, rect, span, cx, occupied, actions);
}

/// Where the row's "+" ends: at the window's right edge, as far from it
/// as from the window's top; elsewhere (before the switcher pill) one
/// small space before `rect`'s end.
fn row_end(window: Rect, rect: Rect) -> f32 {
    let end = rect.right() - Space::SM;
    if rect.right() < window.right() - Space::GAP - 0.5 {
        return end;
    }
    let top = rect.top() - window.top() + (rect.height() - workspace_row::HEIGHT) / 2.0;
    (window.right() - top).max(end)
}

/// The shown workspace's colour and name, from the leading edge clear of
/// the traffic lights. Returns where its branch chip goes, if it has one.
fn paint_title(ui: &egui::Ui, rect: Rect, cx: &Cx) -> Option<branch::ChipAt> {
    let model = cx.model;
    let tokens = cx.tokens;
    let ws = model.active.and_then(|i| model.workspaces.get(i))?;
    let ctx = ui.ctx();
    let painter = ui.painter().with_clip_rect(rect);
    let mid = rect.center().y;

    let font = Type::ControlStrong.font();
    let name = painter.layout_no_wrap(drawable(ctx, &font, &ws.name).into_owned(), font, tokens.text);
    let branch = ws.branch_name().map(|branch| branch::chip_label(ui, branch));
    // Centred in the window when it fits, else from the leading edge.
    let chip = branch.as_ref().map_or(0.0, |label| Space::MD + branch::chip_width(label));
    let total = IconSize::LARGE + Space::SM + name.size().x + chip;
    let start = leading(ctx, rect);
    let mut x = (ui.ctx().content_rect().center().x - total / 2.0).min(rect.right() - Space::LG - total).max(start);
    let room = (rect.right() - Space::LG - (x + IconSize::LARGE + Space::SM)).max(0.0);
    // A long name ends in "…" instead of a hard cut.
    let name = fit(&painter, name, room);
    let name_width = name.size().x;

    let icon = Rect::from_center_size(pos2(x + IconSize::LARGE / 2.0, mid), vec2(IconSize::LARGE, IconSize::LARGE));
    if ws.pinned {
        let ink = ws.color.map(rgb).unwrap_or(tokens.text_muted);
        paint_icon(&painter, icon.center(), Icon::Pin, IconSize::STANDARD, ink);
    } else {
        painter.circle_filled(icon.center(), Size::DOT / 2.0, ws.color.map(rgb).unwrap_or(tokens.neutral));
    }
    x = icon.right() + Space::SM;

    painter.galley(pos2(x, cap_top(&name, Type::ControlStrong.size(), mid)), name, tokens.text);
    x += name_width + Space::MD;
    branch.map(|label| branch::ChipAt { x, label })
}

/// The button that shows a hidden sidebar, at the end of `rect`; its
/// icon is a panel open on the side the sidebar comes back on.
fn show_sidebar(ui: &mut egui::Ui, rect: Rect, cx: &Cx, actions: &mut Vec<ChromeAction>) -> Rect {
    let icon = if cx.model.sidebar_left { Icon::PanelLeft } else { Icon::PanelRight };
    end_button(ui, rect, cx, actions, ("boo.header.show_sidebar", icon, "Show Sidebar", Action::ToggleSidebar))
}

/// The jump field at the end of `rect`: a quiet search field with its
/// hint and the quick switcher's shortcut, as the strip's jump button
/// has. Opens the quick switcher. Returns the rect it took.
fn jump(ui: &mut egui::Ui, rect: Rect, cx: &Cx, actions: &mut Vec<ChromeAction>) -> Rect {
    let painter = ui.painter().clone();
    let hint = workspace_row::search_hint(&painter, cx);
    let key = workspace_row::search_key(&painter, cx);
    let width = workspace_row::search_field_width(Some(&hint), key.as_deref()).max(JUMP_MIN);
    let field = Rect::from_min_size(
        pos2(rect.right() - Space::SM - width, rect.center().y - workspace_row::HEIGHT / 2.0),
        vec2(width, workspace_row::HEIGHT),
    );
    workspace_row::search_field(ui, &painter, field, cx, Some(hint), key, actions);
    field
}

/// The jump field's least width: room past its hint, so it reads as a
/// field and not a button.
const JUMP_MIN: f32 = 160.0;

/// An icon button at the end of `rect` that runs `action`, with its
/// tooltip and key hint. Returns the rect it took. The shared icon button
/// gives it the pressed fill and focus ring, and the inline icon size of
/// the strip's `+`.
fn end_button(
    ui: &mut egui::Ui,
    rect: Rect,
    cx: &Cx,
    actions: &mut Vec<ChromeAction>,
    (id, icon, label, action): (&'static str, Icon, &str, Action),
) -> Rect {
    let size = Size::CONTROL_SM;
    let button = Rect::from_center_size(pos2(rect.right() - Space::SM - size / 2.0, rect.center().y), vec2(size, size));
    // Per window: the button's hover and press fades are keyed by its id.
    let id = egui::Id::unique(id).with(ui.ctx().viewport_id());
    let tooltip = super::tab_bar::action_tooltip(label, action);
    let builder = egui::UiBuilder::new().id_salt(id).max_rect(button);
    let response = ui
        .scope_builder(builder, |ui| ui.add(Button::icon_only(icon).square(size, IconSize::INLINE).tooltip(tooltip)))
        .inner
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let place = super::key_hints::Place::Bottom;
    super::key_hints::register_action(ui.ctx(), button, action, cx.model.mac, place);
    if response.clicked() {
        actions.push(ChromeAction::Run(action));
    }
    button
}

/// `galley`, or when it is wider than `room` laid out again to end in "…"
/// within it: a hard clip cuts a glyph in half and hides that text is
/// missing.
use super::text::fit;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switcher_shows_in_the_title_bar_and_for_a_hidden_sidebar() {
        assert!(shows_switcher(WorkspacesSlot::Titlebar, true));
        assert!(shows_switcher(WorkspacesSlot::Titlebar, false));
        assert!(shows_switcher(WorkspacesSlot::Sidebar, false));
        assert!(!shows_switcher(WorkspacesSlot::Sidebar, true));
    }

    #[test]
    fn the_plus_is_as_far_from_the_window_side_as_from_its_top() {
        let window = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
        // The header: 4pt under the top, 8pt in from the sides, 40pt tall.
        let rect = Rect::from_min_max(egui::pos2(8.0, 4.0), egui::pos2(792.0, 44.0));
        let top = 4.0 + (40.0 - workspace_row::HEIGHT) / 2.0;
        assert_eq!(row_end(window, rect), 800.0 - top);
        // Before the switcher pill the row keeps its small end margin.
        let short = Rect::from_min_max(rect.min, egui::pos2(600.0, 44.0));
        assert_eq!(row_end(window, short), 600.0 - Space::SM);
    }
}

/// Pictures of the workspace row; `#[ignore]`d (they need a GPU), see
/// [`super::snapshot`].
#[cfg(test)]
mod snapshots {
    use boo_core::Id;
    use eframe::egui::{pos2, vec2, Color32, Rect};

    use super::super::snapshot::{self, Shot};
    use super::*;
    use crate::workspaces::{AgentRow, WorkspaceInfo};
    use boo_core::agents::State;

    fn workspace(name: &str, color: Option<[u8; 3]>, branch: Option<&str>) -> WorkspaceInfo {
        WorkspaceInfo {
            id: Id::new(),
            name: name.into(),
            color,
            pinned: false,
            branch: branch.map(Into::into),
            panes: 1,
            tabs: vec![Id::new()],
            folder: "/tmp".into(),
        }
    }

    #[test]
    #[ignore]
    fn snapshot_titlebar_switcher() {
        let height = metrics::COMPACT_TOOLBAR_HEIGHT;
        // (case, workspaces, active, width, pointer)
        let cases: [(&str, usize, usize, f32, Option<egui::Pos2>); 8] = [
            ("one", 1, 0, 720.0, None),
            ("three", 3, 0, 720.0, None),
            ("three-hover-pill", 3, 0, 720.0, Some(pos2(190.0, 20.0))),
            ("many-narrow", 8, 7, 480.0, None),
            ("active-overflow", 8, 1, 480.0, None),
            ("hover-plus", 3, 1, 720.0, Some(pos2(290.0, 20.0))),
            ("wide", 8, 0, 1100.0, None),
            ("hover-more", 8, 7, 480.0, Some(pos2(330.0, 20.0))),
        ];
        let roster = [
            ("boo", Some([0x4c, 0x8d, 0xf6]), Some("main")),
            ("api", None, Some("feat/auth")),
            ("docs", Some([0xe0, 0x6c, 0x75]), None),
            ("web", Some([0x98, 0xc3, 0x79]), None),
            ("infra", None, None),
            ("design-system", Some([0xc6, 0x78, 0xdd]), None),
            ("notes", None, None),
            ("release", Some([0xe5, 0xc0, 0x7b]), Some("release/1.78")),
        ];
        for (case, count, active, width, pointer) in cases {
            for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
                let mut model = snapshot::model();
                model.workspaces_slot = WorkspacesSlot::Titlebar;
                model.workspaces =
                    roster.iter().take(count).map(|&(name, color, branch)| workspace(name, color, branch)).collect();
                model.active = Some(active);
                // Agents: api runs, docs waits, infra failed, design-system is done.
                let states = [(1, State::Working), (2, State::NeedsInput), (4, State::Error), (5, State::Done)];
                model.agents = states
                    .iter()
                    .filter_map(|&(i, state)| model.workspaces.get(i).map(|ws| (ws.tabs[0], state)))
                    .map(|(tab, state)| AgentRow {
                        tab,
                        handle: String::new(),
                        name: String::new(),
                        state,
                        attention: false,
                        detail: String::new(),
                    })
                    .collect::<Vec<_>>()
                    .into();
                let size = vec2(width, height);
                let name = format!("header-row-{case}-{suffix}");
                let shot = Shot { name: &name, theme, size, pointer };
                let mut header = Header::default();
                let path = shot.render(&model, |ui, cx| {
                    // The traffic lights, for scale.
                    for (i, color) in [(0xff, 0x5f, 0x57), (0xfe, 0xbc, 0x2e), (0x28, 0xc8, 0x40)].iter().enumerate() {
                        let center = pos2(20.0 + 20.0 * i as f32, size.y / 2.0);
                        ui.painter().circle_filled(center, 6.0, Color32::from_rgb(color.0, color.1, color.2));
                    }
                    let rect = Rect::from_min_size(pos2(0.0, 0.0), size);
                    let (mut occupied, mut actions) = (Vec::new(), Vec::new());
                    show_row(&mut header.row, ui, rect, cx, &mut occupied, &mut actions);
                });
                eprintln!("{}", path.display());
            }
        }
    }

    /// A filmstrip of the row switching to a workspace hidden in the stack:
    /// pills fly into the stack, the active one deals out of it.
    #[test]
    #[ignore]
    fn snapshot_titlebar_switcher_film() {
        let height = metrics::COMPACT_TOOLBAR_HEIGHT;
        let size = vec2(720.0, height);
        let names = ["boo", "api", "docs", "web", "infra", "design-system", "notes", "release"];
        let colors = [Some([0x4c, 0x8d, 0xf6]), None, Some([0xe0, 0x6c, 0x75]), Some([0x98, 0xc3, 0x79])];
        let roster: Vec<WorkspaceInfo> =
            names.iter().enumerate().map(|(i, n)| workspace(n, colors.get(i).copied().flatten(), None)).collect();
        for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
            let mut before = snapshot::model();
            before.workspaces_slot = WorkspacesSlot::Titlebar;
            before.workspaces = roster.clone();
            before.active = Some(7);
            let mut after = snapshot::model();
            after.workspaces_slot = WorkspacesSlot::Titlebar;
            after.workspaces = roster.clone();
            // A hidden one: it deals in, the oldest recent leaves.
            after.active = Some(5);
            let name = format!("film-{suffix}");
            let shot = Shot { name: &name, theme, size, pointer: None };
            let mut header = Header::default();
            let paths = shot.film(&before, &after, 10, 46, 1.0 / 40.0, |ui, cx| {
                let rect = Rect::from_min_size(pos2(0.0, 0.0), size);
                let (mut occupied, mut actions) = (Vec::new(), Vec::new());
                show_row(&mut header.row, ui, rect, cx, &mut occupied, &mut actions);
            });
            eprintln!("{} frames, first {}", paths.len(), paths[0].display());
        }
    }

    /// The row with two groups: open trays sit on one island with their
    /// head; at a narrow width the last tray collapses to its head.
    #[test]
    #[ignore]
    fn snapshot_titlebar_groups() {
        use boo_core::pane::WorkspaceColor;
        use boo_core::workspace::WorkspaceGroup;
        let height = metrics::COMPACT_TOOLBAR_HEIGHT;
        let names = ["boo", "api", "web", "design-system", "infra", "release", "notes"];
        let roster: Vec<WorkspaceInfo> = names.iter().map(|n| workspace(n, None, None)).collect();
        let group = |id: &str, name: &str, members: &[usize]| WorkspaceGroup {
            id: id.into(),
            name: name.into(),
            is_collapsed: false,
            members: members.iter().map(|&i| roster[i].id.to_string()).collect(),
            color: WorkspaceColor::None,
            custom_color_hex: None,
        };
        let groups = vec![group("g1", "frontend", &[2, 3]), group("g2", "ops", &[4, 5])];
        snapshot::core().write_settings(|s| s.set_workspace_groups(&groups));
        for (case, width) in [("wide", 1100.0), ("narrow", 640.0)] {
            for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
                let mut model = snapshot::model();
                model.workspaces_slot = WorkspacesSlot::Titlebar;
                model.workspaces = roster.clone();
                model.active = Some(0);
                let size = vec2(width, height);
                let name = format!("header-groups-{case}-{suffix}");
                let shot = Shot { name: &name, theme, size, pointer: None };
                let mut header = Header::default();
                let path = shot.render(&model, |ui, cx| {
                    let rect = Rect::from_min_size(pos2(0.0, 0.0), size);
                    let (mut occupied, mut actions) = (Vec::new(), Vec::new());
                    show_row(&mut header.row, ui, rect, cx, &mut occupied, &mut actions);
                });
                eprintln!("{}", path.display());
            }
        }
        snapshot::core().write_settings(|s| s.set_workspace_groups(&[]));
    }
}

/// Pictures of the title with its branch chip, at rest, hovered, cut
/// short, and with the switcher open on many branches; `#[ignore]`d (they
/// need a GPU), see [`super::snapshot`].
#[cfg(test)]
mod branch_snapshots {
    use boo_core::git_branches::Branch;
    use boo_core::Id;
    use eframe::egui::{pos2, vec2, Rect};

    use super::super::snapshot::{self, Shot};
    use super::*;
    use crate::workspaces::WorkspaceInfo;

    #[test]
    #[ignore]
    fn snapshot_header_branch_chip() {
        let height = metrics::COMPACT_TOOLBAR_HEIGHT;
        let names = ["main", "feat/branch-switcher", "fix/toast-wrap", "release/1.78", "docs/header", "spike/egui"];
        let branches: Vec<Branch> = names
            .iter()
            .chain(["chore/deps", "feat/rail", "fix/drag", "perf/render", "wip/ssh"].iter())
            .enumerate()
            .map(|(i, name)| Branch { name: (*name).into(), current: i == 1 })
            .collect();
        // (case, branch, width, height, pointer, open)
        type Case = (&'static str, &'static str, f32, f32, Option<egui::Pos2>, bool);
        let cases: [Case; 4] = [
            ("rest", "feat/branch-switcher", 720.0, height, None, false),
            ("hover", "feat/branch-switcher", 720.0, height, Some(pos2(420.0, height / 2.0)), false),
            ("narrow", "feature/a-very-long-branch-name-that-does-not-fit", 360.0, height, None, false),
            ("open", "feat/branch-switcher", 720.0, 360.0, None, true),
        ];
        for (case, branch, width, tall, pointer, open) in cases {
            for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
                let mut model = snapshot::model();
                model.workspaces = vec![WorkspaceInfo {
                    id: Id::new(),
                    name: "boo".into(),
                    color: Some([0x4c, 0x8d, 0xf6]),
                    pinned: false,
                    branch: Some(crate::workspaces::Branch {
                        name: branch.into(),
                        folder: "/tmp".into(),
                        pull_request: None,
                    }),
                    panes: 1,
                    tabs: vec![Id::new()],
                    folder: "/tmp".into(),
                }];
                model.active = Some(0);
                let name = format!("header-branch-{case}-{suffix}");
                let shot = Shot { name: &name, theme, size: vec2(width, tall), pointer };
                let mut switcher: Option<branch::Switcher> = None;
                let path = shot.render(&model, |ui, cx| {
                    let switcher = switcher.get_or_insert_with(|| match open {
                        true => branch::Switcher::opened(branches.clone(), ui.ctx()),
                        false => branch::Switcher::default(),
                    });
                    let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height));
                    if let Some(at) = paint_title(ui, rect, cx) {
                        switcher.show(ui, rect, at, cx, String::new);
                    }
                });
                eprintln!("{}", path.display());
            }
        }
    }
}
