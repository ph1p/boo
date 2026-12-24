//! The window's chrome as a toolkit of parts: bars, the sidebar, dialogs, the
//! tab strip, the pane layout and the terminal modes. Each part draws from
//! read-only state ([`Cx`]) and answers with [`ChromeAction`]s the app runs;
//! no part changes the app directly.
//!
//! [`Chrome::standard`] is the one list of parts. Take a part out, or put
//! another in its place, by editing one line there. Optional parts sit behind
//! cargo features (see `crates/boo-gui/README.md`).

use std::path::PathBuf;

use boo_core::{Id, SplitTree};
use eframe::egui::{self, Key, Modifiers};

use crate::core::GuiCore;
use crate::keys::Action;
use crate::plugin_host::PluginHost;

pub mod agent_status;
pub mod aside;
pub mod ask_agent;
pub mod cheatsheet;
#[cfg(all(test, feature = "agents"))]
mod crew_snapshots;
pub mod dialogs;
pub mod dock;
pub mod drag;
pub mod edge_fade;
pub mod edit_popover;
#[cfg(test)]
mod field_snapshots;
pub mod header;
pub mod inline_rename;
pub mod input;
pub mod islands;
pub mod key_hints;
pub mod model;
pub mod modes;
pub mod nav;
pub mod nav_keys;
pub mod onboarding;
pub mod pane_menu;
pub mod panel_drop;
pub mod panes;
pub mod path_drop;
#[cfg(test)]
mod picker_snapshots;
pub mod quick_switcher;
pub mod scrollback;
#[cfg(all(test, feature = "windows"))]
mod settings_snapshots;
pub mod sidebar;
pub mod sidebar_column;
pub mod sidebar_edges;
pub mod sidebar_strip;
#[cfg(test)]
pub mod snapshot;
pub mod status_bar;
pub mod tab_bar;
#[cfg(test)]
mod tab_bar_snapshots;
pub mod tab_menu;
pub mod tab_ops;
pub mod text;
pub mod tmux_session;
pub mod tokens;
pub mod workspace_dock;
pub mod workspace_drop;
pub mod workspace_list;
pub mod workspace_menu;
pub mod workspace_ops;
pub mod workspace_row;
pub mod workspace_section;

#[cfg(feature = "compose")]
pub mod compose;
#[cfg(feature = "find-bar")]
pub mod find_bar;
#[cfg(feature = "tab-drag")]
pub mod tab_drag;
#[cfg(feature = "vertical-tabs")]
pub mod vertical_tab_bar;
pub mod workspace_strip;

pub use islands::IslandLayout;
pub use model::Model;
pub use modes::{ModeEntry, TermMode};
pub use panes::{PaneArea, PaneLayout};
pub use tab_bar::TabBar;
pub use tokens::Tokens;

/// What a part asks the app to do; the app runs these after the part drew.
#[derive(Clone, Debug)]
pub enum ChromeAction {
    /// Run an app action, as its shortcut would.
    Run(Action),
    /// Run a plugin or app command by id.
    Command(String),
    /// Open a link clicked in a terminal, as `linkOpenMode` says.
    OpenLink(String),
    /// Read the model again (a plugin changed it).
    Refresh,
    /// Show the workspace at this index.
    Switch(usize),
    NewWorkspace,
    /// Open a folder as a new workspace.
    OpenWorkspace(PathBuf),
    Rename(Id, String),
    /// Move the workspace at this index to the main window `viewport`
    /// shows: it was dropped on that window.
    MoveWorkspaceToWindow {
        index: usize,
        viewport: egui::ViewportId,
        /// The slot that window offered, from its strip or list; None for its end.
        at: Option<usize>,
    },
    /// Move the workspace at this index to a new window at `frame` (screen
    /// points): it was dragged out of every Boo window.
    DetachWorkspace {
        index: usize,
        frame: egui::Rect,
    },
    /// Tear a tab (and its helpers) off into a new window at `frame`
    /// (screen points): it was dropped outside every Boo window.
    DetachTab {
        tab: Id,
        frame: egui::Rect,
    },
    /// Ask before closing a workspace.
    AskClose(Id),
    Close(Id),
    CancelClose,
    /// Focus an agent's tab.
    JumpTo(Id),
    /// Show a tab, wherever it is: its window, workspace and pane.
    ShowTab(Id),
    SelectTab {
        pane: Id,
        index: usize,
    },
    /// Close a tab; an editor with unsaved changes asks first.
    CloseTab(Id),
    /// Take away a tab whose content moved elsewhere: no undo, no toast.
    MovedTab(Id),
    SaveAndClose(Id),
    DiscardAndClose(Id),
    CancelDiscard,
    /// The user allowed (`true`) or denied the clipboard read of a tab.
    AnswerClipboardRead(Id, bool),
    /// Paste this text into the focused terminal; asks first when it could
    /// run commands (`confirmMultilinePaste`).
    Paste(String),
    /// The user confirmed (`true`) or cancelled the paste Boo asked about.
    AnswerPaste(bool),
    /// The user agreed (`true`) or not to install Boo Server on an SSH host.
    AnswerRemoteInstall(String, bool),
    FocusPane(Id),
    /// A divider moved.
    SetSplitTree(SplitTree),
    /// A key press for shortcuts, the running mode or the terminal.
    Key {
        key: Key,
        physical: Option<Key>,
        mods: Modifiers,
        to_terminal: bool,
    },
    /// Typed text for the running terminal mode; `bool`: Shift held.
    ModeText(String, bool),
    /// Leave copy mode or quick select.
    EndMode,
    /// Move a tab, or change a tab group (drag and drop, tab menus). A
    /// drop moving a workspace's last tab out asks first.
    Tab(tab_ops::TabOp),
    /// Keep the panel tab `tab` open in the sidebar column instead, as
    /// island `island` at stack slot `slot`.
    PinIsland {
        tab: Id,
        island: String,
        slot: usize,
    },
    /// Close the panel tab `tab` and put its panel back among the sidebar
    /// switcher's tabs, or into the aside across from the sidebar (`to`).
    TuckPanel {
        tab: Id,
        panel: String,
        to: sidebar_edges::Tuck,
    },
    /// Keep the tab a confirmation asked about where it is.
    CancelTabMove,
    /// Reorder workspaces, or change a workspace group.
    Workspace(workspace_ops::WorkspaceOp),
    /// Show the workspace with this id.
    ShowWorkspace(Id),
    /// Act on the tmux session that tab `gateway` attached.
    Tmux {
        gateway: Id,
        op: boo_app::tmux::SessionOp,
    },
}

impl ChromeAction {
    /// Whether the action only touches its own window's state (a dialog, a
    /// mode, a redraw) or names what it changes by id, so it needs not be
    /// the key window's. Every other action acts on the core's key window.
    pub fn acts_locally(&self) -> bool {
        matches!(
            self,
            ChromeAction::Refresh
                | ChromeAction::AnswerRemoteInstall(..)
                | ChromeAction::Rename(..)
                | ChromeAction::AskClose(_)
                | ChromeAction::CancelClose
                | ChromeAction::CancelDiscard
                | ChromeAction::AnswerClipboardRead(..)
                | ChromeAction::Paste(_)
                | ChromeAction::AnswerPaste(_)
                | ChromeAction::ModeText(..)
                | ChromeAction::EndMode
                | ChromeAction::CancelTabMove
        )
    }
}

/// What a part reads: the app state, the colors and the core.
pub struct Cx<'a> {
    pub model: &'a Model,
    pub tokens: &'a Tokens,
    pub core: &'a GuiCore,
    /// The editor tab asking to discard its changes, and its name.
    pub discard: Option<(Id, String)>,
}

/// Where a part draws. Parts take their space in list order: the window
/// shrinks by each bar and side panel, and the panes get the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Top,
    Bottom,
    Left,
    Right,
    /// Floats over the window after the panes are drawn (find bar, dialogs).
    Overlay,
}

/// How a part holds the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Keyboard {
    None,
    /// A text field has focus: shortcuts work, nothing reaches the terminal.
    Field,
    /// Every key goes to the part (a rename field).
    Exclusive,
}

/// One piece of chrome.
pub trait Part {
    /// A stable name, for [`Chrome::replace`] and [`Chrome::remove`].
    fn id(&self) -> &'static str;
    fn slot(&self, cx: &Cx) -> Slot;
    /// Height of a top or bottom bar, width of a side panel; 0 hides it.
    /// Overlays ignore it.
    fn extent(&self, _cx: &Cx) -> f32 {
        0.0
    }
    /// Runs every frame before the layout, shown or not: input that outlives
    /// the part's rect (a drag), and animations of its extent.
    fn prepare(&mut self, _ctx: &egui::Context, _cx: &Cx) -> Vec<ChromeAction> {
        Vec::new()
    }
    /// Its extent is changing this frame (a drag, an animation): the panes
    /// keep their terminal grids until it settles.
    fn resizing(&self) -> bool {
        false
    }
    /// Draws in `rect` (the whole window for an overlay).
    fn show(&mut self, ui: &mut egui::Ui, rect: egui::Rect, cx: &Cx, plugins: &mut PluginHost) -> Vec<ChromeAction>;
    /// Claims an app action (Find, Open Folder...); `true` when handled.
    fn on_action(&mut self, _action: Action, _cx: &Cx) -> bool {
        false
    }
    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        Keyboard::None
    }
    /// Takes the mouse and the keyboard from everything else.
    fn modal(&self, _cx: &Cx) -> bool {
        false
    }
    /// Height the part takes at the bottom of the pane showing `tab`,
    /// under its terminal (the compose editor); 0 takes none. Asked before
    /// the panes are laid out, so the grid makes room in the same frame:
    /// the part draws into [`PaneArea::footer`] in `show`.
    fn pane_footer(&self, _ctx: &egui::Context, _tab: Id, _cx: &Cx) -> f32 {
        0.0
    }
}

/// The parts, the tab strip, the pane layout and the terminal modes.
pub struct Chrome {
    pub parts: Vec<Box<dyn Part>>,
    pub tab_bar: Box<dyn TabBar>,
    pub layout: Box<dyn PaneLayout>,
    pub modes: Vec<ModeEntry>,
    /// Where the parts go. `None` follows the settings (sidebar and
    /// workspace bar positions) through [`IslandLayout::standard`].
    pub islands: Option<IslandLayout>,
    /// Where the sidebar's grip drag would dock it ([`dock::preview`]):
    /// laid out there instead of at its saved dock, with no card of its own.
    pub sidebar_preview: Option<dock::Dock>,
}

/// Where everything goes this frame: from [`Chrome::arrange_islands`].
#[derive(Clone, Debug, PartialEq)]
pub struct Arranged {
    /// Each shown bar and side panel: part index and rect.
    pub slots: Vec<(usize, egui::Rect)>,
    /// The island cards to paint before the parts draw.
    pub cards: Vec<(egui::Rect, islands::Card)>,
    /// The panes' area.
    pub panes: egui::Rect,
    /// The card each pane paints, if any.
    pub pane_card: Option<islands::Card>,
    /// The sidebar's card: not in `cards`, the sidebar paints it per island.
    pub sidebar_card: Option<islands::Card>,
}

impl Chrome {
    /// The standard chrome. This list is the toolkit's one switchboard.
    /// Where each part goes is [`Chrome::islands`], not this order.
    #[allow(clippy::vec_init_then_push)]
    pub fn standard() -> Self {
        let mut parts: Vec<Box<dyn Part>> = Vec::new();
        parts.push(Box::new(status_bar::StatusBar::default()));
        // The header when the workspace bar is not in it: keeps the panes
        // out from under the macOS traffic lights and moves the window.
        parts.push(Box::<header::Header>::default());
        parts.push(Box::new(sidebar::Sidebar::new(sidebar::standard_panels())));
        // After the sidebar: its island drag advances there first.
        parts.push(Box::<aside::Aside>::default());
        #[cfg(feature = "find-bar")]
        parts.push(Box::new(find_bar::FindBar::default()));
        #[cfg(feature = "compose")]
        parts.push(Box::<compose::Compose>::default());
        parts.push(Box::new(quick_switcher::QuickSwitcher::default()));
        parts.push(Box::new(cheatsheet::Cheatsheet::default()));
        parts.push(Box::new(dialogs::ConfirmClose));
        parts.push(Box::new(dialogs::ConfirmDiscard));
        parts.push(Box::new(dialogs::ConfirmTabMove));
        parts.push(Box::new(dialogs::ConfirmClipboardRead));
        parts.push(Box::new(dialogs::ConfirmPaste));
        parts.push(Box::new(dialogs::ConfirmRemoteInstall));
        parts.push(Box::new(dialogs::FolderPickerPart::default()));
        parts.push(Box::new(dialogs::SaveRecipePrompt::default()));
        parts.push(Box::<tmux_session::TmuxDialogs>::default());
        parts.push(Box::new(edit_popover::EditPopover::default()));
        parts.push(Box::<key_hints::KeyHints>::default());
        // Last, so the welcome draws over everything else.
        parts.push(Box::new(onboarding::Onboarding::default()));
        Chrome {
            parts,
            tab_bar: Box::new(tab_bar::StandardTabBar::default()),
            layout: Box::new(panes::SplitLayout::default()),
            modes: modes::standard(),
            islands: None,
            sidebar_preview: None,
        }
    }

    /// Puts `part` in place of the part with the same id, or appends it.
    pub fn replace(&mut self, part: Box<dyn Part>) {
        match self.parts.iter().position(|p| p.id() == part.id()) {
            Some(index) => self.parts[index] = part,
            None => self.parts.push(part),
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.parts.retain(|p| p.id() != id);
    }

    /// The rect of each bar and side panel, by part index, and what is left
    /// for the panes.
    pub fn arrange(&mut self, full: egui::Rect, cx: &Cx) -> (Vec<(usize, egui::Rect)>, egui::Rect) {
        let arranged = self.arrange_islands(full, cx);
        (arranged.slots, arranged.panes)
    }

    /// The island layout in effect: [`Chrome::islands`], or the standard one
    /// for the settings in `cx`. A bar or side part no region names gets a
    /// region of its own from its [`Slot`], carved just before the panes.
    pub fn island_layout(&self, cx: &Cx) -> IslandLayout {
        let mut layout = self.islands.clone().unwrap_or_else(|| {
            IslandLayout::standard(islands::Arrangement {
                slot: cx.model.workspaces_slot,
                sidebar_left: match self.sidebar_preview {
                    Some(dock::Dock::Left) => true,
                    Some(dock::Dock::Right) => false,
                    _ => cx.model.sidebar_left,
                },
                status_top: false,
            })
        });
        let named: Vec<String> = layout.regions.iter().flat_map(|r| r.parts.iter().cloned()).collect();
        let at = layout.regions.iter().position(|r| r.edge == islands::Edge::Fill).unwrap_or(layout.regions.len());
        let extra: Vec<islands::Region> = self
            .parts
            .iter()
            .filter(|part| !named.iter().any(|id| id == part.id()))
            .filter_map(|part| implicit_region(part.id(), part.slot(cx)))
            .collect();
        layout.regions.splice(at..at, extra);
        layout
    }

    /// Lays the parts out as islands: each region's rect and card, by the
    /// layout [`Chrome::island_layout`] gives. A sidebar docked between pane
    /// columns moves there, and the pane layout leaves it a hole.
    pub fn arrange_islands(&mut self, full: egui::Rect, cx: &Cx) -> Arranged {
        let layout = self.island_layout(cx);
        // Each region's drawing part: the first one present that shows.
        let drawn: Vec<Option<(usize, f32)>> = layout
            .regions
            .iter()
            .map(|region| {
                region.parts.iter().find_map(|id| {
                    let index = self.parts.iter().position(|p| p.id() == id)?;
                    let part = &self.parts[index];
                    let extent = part.extent(cx);
                    (part.slot(cx) != Slot::Overlay && extent > 0.0).then_some((index, extent))
                })
            })
            .collect();
        let extent = |region: &islands::Region| {
            let index = layout.regions.iter().position(|r| std::ptr::eq(r, region))?;
            drawn[index].map(|(_, extent)| extent)
        };
        let resolved = islands::resolve(&layout, full, &islands::Metrics::default(), &extent);
        let mut slots = Vec::new();
        let mut cards = Vec::new();
        for placed in &resolved.placed {
            let region = &layout.regions[placed.region];
            if let Some(card) = region.card {
                cards.push((placed.rect, card));
            }
            if let Some((index, _)) = drawn[placed.region] {
                slots.push((index, placed.rect));
            }
        }
        let mut arranged = Arranged {
            slots,
            cards,
            panes: resolved.fill,
            pane_card: layout.fill().and_then(|r| r.card),
            sidebar_card: None,
        };
        let hole = self.dock_between(&mut arranged, cx);
        self.layout.set_hole(hole);
        // The sidebar paints its card per island of its column, moving or
        // not; its slot stays open for it.
        let sidebar = arranged.slots.iter().find(|&&(index, _)| self.parts[index].id() == islands::part::SIDEBAR);
        if let Some(&(_, side)) = sidebar {
            if let Some(at) = arranged.cards.iter().position(|(rect, _)| *rect == side) {
                arranged.sidebar_card = Some(arranged.cards.remove(at).1);
            }
        }
        arranged
    }

    /// Moves the sidebar into the column gap `sidebarDockColumn` names, and
    /// gives the panes its room back. `None` (the sidebar stays at its edge)
    /// when it docks at an edge, is hidden, or the panes have no such gap.
    fn dock_between(&self, arranged: &mut Arranged, cx: &Cx) -> Option<dock::Hole> {
        let column = match self.sidebar_preview {
            Some(dock::Dock::Between(k)) => k,
            Some(_) => return None,
            None => usize::try_from(cx.core.read_settings(|s| s.sidebar_dock_column())).ok().filter(|&c| c > 0)?,
        };
        let at = arranged.slots.iter().position(|&(index, _)| self.parts[index].id() == islands::part::SIDEBAR)?;
        let (side, panes) = (arranged.slots[at].1, arranged.panes);
        let gap = islands::Metrics::default().gap;
        // Only a sidebar right beside the panes gives them its room.
        let left = (panes.left() - side.right() - gap).abs() < 1.0;
        let right = (side.left() - panes.right() - gap).abs() < 1.0;
        if !left && !right {
            return None;
        }
        let x = if left { side.left()..=panes.right() } else { panes.left()..=side.right() };
        let outer = egui::Rect::from_x_y_ranges(x, panes.y_range());
        let tree = cx.model.ws.displayed_tree();
        let (hole, at_x) = dock::hole_in(&tree, panes::to_core(outer), gap as f64, column, side.width() as f64)?;
        let moved = egui::Rect::from_min_size(egui::pos2(at_x as f32, side.top()), side.size());
        for (rect, _) in arranged.cards.iter_mut().filter(|(rect, _)| *rect == side) {
            *rect = moved;
        }
        arranged.slots[at].1 = moved;
        arranged.panes = outer;
        Some(hole)
    }

    /// Runs every part's [`Part::prepare`]; call before arranging the frame.
    pub fn prepare(&mut self, ctx: &egui::Context, cx: &Cx) -> Vec<ChromeAction> {
        self.sidebar_preview = dock::preview(ctx);
        self.parts.iter_mut().flat_map(|part| part.prepare(ctx, cx)).collect()
    }

    /// A part is changing size: hold the terminal grids (no PTY resizes)
    /// until it settles.
    pub fn resizing(&self) -> bool {
        self.parts.iter().any(|part| part.resizing())
    }

    /// Indexes of the overlay parts, in list order.
    pub fn overlays(&self, cx: &Cx) -> Vec<usize> {
        (0..self.parts.len()).filter(|&i| self.parts[i].slot(cx) == Slot::Overlay).collect()
    }

    /// Offers `action` to each part in turn; `true` when one took it.
    pub fn on_action(&mut self, action: Action, cx: &Cx) -> bool {
        self.parts.iter_mut().any(|part| part.on_action(action, cx))
    }

    pub fn keyboard(&self, cx: &Cx) -> Keyboard {
        self.parts.iter().map(|part| part.keyboard(cx)).max().unwrap_or(Keyboard::None)
    }

    /// Height the parts take at the bottom of the pane showing `tab`.
    pub fn pane_footer(&self, ctx: &egui::Context, tab: Id, cx: &Cx) -> f32 {
        self.parts.iter().map(|part| part.pane_footer(ctx, tab, cx)).sum()
    }

    pub fn modal(&self, cx: &Cx) -> bool {
        self.parts.iter().any(|part| part.modal(cx))
    }
}

impl Default for Chrome {
    fn default() -> Self {
        Self::standard()
    }
}

/// Cuts a bar or side panel of `extent` off `rest`: `(part, what is left)`.
/// A side panel takes at most half the width.
pub fn carve(rest: egui::Rect, slot: Slot, extent: f32) -> (egui::Rect, egui::Rect) {
    use egui::{pos2, Rect};
    match slot {
        Slot::Top => {
            let y = (rest.top() + extent).min(rest.bottom());
            (Rect::from_min_max(rest.min, pos2(rest.right(), y)), Rect::from_min_max(pos2(rest.left(), y), rest.max))
        }
        Slot::Bottom => {
            let y = (rest.bottom() - extent).max(rest.top());
            (Rect::from_min_max(pos2(rest.left(), y), rest.max), Rect::from_min_max(rest.min, pos2(rest.right(), y)))
        }
        Slot::Left => {
            let x = rest.left() + extent.min(rest.width() / 2.0).max(0.0);
            (Rect::from_min_max(rest.min, pos2(x, rest.bottom())), Rect::from_min_max(pos2(x, rest.top()), rest.max))
        }
        Slot::Right => {
            let x = rest.right() - extent.min(rest.width() / 2.0).max(0.0);
            (Rect::from_min_max(pos2(x, rest.top()), rest.max), Rect::from_min_max(rest.min, pos2(x, rest.bottom())))
        }
        Slot::Overlay => (rest, rest),
    }
}

/// A region for a bar or side part the island layout does not name: carved
/// from its slot's edge, sized by the part, a gap from the panes.
fn implicit_region(id: &str, slot: Slot) -> Option<islands::Region> {
    use islands::{Edge, Size, Spacing};
    let (edge, outer, cross) = match slot {
        Slot::Top => (Edge::Top, Spacing::None, Spacing::Gap),
        Slot::Bottom => (Edge::Bottom, Spacing::None, Spacing::Gap),
        Slot::Left => (Edge::Left, Spacing::Gap, Spacing::None),
        Slot::Right => (Edge::Right, Spacing::Gap, Spacing::None),
        Slot::Overlay => return None,
    };
    Some(islands::Region {
        id: id.to_string(),
        parts: vec![id.to_string()],
        edge,
        size: Size::Part,
        visible: true,
        outer,
        inner: Spacing::Gap,
        cross,
        card: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Rect};

    #[test]
    fn dialogs_and_redraws_stay_local_while_core_actions_need_the_key() {
        assert!(ChromeAction::Refresh.acts_locally());
        assert!(ChromeAction::CancelClose.acts_locally());
        assert!(ChromeAction::EndMode.acts_locally());
        assert!(!ChromeAction::Switch(1).acts_locally());
        assert!(!ChromeAction::NewWorkspace.acts_locally());
        assert!(!ChromeAction::Run(crate::keys::Action::SplitRight).acts_locally());
        assert!(!ChromeAction::Command("x".into()).acts_locally());
    }

    #[test]
    fn unnamed_parts_get_a_region_before_the_panes() {
        let region = implicit_region("plugin-bar", Slot::Top).unwrap();
        assert_eq!((region.edge, region.parts.clone()), (islands::Edge::Top, vec!["plugin-bar".to_string()]));
        assert!(implicit_region("dialog", Slot::Overlay).is_none());
    }

    #[test]
    fn standard_layout_names_every_standard_bar() {
        let chrome = Chrome::standard();
        for arrangement in [
            islands::Arrangement::default(),
            islands::Arrangement {
                slot: boo_core::settings::WorkspacesSlot::Sidebar,
                sidebar_left: true,
                status_top: false,
            },
        ] {
            let layout = IslandLayout::standard(arrangement);
            let named: Vec<&str> = layout.regions.iter().flat_map(|r| r.parts.iter().map(String::as_str)).collect();
            for id in ["status-bar", "header", "sidebar"] {
                assert!(chrome.parts.iter().any(|p| p.id() == id), "{id} not in the chrome");
                assert!(named.contains(&id), "{id} not in the layout");
            }
        }
    }

    #[test]
    fn carves_bars_and_sides() {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 600.0));
        let (status, rest) = carve(full, Slot::Bottom, 22.0);
        assert_eq!(status, Rect::from_min_max(pos2(0.0, 578.0), pos2(800.0, 600.0)));
        let (bar, rest) = carve(rest, Slot::Top, 28.0);
        assert_eq!(bar, Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 28.0)));
        let (side, panes) = carve(rest, Slot::Right, 240.0);
        assert_eq!(side, Rect::from_min_max(pos2(560.0, 28.0), pos2(800.0, 578.0)));
        assert_eq!(panes, Rect::from_min_max(pos2(0.0, 28.0), pos2(560.0, 578.0)));
        let (left, _) = carve(rest, Slot::Left, 240.0);
        assert_eq!(left, Rect::from_min_max(pos2(0.0, 28.0), pos2(240.0, 578.0)));
    }

    #[test]
    fn a_side_panel_takes_at_most_half() {
        let narrow = Rect::from_min_max(pos2(0.0, 0.0), pos2(300.0, 100.0));
        let (side, panes) = carve(narrow, Slot::Left, 240.0);
        assert_eq!(side.width(), 150.0);
        assert_eq!(panes.width(), 150.0);
    }

    #[test]
    fn standard_chrome_lists_unique_parts() {
        let chrome = Chrome::standard();
        let mut ids: Vec<&str> = chrome.parts.iter().map(|p| p.id()).collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count);
        assert!(ids.contains(&"status-bar"));
    }
}
