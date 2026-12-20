use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver};

use muda::accelerator::{Accelerator, KeyAccelerator};
use muda::{CheckMenuItem, IsMenuItem, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};

use super::{menus, Action, Entry, MenuCommand, NativeItem, WorkspacesSlot};

/// The native menus, kept alive, and where their clicks arrive.
pub struct Installed {
    _menu: muda::Menu,
    commands: HashMap<MenuId, MenuCommand>,
    events: Receiver<MenuId>,
    /// Items that run a command by id, to enable and disable them.
    items: Vec<(&'static str, MenuItem)>,
    /// Ids last enabled (true) or disabled (false) through `set_enabled`.
    enabled: HashMap<&'static str, bool>,
    /// Items that run an app action, with whether each is enabled.
    actions: Vec<(Action, MenuItem, bool)>,
    /// Items of [`super::CHECKED`] actions, with whether each shows its checkmark.
    checks: Vec<(Action, CheckMenuItem, bool)>,
    /// Every item that can hold a shortcut, with its menu and entry index in
    /// [`menus`], to re-set the accelerators when the keymap changes.
    shortcut_items: Vec<(MenuItem, usize, usize)>,
    /// File > Recently Closed, with the labels it lists now.
    recent: Option<(Submenu, Option<Vec<String>>)>,
    /// File > Open Recent, with the labels it lists now.
    open_recent: Option<(Submenu, Option<Vec<String>>)>,
    /// View > Workspaces In, one item per place, and the place checked now.
    places: (Vec<(WorkspacesSlot, CheckMenuItem)>, Option<WorkspacesSlot>),
}

impl Installed {
    /// Opens the menus as a popup at `at` (logical points from the
    /// window's top-left), for the menu button that stands in for the menu
    /// bar on Windows. Returns once the menu closed; its click arrives
    /// through the event handler like a menu bar click.
    #[cfg(windows)]
    pub fn popup(&self, window: &impl raw_window_handle::HasWindowHandle, at: (f64, f64)) -> bool {
        use muda::ContextMenu as _;
        use raw_window_handle::RawWindowHandle;
        let Ok(handle) = window.window_handle() else { return false };
        let RawWindowHandle::Win32(win32) = handle.as_raw() else { return false };
        let position = muda::dpi::Position::Logical(muda::dpi::LogicalPosition::new(at.0, at.1));
        // SAFETY: the handle is a live Boo window, on its thread.
        unsafe { self._menu.show_context_menu_for_hwnd(win32.hwnd.get(), Some(position)) };
        true
    }

    /// The commands chosen since the last call, and the ids of other
    /// chosen items.
    pub fn take(&self) -> (Vec<MenuCommand>, Vec<String>) {
        let mut commands = Vec::new();
        let mut others = Vec::new();
        for id in self.events.try_iter() {
            match self.commands.get(&id) {
                Some(command) => commands.push(command.clone()),
                None => others.push(id.0),
            }
        }
        (commands, others)
    }

    /// Enables or disables the items that run any of `ids`.
    pub fn set_enabled(&mut self, ids: &[&'static str], on: bool) {
        for &id in ids {
            if self.enabled.insert(id, on) == Some(on) {
                continue;
            }
            for (_, item) in self.items.iter().filter(|(item_id, _)| *item_id == id) {
                item.set_enabled(on);
            }
        }
    }

    /// Shows or hides the checkmark on the items that run `action`.
    pub fn set_action_checked(&mut self, action: Action, on: bool) {
        for (_, item, checked) in self.checks.iter_mut().filter(|(a, _, checked)| *a == action && *checked != on) {
            item.set_checked(on);
            *checked = on;
        }
    }

    /// Sets each item's accelerator from the keymap now in force.
    pub fn refresh_shortcuts(&self) {
        let mac = cfg!(target_os = "macos");
        let menus = menus(mac);
        for (item, menu_index, entry_index) in &self.shortcut_items {
            let Some(Entry::Item { command, shortcut, .. }) =
                menus.get(*menu_index).and_then(|m| m.entries.get(*entry_index))
            else {
                continue;
            };
            if !matches!(command, MenuCommand::Action(_)) {
                continue;
            }
            match shortcut.as_deref() {
                Some(spec) => set_shortcut(item, spec, true),
                None => {
                    let _ = item.set_accelerator(None::<Accelerator>);
                    let _ = item.set_key_accelerator(None::<KeyAccelerator>);
                }
            }
        }
    }

    /// Lists `rows` in Recently Closed, one item per closed item; an
    /// empty list shows a disabled placeholder.
    pub fn set_recently_closed(&mut self, rows: &[String]) {
        let Some((submenu, shown)) = &mut self.recent else { return };
        if shown.as_deref() == Some(rows) {
            return;
        }
        while let Some(old) = submenu.remove_at(0) {
            self.commands.remove(old.id());
        }
        if rows.is_empty() {
            let _ = submenu.append(&MenuItem::new(super::NOTHING_CLOSED, false, None));
        }
        for (place, label) in rows.iter().enumerate() {
            let item = MenuItem::new(label, true, None);
            self.commands.insert(item.id().clone(), MenuCommand::ReopenClosed(place));
            let _ = submenu.append(&item);
        }
        *shown = Some(rows.to_vec());
    }

    /// Lists `rows` in Open Recent, one item per workspace, then Clear; an
    /// empty list disables the submenu.
    pub fn set_open_recent(&mut self, rows: &[String]) {
        let Some((submenu, shown)) = &mut self.open_recent else { return };
        if shown.as_deref() == Some(rows) {
            return;
        }
        while let Some(old) = submenu.remove_at(0) {
            self.commands.remove(old.id());
        }
        for (place, label) in rows.iter().enumerate() {
            let item = MenuItem::new(label, true, None);
            self.commands.insert(item.id().clone(), MenuCommand::OpenRecent(place));
            let _ = submenu.append(&item);
        }
        if !rows.is_empty() {
            let clear = MenuItem::new(super::CLEAR_RECENT, true, None);
            self.commands.insert(clear.id().clone(), MenuCommand::ClearRecent);
            let _ = submenu.append_items(&[&PredefinedMenuItem::separator(), &clear]);
        }
        submenu.set_enabled(!rows.is_empty());
        *shown = Some(rows.to_vec());
    }

    /// Checks the Workspaces In item of `slot` and unchecks the others.
    pub fn set_workspaces_slot(&mut self, slot: WorkspacesSlot) {
        let (items, shown) = &mut self.places;
        if *shown == Some(slot) {
            return;
        }
        for (place, item) in items.iter() {
            item.set_checked(*place == slot);
        }
        *shown = Some(slot);
    }

    /// Enables or disables the items that run `action`.
    pub fn set_action_enabled(&mut self, action: Action, on: bool) {
        for (_, item, enabled) in self.actions.iter_mut().filter(|(a, _, enabled)| *a == action && *enabled != on) {
            item.set_enabled(on);
            *enabled = on;
        }
    }
}

pub fn install(cc: &eframe::CreationContext<'_>) -> Option<Installed> {
    let mac = cfg!(target_os = "macos");
    let bar = muda::Menu::new();
    let mut commands = HashMap::new();
    let mut items = Vec::new();
    let mut actions = Vec::new();
    let mut checks = Vec::new();
    let mut shortcut_items = Vec::new();
    let mut window_menu = None;
    let mut help_menu = None;
    let mut recent = None;
    let mut open_recent = None;
    let mut places = Vec::new();
    for (menu_index, menu) in menus(mac).into_iter().enumerate() {
        let submenu = Submenu::new(menu.title, true);
        for (entry_index, entry) in menu.entries.iter().enumerate() {
            let appended = match entry {
                Entry::Separator => submenu.append(&PredefinedMenuItem::separator()),
                Entry::RecentlyClosed => {
                    let list = Submenu::new(super::RECENTLY_CLOSED, false);
                    let appended = submenu.append(&list);
                    recent = Some(list);
                    appended
                }
                Entry::OpenRecent => {
                    let list = Submenu::new(super::OPEN_RECENT, false);
                    let appended = submenu.append(&list);
                    open_recent = Some(list);
                    appended
                }
                Entry::WorkspacesIn => {
                    let list = Submenu::new(super::WORKSPACES_IN, true);
                    for (title, slot) in super::WORKSPACE_PLACES {
                        let item = CheckMenuItem::new(title, true, false, None);
                        commands.insert(item.id().clone(), MenuCommand::WorkspacesIn(slot));
                        let _ = list.append(&item);
                        places.push((slot, item));
                    }
                    submenu.append(&list)
                }
                Entry::Native(item) => submenu.append(&predefined(*item)),
                Entry::Item { title, command: MenuCommand::Action(action), .. } if super::CHECKED.contains(action) => {
                    // A toggle: no shortcut, a checkmark instead.
                    let item = CheckMenuItem::new(title, true, false, None);
                    commands.insert(item.id().clone(), MenuCommand::Action(*action));
                    let appended = submenu.append(&item);
                    checks.push((*action, item, false));
                    appended
                }
                Entry::Item { title, command, shortcut } => {
                    let item = MenuItem::new(title, true, None);
                    if let Some(spec) = shortcut.as_deref() {
                        set_shortcut(&item, spec, matches!(command, MenuCommand::Action(_)));
                    }
                    shortcut_items.push((item.clone(), menu_index, entry_index));
                    commands.insert(item.id().clone(), command.clone());
                    let appended = submenu.append(&item);
                    match command {
                        MenuCommand::Command(id) => items.push((*id, item)),
                        MenuCommand::Action(action) => actions.push((*action, item, true)),
                        _ => {}
                    }
                    appended
                }
            };
            if let Err(error) = appended {
                eprintln!("boo-gui: menu {}: {error}", menu.title);
            }
        }
        if let Err(error) = bar.append(&submenu as &dyn IsMenuItem) {
            eprintln!("boo-gui: menu {}: {error}", menu.title);
        }
        match menu.title {
            "Window" => window_menu = Some(submenu),
            "Help" => help_menu = Some(submenu),
            _ => {}
        }
    }

    // Clicks arrive on the main thread; wake egui so an idle window runs them.
    let (sender, events) = channel();
    let ctx = cc.egui_ctx.clone();
    // The handler runs on the main thread while egui waits, so it can
    // only queue and wake; `take` reads the queue in the next frame.
    let sender = std::sync::Mutex::new(sender);
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        if let Ok(sender) = sender.lock() {
            let _ = sender.send(event.id);
        }
        ctx.request_repaint();
    })));

    #[cfg(target_os = "macos")]
    {
        bar.init_for_nsapp();
        if let Some(menu) = &window_menu {
            menu.set_as_windows_menu_for_nsapp();
        }
        if let Some(menu) = &help_menu {
            menu.set_as_help_menu_for_nsapp();
        }
        validate_edit_items();
    }
    // Windows gets no menu strip under the title bar: the menu button in
    // the top bar opens the same menus (`Installed::popup`).
    #[cfg(windows)]
    let _ = (&window_menu, &help_menu);
    Some(Installed {
        _menu: bar,
        commands,
        events,
        items,
        enabled: HashMap::new(),
        actions,
        checks,
        shortcut_items,
        recent: recent.map(|list| (list, None)),
        open_recent: open_recent.map(|list| (list, None)),
        places: (places, None),
    })
}

fn predefined(item: NativeItem) -> PredefinedMenuItem {
    match item {
        NativeItem::About => PredefinedMenuItem::about(
            Some("About Boo"),
            Some(muda::AboutMetadata {
                name: Some("Boo".into()),
                version: Some(option_env!("BOO_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")).into()),
                ..Default::default()
            }),
        ),
        NativeItem::Hide => PredefinedMenuItem::hide(Some("Hide Boo")),
        NativeItem::HideOthers => PredefinedMenuItem::hide_others(None),
        NativeItem::ShowAll => PredefinedMenuItem::show_all(None),
        NativeItem::Undo => PredefinedMenuItem::undo(None),
        NativeItem::Redo => PredefinedMenuItem::redo(None),
        NativeItem::Cut => PredefinedMenuItem::cut(None),
        NativeItem::Copy => PredefinedMenuItem::copy(None),
        NativeItem::Paste => PredefinedMenuItem::paste(None),
        NativeItem::SelectAll => PredefinedMenuItem::select_all(None),
        NativeItem::Minimize => PredefinedMenuItem::minimize(None),
        NativeItem::Zoom => PredefinedMenuItem::maximize(Some("Zoom")),
        NativeItem::Fullscreen => PredefinedMenuItem::fullscreen(None),
        NativeItem::BringAllToFront => PredefinedMenuItem::bring_all_to_front(None),
    }
}

/// Shows `spec` on `item`. On macOS the menu then owns the key; elsewhere
/// winit translates no accelerators, so the label is all it adds and egui
/// keeps handling the key.
pub(in crate::native) fn set_shortcut(item: &MenuItem, spec: &str, app_action: bool) {
    let Some(accel) = super::accelerator(spec, cfg!(target_os = "macos"), app_action) else { return };
    let result = match accel {
        super::Accel::Physical(mods, code) => item.set_accelerator(Some(Accelerator::new(mods, code))),
        super::Accel::Logical(mods, key) => {
            item.set_key_accelerator(Some(KeyAccelerator::new(mods, muda::accelerator::Key::Character(key.into()))))
        }
    };
    if let Err(error) = result {
        eprintln!("boo-gui: shortcut {spec}: {error}");
    }
}

/// Lets AppKit enable the Edit menu's system items (Copy, Paste, ...) only
/// where the first responder answers their selector. muda turns that off for
/// every menu, which leaves Copy and Paste always enabled: their key
/// equivalents then take Cmd+C and Cmd+V before the window sees them, and
/// send `copy:`/`paste:` to an egui view that answers neither. With it on,
/// they stay disabled over the terminal (egui's clipboard path handles the
/// keys) and work in a focused web page.
#[cfg(target_os = "macos")]
fn validate_edit_items() {
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::{msg_send, sel};
    let Some(app_class) = AnyClass::get(c"NSApplication") else { return };
    // SAFETY: plain AppKit calls on the main thread, where the menu bar was
    // just installed; every object is checked for nil before use.
    unsafe {
        let app: *mut AnyObject = msg_send![app_class, sharedApplication];
        let main: *mut AnyObject = if app.is_null() { std::ptr::null_mut() } else { msg_send![app, mainMenu] };
        if main.is_null() {
            return;
        }
        // The menu whose items include `copy:`; muda builds its own NSMenu
        // per parent, so look in the installed bar, not at the Submenu.
        let count: isize = msg_send![main, numberOfItems];
        for index in 0..count {
            let item: *mut AnyObject = msg_send![main, itemAtIndex: index];
            let menu: *mut AnyObject = if item.is_null() { std::ptr::null_mut() } else { msg_send![item, submenu] };
            if menu.is_null() {
                continue;
            }
            let copy: isize =
                msg_send![menu, indexOfItemWithTarget: std::ptr::null_mut::<AnyObject>(), andAction: sel!(copy:)];
            if copy >= 0 {
                let _: () = msg_send![menu, setAutoenablesItems: Bool::YES];
            }
        }
    }
}
