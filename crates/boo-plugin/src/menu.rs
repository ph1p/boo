//! Context menus described as data.
//!
//! A plugin or a chrome part builds a [`ContextMenu`] when the user right-clicks
//! and hands it to the host with [`ContextMenu::show`]. The host shows it as a
//! native menu (macOS, Windows) or as the styled egui popup in [`popup`]
//! (Linux, or when no native menu is available), and the chosen item's id
//! comes back on a later frame through [`take_choice`].
//!
//! [`ActionMenu`] does the bookkeeping for the common case: each item carries
//! a value of the caller's action type, and [`ActionMenu::take`] returns the
//! chosen one, so the caller keeps no state between frames.
//!
//! The model and the keyboard rules are pure and unit-tested; requests and
//! choices travel through the egui context's temporary data.

pub mod popup;

use egui::{Context, Id, Pos2, Rect, ViewportId};

use crate::style::Icon;

/// One clickable menu item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    /// Returned by [`take_choice`] when the item is chosen.
    pub id: String,
    pub label: String,
    pub icon: Option<Icon>,
    /// A shortcut hint in [`crate::Shortcut`] form (`"Primary+C"`); shown
    /// only, the menu does not bind it.
    pub shortcut: Option<String>,
    pub enabled: bool,
    /// `Some` for a checkbox item.
    pub checked: Option<bool>,
    /// Deletes or closes something: drawn in the error color.
    pub destructive: bool,
}

impl MenuItem {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            shortcut: None,
            enabled: true,
            checked: None,
            destructive: false,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }
}

/// A nested menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submenu {
    pub label: String,
    pub icon: Option<Icon>,
    pub enabled: bool,
    pub entries: Vec<MenuEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    Item(MenuItem),
    Separator,
    Submenu(Submenu),
}

impl MenuEntry {
    /// Whether the keyboard can stop on this entry: an enabled item or a
    /// submenu with something in it.
    pub fn selectable(&self) -> bool {
        match self {
            MenuEntry::Item(item) => item.enabled,
            MenuEntry::Submenu(sub) => sub.enabled && !sub.entries.is_empty(),
            MenuEntry::Separator => false,
        }
    }
}

/// A whole context menu.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextMenu {
    pub entries: Vec<MenuEntry>,
}

impl ContextMenu {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(MenuEntry::Item(item));
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(MenuEntry::Separator);
        self
    }

    pub fn submenu(mut self, label: impl Into<String>, menu: ContextMenu) -> Self {
        self.entries.push(MenuEntry::Submenu(Submenu {
            label: label.into(),
            icon: None,
            enabled: true,
            entries: menu.entries,
        }));
        self
    }

    pub fn is_empty(&self) -> bool {
        self.entries.iter().all(|e| matches!(e, MenuEntry::Separator))
    }

    /// The menu without empty submenus, and without separators at either end
    /// or next to each other.
    pub fn normalized(self) -> Self {
        Self { entries: normalize(self.entries) }
    }

    /// Asks the host to show this menu at the pointer for `owner`; the choice
    /// arrives through [`take_choice`] with the same owner. A later request in
    /// the same frame replaces this one.
    pub fn show(self, ctx: &Context, owner: Id) {
        let menu = self.normalized();
        if menu.is_empty() {
            return;
        }
        let pos = ctx.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos())).unwrap_or_default();
        menu.request(ctx, owner, pos, None);
    }

    /// Like [`ContextMenu::show`], for a menu that belongs to a button: it
    /// opens under `anchor`'s left edge, not at the pointer.
    pub fn show_at(self, ctx: &Context, owner: Id, anchor: Rect) {
        let menu = self.normalized();
        if menu.is_empty() {
            return;
        }
        menu.request(ctx, owner, anchor.left_bottom(), Some(anchor));
    }

    fn request(self, ctx: &Context, owner: Id, pos: Pos2, anchor: Option<Rect>) {
        let viewport = ctx.viewport_id();
        let owner = scoped(viewport, owner);
        ctx.data_mut(|d| d.insert_temp(request_id(), MenuRequest { owner, menu: self, pos, anchor, viewport }));
        ctx.request_repaint();
    }
}

fn normalize(entries: Vec<MenuEntry>) -> Vec<MenuEntry> {
    let mut out: Vec<MenuEntry> = Vec::with_capacity(entries.len());
    for entry in entries {
        match entry {
            MenuEntry::Separator => {
                if out.last().is_some_and(|e| !matches!(e, MenuEntry::Separator)) {
                    out.push(MenuEntry::Separator);
                }
            }
            MenuEntry::Submenu(mut sub) => {
                sub.entries = normalize(sub.entries);
                if !sub.entries.is_empty() {
                    out.push(MenuEntry::Submenu(sub));
                }
            }
            item => out.push(item),
        }
    }
    while matches!(out.last(), Some(MenuEntry::Separator)) {
        out.pop();
    }
    out
}

/// A menu waiting for the host to show it.
#[derive(Clone, Debug)]
pub struct MenuRequest {
    pub owner: Id,
    pub menu: ContextMenu,
    /// Where the pointer was, in points, in `viewport`.
    pub pos: Pos2,
    /// The button the menu hangs from, if any; `pos` is its bottom-left.
    pub anchor: Option<Rect>,
    /// The window (egui viewport) the menu belongs to: it pops up there.
    pub viewport: ViewportId,
}

/// `owner` as seen from `viewport`. The same part draws in every main
/// window under the same id; scoping it per window keeps a choice in one
/// window from reaching the part in another. The root keeps plain ids.
pub fn scoped(viewport: ViewportId, owner: Id) -> Id {
    if viewport == ViewportId::ROOT {
        owner
    } else {
        owner.with(("boo.menu.viewport", viewport))
    }
}

fn request_id() -> Id {
    Id::unique("boo.menu.request")
}

fn choice_id(owner: Id) -> Id {
    owner.with("boo.menu.choice")
}

fn actions_id(owner: Id) -> Id {
    owner.with("boo.menu.actions")
}

/// Removes and returns the temporary value at `id`.
fn take_temp<T: Clone + Send + Sync + 'static>(ctx: &Context, id: Id) -> Option<T> {
    ctx.data_mut(|d| {
        let value = d.get_temp::<T>(id);
        d.remove::<T>(id);
        value
    })
}

/// Host side: the menu requested this frame, if any.
pub fn take_request(ctx: &Context) -> Option<MenuRequest> {
    take_temp::<MenuRequest>(ctx, request_id())
}

/// Host side: `item` was chosen in `owner`'s menu.
pub fn deliver(ctx: &Context, owner: Id, item: impl Into<String>) {
    ctx.data_mut(|d| d.insert_temp(choice_id(owner), item.into()));
    ctx.request_repaint();
}

/// The id of the item chosen in `owner`'s menu, in the current window,
/// since the last call.
pub fn take_choice(ctx: &Context, owner: Id) -> Option<String> {
    take_temp::<String>(ctx, choice_id(scoped(ctx.viewport_id(), owner)))
}

/// Builds a [`ContextMenu`] whose items carry actions of type `A`.
#[derive(Clone, Debug)]
pub struct ActionMenu<A> {
    entries: Vec<MenuEntry>,
    actions: Vec<A>,
}

impl<A> Default for ActionMenu<A> {
    fn default() -> Self {
        Self { entries: Vec::new(), actions: Vec::new() }
    }
}

impl<A: Clone + Send + Sync + 'static> ActionMenu<A> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `item` (its id is replaced) that runs `action`.
    pub fn add(&mut self, item: MenuItem, action: A) -> &mut Self {
        let id = self.actions.len().to_string();
        self.actions.push(action);
        self.entries.push(MenuEntry::Item(MenuItem { id, ..item }));
        self
    }

    /// Adds a plain item.
    pub fn action(&mut self, label: impl Into<String>, action: A) -> &mut Self {
        self.add(MenuItem::new("", label), action)
    }

    pub fn separator(&mut self) -> &mut Self {
        self.entries.push(MenuEntry::Separator);
        self
    }

    /// Adds a submenu filled by `build`.
    pub fn submenu(&mut self, label: impl Into<String>, build: impl FnOnce(&mut ActionMenu<A>)) -> &mut Self {
        let mut child = ActionMenu { entries: Vec::new(), actions: std::mem::take(&mut self.actions) };
        build(&mut child);
        self.actions = child.actions;
        self.entries.push(MenuEntry::Submenu(Submenu {
            label: label.into(),
            icon: None,
            enabled: true,
            entries: child.entries,
        }));
        self
    }

    /// The menu and the actions its item ids index.
    pub fn finish(self) -> (ContextMenu, Vec<A>) {
        (ContextMenu { entries: self.entries }, self.actions)
    }

    /// The action an item id stands for.
    pub fn resolve(actions: &[A], id: &str) -> Option<A> {
        id.parse::<usize>().ok().and_then(|i| actions.get(i).cloned())
    }

    /// Shows the menu at the pointer for `owner`; [`ActionMenu::take`]
    /// returns the chosen action on a later frame.
    pub fn show(self, ctx: &Context, owner: Id) {
        self.open(ctx, owner, |menu| menu.show(ctx, owner));
    }

    /// Like [`ActionMenu::show`], under the button `anchor`.
    pub fn show_below(self, ctx: &Context, owner: Id, anchor: Rect) {
        self.open(ctx, owner, |menu| menu.show_at(ctx, owner, anchor));
    }

    /// Like [`ActionMenu::show`], under the widget `response` belongs to.
    pub fn show_for(self, ctx: &Context, owner: Id, response: &egui::Response) {
        self.show_below(ctx, owner, response.rect);
    }

    /// Stores the actions the item ids index, then lets `request` place the
    /// menu.
    fn open(self, ctx: &Context, owner: Id, request: impl FnOnce(ContextMenu)) {
        let (menu, actions) = self.finish();
        let key = actions_id(scoped(ctx.viewport_id(), owner));
        ctx.data_mut(|d| d.insert_temp(key, std::sync::Arc::new(actions)));
        request(menu);
    }

    /// The action chosen in `owner`'s menu since the last call.
    pub fn take(ctx: &Context, owner: Id) -> Option<A> {
        let id = take_choice(ctx, owner)?;
        let key = actions_id(scoped(ctx.viewport_id(), owner));
        let actions = take_temp::<std::sync::Arc<Vec<A>>>(ctx, key)?;
        Self::resolve(&actions, &id)
    }
}

/// The next entry the keyboard stops on from `cursor`, `delta` steps away
/// (`1` down, `-1` up), wrapping around; `None` when nothing is selectable.
pub fn step(entries: &[MenuEntry], cursor: Option<usize>, delta: i32) -> Option<usize> {
    let n = entries.len();
    if n == 0 || !entries.iter().any(MenuEntry::selectable) {
        return None;
    }
    let mut i = match cursor {
        Some(c) => c as i64,
        None if delta >= 0 => -1,
        None => n as i64,
    };
    for _ in 0..n {
        i = (i + delta.signum() as i64).rem_euclid(n as i64);
        if entries[i as usize].selectable() {
            return Some(i as usize);
        }
    }
    None
}

/// The first entry the keyboard can stop on.
pub fn first(entries: &[MenuEntry]) -> Option<usize> {
    step(entries, None, 1)
}

/// A shortcut hint for display: `"Primary+Shift+C"` reads `⇧⌘C` on macOS
/// and `Ctrl+Shift+C` elsewhere.
pub fn shortcut_label(spec: &str, mac: bool) -> String {
    crate::Shortcut::parse(spec).map_or_else(|| spec.to_string(), |s| s.label(mac))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str) -> MenuEntry {
        MenuEntry::Item(MenuItem::new(id, id))
    }

    fn ids(entries: &[MenuEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                MenuEntry::Item(i) => i.id.clone(),
                MenuEntry::Separator => "-".into(),
                MenuEntry::Submenu(s) => format!("[{}]", s.label),
            })
            .collect()
    }

    #[test]
    fn normalizing_drops_stray_separators_and_empty_submenus() {
        let menu = ContextMenu::new()
            .separator()
            .item(MenuItem::new("a", "A"))
            .separator()
            .separator()
            .submenu("Empty", ContextMenu::new().separator())
            .item(MenuItem::new("b", "B"))
            .separator()
            .normalized();
        assert_eq!(ids(&menu.entries), ["a", "-", "b"]);
        assert!(ContextMenu::new().separator().is_empty());
    }

    #[test]
    fn steps_skip_separators_and_disabled_items_and_wrap() {
        let entries = vec![
            item("a"),
            MenuEntry::Separator,
            MenuEntry::Item(MenuItem::new("off", "Off").enabled(false)),
            item("b"),
        ];
        assert_eq!(first(&entries), Some(0));
        assert_eq!(step(&entries, Some(0), 1), Some(3));
        assert_eq!(step(&entries, Some(3), 1), Some(0));
        assert_eq!(step(&entries, Some(0), -1), Some(3));
        assert_eq!(step(&entries, None, -1), Some(3));
        assert_eq!(step(&[MenuEntry::Separator], None, 1), None);
        assert_eq!(step(&[], None, 1), None);
    }

    #[test]
    fn action_menus_number_items_across_submenus() {
        let mut menu = ActionMenu::new();
        menu.action("One", 1).separator().submenu("More", |m| {
            m.action("Two", 2).add(MenuItem::new("ignored", "Three").destructive(), 3);
        });
        menu.action("Four", 4);
        let (menu, actions) = menu.finish();
        assert_eq!(ids(&menu.entries), ["0", "-", "[More]", "3"]);
        let MenuEntry::Submenu(sub) = &menu.entries[2] else { panic!("submenu") };
        assert_eq!(ids(&sub.entries), ["1", "2"]);
        assert_eq!(ActionMenu::resolve(&actions, "2"), Some(3));
        assert_eq!(ActionMenu::resolve(&actions, "3"), Some(4));
        assert_eq!(ActionMenu::<i32>::resolve(&actions, "9"), None);
        assert_eq!(ActionMenu::<i32>::resolve(&actions, "x"), None);
    }

    #[test]
    fn choices_route_to_their_owner_once() {
        let ctx = Context::default();
        let owner = Id::unique("owner");
        let mut menu = ActionMenu::new();
        menu.action("Copy", "copy").action("Paste", "paste");
        menu.show(&ctx, owner);
        let request = take_request(&ctx).expect("a request");
        assert_eq!(request.owner, owner);
        assert!(take_request(&ctx).is_none());
        assert_eq!(ActionMenu::<&str>::take(&ctx, owner), None);
        deliver(&ctx, owner, "1");
        assert_eq!(ActionMenu::<&str>::take(&ctx, Id::unique("other")), None);
        assert_eq!(ActionMenu::<&str>::take(&ctx, owner), Some("paste"));
        assert_eq!(ActionMenu::<&str>::take(&ctx, owner), None);
    }

    #[test]
    fn owners_are_scoped_per_window() {
        let owner = Id::unique("owner");
        let other = ViewportId::from_hash_of("second");
        assert_eq!(scoped(ViewportId::ROOT, owner), owner);
        assert_ne!(scoped(other, owner), owner);
        assert_ne!(scoped(other, owner), scoped(ViewportId::from_hash_of("third"), owner));
        assert_eq!(scoped(other, owner), scoped(other, owner));
    }

    #[test]
    fn requests_name_their_window() {
        let ctx = Context::default();
        ContextMenu::new().item(MenuItem::new("a", "A")).show(&ctx, Id::unique("o"));
        let request = take_request(&ctx).expect("a request");
        assert_eq!(request.viewport, ViewportId::ROOT);
        assert_eq!(request.owner, Id::unique("o"));
    }

    #[test]
    fn empty_menus_are_not_requested() {
        let ctx = Context::default();
        ContextMenu::new().separator().show(&ctx, Id::unique("o"));
        assert!(take_request(&ctx).is_none());
    }
}
