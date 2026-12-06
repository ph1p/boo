//! The window header when nothing else fills it: a strip under the macOS
//! traffic lights that moves the window. The island layout gives it its
//! height (the compact toolbar when the workspaces sit in a side strip, the
//! sidebar or the rail); it paints no fill, so the window backdrop shows, as
//! in Swift. When the workspace list lives in the sidebar or the rail, the
//! header names the shown workspace and its branch. In the title bar slot,
//! and for a hidden sidebar, it holds the workspace strip instead
//! ([`super::workspace_row`]): pinned pills, recents, group trays, "N more",
//! the jump button and "+". The active pill carries its own branch.

use std::sync::Arc;

use boo_app::themes::chrome::metrics;
use boo_core::settings::WorkspacesSlot;
use boo_plugin::style::{paint_icon, Icon, IconSize, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Color32, Galley, Rect};

use super::text::{cap_top, drawable};
use super::workspace_menu::rgb;
use super::workspace_row::{self, Row};
use super::{ChromeAction, Cx, Keyboard, Part, Slot};
use crate::native::window::{custom_title_bar, leading_inset, DragArea};
use crate::plugin_host::PluginHost;

#[derive(Debug, Default)]
pub struct Header {
    row: Row,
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
        } else {
            Keyboard::None
        }
    }

    /// Only macOS draws its own title bar; elsewhere the system's sits above
    /// the window and the header takes no room, unless it names the shown
    /// workspace.
    fn extent(&self, cx: &Cx) -> f32 {
        if custom_title_bar() || cx.model.workspaces_slot != WorkspacesSlot::Top || toolbar_switcher(cx) {
            metrics::COMPACT_TOOLBAR_HEIGHT
        } else {
            0.0
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, rect: Rect, cx: &Cx, plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let drag = DragArea::new(ui, rect, egui::Id::unique("boo.header"));
        let mut occupied = Vec::new();
        let mut actions = Vec::new();
        // The plugin switcher, when the sidebar layout puts it here: at the
        // end, the row in what is left.
        let mut rect = rect;
        if cx.model.sidebar_visible {
            if let Some(used) = plugins.draw_toolbar_switcher(ui, rect, cx.core, &cx.model.ws) {
                occupied.push(used);
                rect.max.x = (used.left() - Space::SM).max(rect.left());
                if plugins.take_refresh() {
                    actions.push(ChromeAction::Refresh);
                }
            }
        }
        if cx.model.workspaces_slot != WorkspacesSlot::Top {
            if shows_switcher(cx.model.workspaces_slot, cx.model.sidebar_visible) {
                show_row(&mut self.row, ui, rect, cx, &mut occupied, &mut actions);
            } else {
                self.row.stop_renaming();
                workspace_row::clear_order(ui.ctx());
                paint_title(ui, rect, cx);
            }
        } else {
            self.row.stop_renaming();
            workspace_row::clear_order(ui.ctx());
        }
        // The title is not a control: a drag on it still moves the window.
        // The row's pills and buttons are.
        drag.finish(ui, &occupied);
        actions
    }
}

/// Whether the sidebar layout puts the plugin switcher in the toolbar.
fn toolbar_switcher(cx: &Cx) -> bool {
    cx.model.sidebar_visible
        && cx.core.sidebar_layout(&cx.model.ws).switcher == boo_core::sidebar_layout::SwitcherPlace::Toolbar
}

/// Whether the header holds the workspace row: always for
/// `workspacesSlot = titlebar`, and for `sidebar` while the sidebar is
/// hidden, so the workspaces stay one click away.
pub fn shows_switcher(slot: WorkspacesSlot, sidebar_visible: bool) -> bool {
    match slot {
        WorkspacesSlot::Titlebar => true,
        WorkspacesSlot::Sidebar => !sidebar_visible,
        WorkspacesSlot::Rail | WorkspacesSlot::Top => false,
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
    let span = start..rect.right() - Space::SM;
    row.show(ui, rect, span, cx, occupied, actions);
}

/// The shown workspace's colour and name, from the leading edge clear of
/// the traffic lights, and its branch chip.
fn paint_title(ui: &egui::Ui, rect: Rect, cx: &Cx) {
    let model = cx.model;
    let tokens = cx.tokens;
    let Some(ws) = model.active.and_then(|i| model.workspaces.get(i)) else { return };
    let ctx = ui.ctx();
    let painter = ui.painter().with_clip_rect(rect);
    let mid = rect.center().y;
    let mut x = leading(ctx, rect);

    let font = Type::ControlStrong.font();
    let name = painter.layout_no_wrap(drawable(ctx, &font, &ws.name).into_owned(), font, tokens.text);
    let room = (rect.right() - Space::LG - (x + IconSize::LARGE + Space::SM)).max(0.0);
    let name_width = name.size().x.min(room);

    let icon = Rect::from_center_size(pos2(x + IconSize::LARGE / 2.0, mid), vec2(IconSize::LARGE, IconSize::LARGE));
    if ws.pinned {
        let ink = ws.color.map(rgb).unwrap_or(tokens.text_muted);
        paint_icon(&painter, icon.center(), Icon::Pin, IconSize::STANDARD, ink);
    } else {
        painter.circle_filled(icon.center(), Size::DOT / 2.0, ws.color.map(rgb).unwrap_or(tokens.neutral));
    }
    x = icon.right() + Space::SM;

    painter.with_clip_rect(Rect::from_min_max(pos2(x, rect.top()), pos2(x + name_width, rect.bottom()))).galley(
        pos2(x, cap_top(&name, Type::ControlStrong.size(), mid)),
        name,
        tokens.text,
    );
    x += name_width + Space::MD;

    if let Some(branch) = ws.branch.as_deref() {
        let label = branch_label(ui, branch, cx);
        paint_branch(&painter, rect, x, label, cx);
    }
}

/// A branch name laid out for its chip.
fn branch_label(ui: &egui::Ui, branch: &str, cx: &Cx) -> Arc<Galley> {
    let font = Type::Caption.font();
    ui.painter().layout_no_wrap(drawable(ui.ctx(), &font, branch).into_owned(), font, cx.tokens.text_muted)
}

/// The branch chip at `x`, cut to the header's end.
fn paint_branch(painter: &egui::Painter, rect: Rect, x: f32, label: Arc<Galley>, cx: &Cx) {
    let tokens = cx.tokens;
    let mid = rect.center().y;
    let width = IconSize::INLINE + Space::XS + label.size().x + 2.0 * Space::SM;
    let room = rect.right() - Space::LG - x;
    if room < IconSize::INLINE + 2.0 * Space::SM {
        return;
    }
    let chip = Rect::from_min_size(pos2(x, mid - Size::CONTROL_SM / 2.0), vec2(width.min(room), Size::CONTROL_SM));
    painter.rect_filled(chip, Radius::SM, tokens.theme.subtle_fill);
    let icon_x = chip.left() + Space::SM + IconSize::INLINE / 2.0;
    paint_icon(painter, pos2(icon_x, mid), Icon::GitBranch, IconSize::INLINE, tokens.text_muted);
    let text_x = chip.left() + Space::SM + IconSize::INLINE + Space::XS;
    let clip = Rect::from_min_max(pos2(text_x, chip.top()), pos2(chip.right() - Space::SM, chip.bottom()));
    painter.with_clip_rect(clip.intersect(rect)).galley(
        pos2(text_x, cap_top(&label, Type::Caption.size(), mid)),
        label,
        Color32::PLACEHOLDER,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switcher_shows_in_the_title_bar_and_for_a_hidden_sidebar() {
        assert!(shows_switcher(WorkspacesSlot::Titlebar, true));
        assert!(shows_switcher(WorkspacesSlot::Titlebar, false));
        assert!(shows_switcher(WorkspacesSlot::Sidebar, false));
        assert!(!shows_switcher(WorkspacesSlot::Sidebar, true));
        assert!(!shows_switcher(WorkspacesSlot::Rail, false));
        assert!(!shows_switcher(WorkspacesSlot::Top, false));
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
