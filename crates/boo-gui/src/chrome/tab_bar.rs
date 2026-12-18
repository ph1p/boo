//! A pane's tabs. [`HorizontalTabBar`] is the strip along the top of each
//! pane; [`StandardTabBar`] switches to the vertical list when the
//! `tabOverflowMode` setting asks for it, and shows a lone tab as a title. Both
//! draw tab groups (a chip before each group's tabs) and start tab drags
//! through [`super::tab_drag`].
//!
//! Tabs are rounded pills floating on the pane's own fill: the active one
//! filled and outlined, idle ones bare until hovered. A running agent shows
//! as a spinner (working) or a colored dot in place of the tab's icon. Tabs
//! shrink before the strip scrolls; an overflowing strip fades at its
//! scrolled ends and gets a chevron menu listing every tab. A new-tab
//! button follows the last tab, and the pane's own actions (split, more)
//! sit at the right end.

use boo_core::agents::State;
use boo_core::content::ContentType;
use boo_core::pane::{Pane, TabGroup};
use boo_core::Id;
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{paint_icon, Button, Icon, IconSize, Motion, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Color32, FontId, PointerButton, Pos2, Sense, Stroke, Vec2};

use super::edge_fade::EdgeFade;
use super::key_hints::{self, Place};
use super::{ChromeAction, Cx};
use crate::actions;
use crate::keys::Action;

mod chip;
mod crew_pop;
#[cfg(test)]
pub(crate) use crew_pop::toggle as toggle_crew;
mod pill;
mod strip;
#[cfg(test)]
mod tests;
mod title;
mod wrap;

pub(crate) use chip::draw_chip;
use chip::{chip_width, group_tint, UNFOCUSED};
use pill::{crew_trailer, natural_width, trailing};
pub(crate) use pill::{draw_tab, face, paint_face, paint_pill, pill_rect, Look, TabCell};
pub(crate) use strip::shared_cap;
pub use strip::{clamp_scroll, reveal, strip_layout, tab_icon, StripLayout};
pub use wrap::{wrap_layout, WrapLayout};

/// Space between the bar's edges and its pills and buttons.
const STRIP_PAD: f32 = Space::XS;
/// Space after each pill (part of its slot, so slots stay contiguous).
const PILL_GAP: f32 = Space::XXS;
/// The new-tab, overflow and pane buttons.
const BUTTON: f32 = Size::CONTROL_SM;
/// Space between two buttons side by side, as in panel headers.
const BUTTON_GAP: f32 = boo_plugin::ui::ACTION_GAP;

/// What a tab shows: its process icon, title and agent state. Tabs and the
/// ghost of a dragged tab paint it the same way ([`paint_face`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub label: String,
    pub icon: Icon,
    /// The page's own icon (a browser tab's favicon), drawn in place of `icon`.
    pub favicon: Option<egui::TextureId>,
    pub state: Option<State>,
    /// The tab's profile badge, drawn after the title.
    pub badge: Option<String>,
    /// The profile's tab color: tints the badge and underlines the tab.
    pub accent: Option<Color32>,
}

/// Draws one pane's tabs and turns clicks into [`ChromeAction`]s.
pub trait TabBar {
    /// Splits a pane's rect into the tab strip and the body for its content.
    fn split(&self, pane: egui::Rect) -> (egui::Rect, egui::Rect);
    /// [`TabBar::split`] for a bar whose shape follows the settings and
    /// `pane`'s tabs (a wrapped strip grows a row at a time).
    fn split_for(&self, _ui: &egui::Ui, rect: egui::Rect, _pane: &Pane, _cx: &Cx) -> (egui::Rect, egui::Rect) {
        self.split(rect)
    }
    /// Draws `pane`'s tabs in `bar`; `focused`: the pane has focus.
    fn show(&mut self, ui: &mut egui::Ui, bar: egui::Rect, pane: &Pane, focused: bool, cx: &Cx) -> Vec<ChromeAction>;
    /// Runs once a frame after every pane drew (a tab drag resolves here).
    fn finish(&mut self, _ui: &mut egui::Ui, _cx: &Cx) -> Vec<ChromeAction> {
        Vec::new()
    }
}

/// Whether tab groups draw (chips, tints, collapsing).
pub const GROUPS: bool = cfg!(feature = "tab-groups");

/// One entry of a tab strip, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripItem {
    /// A group's chip, before its first tab.
    Group(Id),
    /// A visible tab, by index.
    Tab(usize),
}

/// The strip's entries. With `groups`, each run of grouped tabs gets a chip
/// and a collapsed group shows only its chip; without, every tab shows.
pub fn strip_items(pane: &Pane, groups: bool) -> Vec<StripItem> {
    let mut items = Vec::new();
    let mut previous = None;
    for (index, tab) in pane.tabs().iter().enumerate() {
        // A helper shows through its parent's tab.
        if pane.is_helper(index) {
            continue;
        }
        let group = if groups { pane.group(tab.group_id) } else { None };
        if let Some(group) = group {
            if previous != Some(group.id) {
                items.push(StripItem::Group(group.id));
            }
            if !group.is_collapsed {
                items.push(StripItem::Tab(index));
            }
        } else {
            items.push(StripItem::Tab(index));
        }
        previous = group.map(|group| group.id);
    }
    items
}

/// Tabs side by side above the pane, each as wide as its title (within
/// `min..=preferred`), shrinking evenly as more open, then scrolling.
#[derive(Clone, Copy, Debug)]
pub struct HorizontalTabBar {
    pub height: f32,
    /// Widest a tab gets, however long its title.
    pub preferred: f32,
    /// Narrowest a tab gets before the strip scrolls.
    pub min: f32,
}

impl Default for HorizontalTabBar {
    fn default() -> Self {
        HorizontalTabBar { height: Size::TAB, preferred: 320.0, min: 100.0 }
    }
}

/// The pane's buttons at the end of a bar whose right edge is `right`,
/// centred on `mid`: split right, split down, more.
fn pane_button_rects(right: f32, mid: f32) -> PaneButtons {
    let more = egui::Rect::from_center_size(pos2(right - STRIP_PAD - BUTTON / 2.0, mid), Vec2::splat(BUTTON));
    let down = more.translate(vec2(-(BUTTON + BUTTON_GAP), 0.0));
    let split = down.translate(vec2(-(BUTTON + BUTTON_GAP), 0.0));
    PaneButtons { right: split, down, more }
}

/// The new-tab button at `rect`.
fn new_tab_button(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    pane: &Pane,
    focused: bool,
    cx: &Cx,
    actions: &mut Vec<ChromeAction>,
) {
    // A pane of plugin panels takes no tabs.
    if pane.is_panel_pane() {
        return;
    }
    let response = ui.put(rect, icon_button(Icon::Plus, "New Tab"));
    if focused {
        key_hints::register_action(ui.ctx(), rect, Action::NewTab, cx.model.mac, Place::Bottom);
    }
    if response.clicked() {
        actions.push(ChromeAction::FocusPane(pane.id));
        actions.push(ChromeAction::Run(Action::NewTab));
    }
}

/// A square [`BUTTON`] with an inline icon: the bar's buttons.
pub(super) fn icon_button(icon: Icon, tooltip: &str) -> Button {
    Button::icon_only(icon).square(BUTTON, IconSize::INLINE).tooltip(tooltip)
}

/// A tooltip naming `action` with its shortcut: `Split Right  ⌘D`.
pub(super) fn action_tooltip(title: &str, action: Action) -> String {
    match crate::app_commands::title_and_shortcut(action) {
        Some((_, shortcut)) => {
            format!("{title}  {}", boo_plugin::menu::shortcut_label(shortcut, cfg!(target_os = "macos")))
        }
        None => title.to_string(),
    }
}

/// Where the pane's buttons sit.
struct PaneButtons {
    right: egui::Rect,
    down: egui::Rect,
    more: egui::Rect,
}

/// The pane's own buttons at the end of the bar: split right (a vertical
/// divider), split down (a horizontal one), and a menu of the rest. Each
/// acts on this pane, so it takes focus first.
fn pane_buttons(
    ui: &mut egui::Ui,
    at: PaneButtons,
    pane: &Pane,
    focused: bool,
    cx: &Cx,
    actions: &mut Vec<ChromeAction>,
) {
    // A pane of plugin panels is no terminal: no new tab, split or more.
    if pane.is_panel_pane() {
        return;
    }
    if focused {
        let (ctx, mac) = (ui.ctx(), cx.model.mac);
        key_hints::register_action(ctx, at.right, Action::SplitRight, mac, Place::Bottom);
        key_hints::register_action(ctx, at.down, Action::SplitDown, mac, Place::Bottom);
    }
    let run = |actions: &mut Vec<ChromeAction>, action: Action| {
        actions.push(ChromeAction::FocusPane(pane.id));
        actions.push(ChromeAction::Run(action));
    };
    if ui.put(at.right, icon_button(Icon::Columns2, &action_tooltip("Split Right", Action::SplitRight))).clicked() {
        run(actions, Action::SplitRight);
    }
    if ui.put(at.down, icon_button(Icon::Rows2, &action_tooltip("Split Down", Action::SplitDown))).clicked() {
        run(actions, Action::SplitDown);
    }
    let response = ui.put(at.more, icon_button(Icon::Ellipsis, "More"));
    let owner = egui::Id::unique(("boo.pane_more", pane.id));
    if response.clicked() {
        let mac = cx.model.mac;
        let mut menu = ActionMenu::new();
        let item = |menu: &mut ActionMenu<Action>, action: Action, icon: Icon| {
            menu.add(super::pane_menu::entry(action, mac).icon(icon), action);
        };
        item(&mut menu, Action::NewTab, Icon::Plus);
        menu.separator();
        item(&mut menu, Action::SplitRight, Icon::Columns2);
        item(&mut menu, Action::SplitDown, Icon::Rows2);
        if cx.model.ws.split_tree().leaf_count() > 1 {
            item(&mut menu, Action::ZoomPane, Icon::Maximize);
            item(&mut menu, Action::EqualizeSplits, Icon::LayoutGrid);
        }
        #[cfg(feature = "detached-panes")]
        item(&mut menu, Action::DetachPane, Icon::AppWindow);
        if pane.active_tab().is_some() {
            menu.separator();
            item(&mut menu, Action::CloseTab, Icon::X);
        }
        menu.show_for(ui.ctx(), owner, &response);
    }
    if let Some(action) = ActionMenu::<Action>::take(ui.ctx(), owner) {
        run(actions, action);
    }
}

/// The chevron after an overflowing strip: a menu of every tab.
fn overflow_menu(ui: &mut egui::Ui, rect: egui::Rect, pane: &Pane, actions: &mut Vec<ChromeAction>) {
    let response = ui.put(rect, icon_button(Icon::ChevronDown, "All Tabs"));
    let owner = egui::Id::unique(("boo.tab_overflow", pane.id));
    if response.clicked() {
        let mut menu = ActionMenu::new();
        for (index, tab) in pane.tabs().iter().enumerate().filter(|&(index, _)| !pane.is_helper(index)) {
            let active = pane.crew_shows(index);
            menu.add(
                MenuItem::new("", actions::tab_label(tab)).checked(active),
                ChromeAction::SelectTab { pane: pane.id, index },
            );
        }
        menu.show_for(ui.ctx(), owner, &response);
    }
    if let Some(action) = ActionMenu::<ChromeAction>::take(ui.ctx(), owner) {
        actions.push(action);
    }
}

/// The tab bar the standard chrome uses: the horizontal strip, wrapped into
/// rows, or the vertical list, as the workspace's effective
/// `tabOverflowMode` says.
#[derive(Clone, Copy, Debug, Default)]
pub struct StandardTabBar {
    pub horizontal: HorizontalTabBar,
    #[cfg(feature = "vertical-tabs")]
    pub vertical: super::vertical_tab_bar::VerticalTabBar,
}

/// The shape of a pane's tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabLayout {
    /// One row that scrolls (`tabOverflowMode` Scroll).
    Strip,
    /// Rows that wrap (Wrap).
    Wrap,
    /// A list beside the pane (Vertical), on its right when `right`.
    Column { right: bool },
}

/// The shown workspace's tab layout: its own settings, else the global ones.
pub fn tab_layout(cx: &Cx) -> TabLayout {
    use boo_core::settings::{TabOverflowMode, VerticalTabSide};
    let ws = Some(&cx.model.ws.settings);
    let (mode, side) = cx.core.read_settings(|settings| {
        (settings.effective_settings(ws).tab_overflow_mode, settings.effective_vertical_tab_side(ws))
    });
    match mode {
        TabOverflowMode::Scroll => TabLayout::Strip,
        TabOverflowMode::Wrap => TabLayout::Wrap,
        TabOverflowMode::Vertical if cfg!(feature = "vertical-tabs") => {
            TabLayout::Column { right: side == VerticalTabSide::Right }
        }
        TabOverflowMode::Vertical => TabLayout::Strip,
    }
}

impl TabBar for StandardTabBar {
    fn split(&self, pane: egui::Rect) -> (egui::Rect, egui::Rect) {
        self.horizontal.split(pane)
    }

    fn split_for(&self, ui: &egui::Ui, rect: egui::Rect, pane: &Pane, cx: &Cx) -> (egui::Rect, egui::Rect) {
        match tab_layout(cx) {
            TabLayout::Strip => self.horizontal.split(rect),
            TabLayout::Wrap => self.horizontal.split_wrapped(ui, rect, pane, cx),
            #[cfg(feature = "vertical-tabs")]
            TabLayout::Column { right } => {
                super::vertical_tab_bar::VerticalTabBar { right, ..self.vertical }.split(rect)
            }
            #[cfg(not(feature = "vertical-tabs"))]
            TabLayout::Column { .. } => self.horizontal.split(rect),
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, bar: egui::Rect, pane: &Pane, focused: bool, cx: &Cx) -> Vec<ChromeAction> {
        match tab_layout(cx) {
            TabLayout::Strip | TabLayout::Wrap if title::bare(pane) => title::show(ui, bar, pane, focused, cx),
            TabLayout::Strip => self.horizontal.show(ui, bar, pane, focused, cx),
            TabLayout::Wrap => self.horizontal.show_wrapped(ui, bar, pane, focused, cx),
            #[cfg(feature = "vertical-tabs")]
            TabLayout::Column { right } => {
                self.vertical.right = right;
                self.vertical.show(ui, bar, pane, focused, cx)
            }
            #[cfg(not(feature = "vertical-tabs"))]
            TabLayout::Column { .. } => self.horizontal.show(ui, bar, pane, focused, cx),
        }
    }

    fn finish(&mut self, ui: &mut egui::Ui, cx: &Cx) -> Vec<ChromeAction> {
        finish_drag(ui, cx)
    }
}

#[cfg(feature = "tab-drag")]
fn finish_drag(ui: &egui::Ui, cx: &Cx) -> Vec<ChromeAction> {
    super::tab_drag::finish(ui, cx)
}

#[cfg(not(feature = "tab-drag"))]
fn finish_drag(_ui: &egui::Ui, _cx: &Cx) -> Vec<ChromeAction> {
    Vec::new()
}

/// Whether the shown workspace lists its tabs vertically: its own
/// `tabOverflowMode`, else the global one.
pub fn vertical_tabs(cx: &Cx) -> bool {
    use boo_core::settings::TabOverflowMode;
    cx.core.read_settings(|settings| settings.effective_settings(Some(&cx.model.ws.settings)).tab_overflow_mode)
        == TabOverflowMode::Vertical
}
