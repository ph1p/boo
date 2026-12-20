//! The native menus (the macOS menu bar, the Windows menu button): Boo,
//! File, Edit, View, Workspace, Pane, Window and Help, built with `muda`.
//!
//! The layout is plain data ([`menus`]) so it is tested on every platform;
//! [`MenuBar::install`] turns it into native menus where there are any. Linux
//! has none: muda needs GTK there, which this app does not otherwise use.
//!
//! Custom items carry the same shortcuts as `keys.rs` (taken from
//! `app_commands`), all letters, digits, arrows, page keys, `,`, `+`, `-` and
//! `0`, which sit where the label says on QWERTY and QWERTZ alike. A macOS key
//! equivalent takes the key before the window sees it, so a shortcut never
//! runs twice: once from the menu and once from egui.
//!
//! Edit uses the system items (undo, redo, cut, copy, paste, select all): they
//! reach native text fields. The egui window's view answers none of their
//! selectors, so AppKit leaves them disabled there and passes Cmd+C/X/V/A/Z on
//! to the window, where egui's own clipboard path handles them. The menu's
//! Copy and egui's copy therefore never both fire. This needs AppKit's item
//! validation, which muda turns off and `native::validate_edit_items` turns
//! back on for Edit.

use boo_core::settings::WorkspacesSlot;

use crate::keys::Action;

#[cfg(any(target_os = "macos", windows))]
pub(in crate::native) mod native;
mod table;
#[cfg(test)]
mod tests;

pub use table::menus;

/// What a custom menu item does when chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    /// Run an app action, as its shortcut would.
    Action(Action),
    /// Run a plugin or app command by id (Settings, About, the welcome window).
    Command(&'static str),
    /// Open the documentation in the browser.
    OpenUrl(&'static str),
    /// Reopen the Recently Closed item at this place (0 the newest).
    ReopenClosed(usize),
    /// Open the Open Recent workspace at this place (0 the newest).
    OpenRecent(usize),
    /// Empty Open Recent.
    ClearRecent,
    /// Move the workspace list: title bar, sidebar or rail.
    WorkspacesIn(WorkspacesSlot),
    /// Quit Boo, saving the session like closing the window does.
    Quit,
}

/// A menu item the OS implements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeItem {
    About,
    Hide,
    HideOthers,
    ShowAll,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Minimize,
    Zoom,
    Fullscreen,
    BringAllToFront,
}

/// One entry of a menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Item {
        title: String,
        command: MenuCommand,
        /// A [`boo_plugin::Shortcut`] spec.
        shortcut: Option<String>,
    },
    Native(NativeItem),
    Separator,
    /// The Recently Closed submenu, filled at run time through
    /// [`MenuBar::set_recently_closed`].
    RecentlyClosed,
    /// The Open Recent submenu, filled at run time through
    /// [`MenuBar::set_open_recent`].
    OpenRecent,
    /// View > Workspaces In: one checkmarked item per place, kept in step
    /// through [`MenuBar::set_workspaces_slot`].
    WorkspacesIn,
}

/// One top-level menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    pub title: &'static str,
    pub entries: Vec<Entry>,
}

/// The settings window (`plugins/windows`), opened by its window command.
pub const SETTINGS: &str = "window.settings";
/// The about window (`plugins/windows`).
pub const ABOUT: &str = "window.about";
/// The command palette (`plugins/windows`).
pub const PALETTE: &str = "window.palette";
/// The command history search (`plugins/windows`).
pub const HISTORY: &str = "window.history";
/// Check for Updates (`plugins/updater`).
pub const CHECK_UPDATES: &str = "updater.check";
/// The browser tab's commands: enabled only while a browser tab has focus.
pub const BROWSER_COMMANDS: [&str; 4] = ["browser.open_location", "browser.reload", "browser.back", "browser.forward"];
/// The File and Pane menu items of the agents and notes plugins.
const NEW_AGENT_TASK: &str = "window.agents.newTask";
const REVIEW_CHANGES: &str = "agents.reviewChanges";
const SEND_TO_AGENT: &str = "agents.sendToAgent";
const APPEND_TO_NOTE: &str = "notes.appendSelection";
/// The File submenu that lists recently closed tabs, panes and workspaces.
pub const RECENTLY_CLOSED: &str = "Recently Closed";
/// Its placeholder while nothing is listed.
#[cfg(any(target_os = "macos", windows))]
const NOTHING_CLOSED: &str = "Nothing Recently Closed";
/// The File submenu that lists the workspaces closed last, to open again.
pub const OPEN_RECENT: &str = "Open Recent";
/// Its last item, which empties it.
#[cfg(any(target_os = "macos", windows))]
const CLEAR_RECENT: &str = "Clear Recently Opened";
/// Actions whose menu item is a toggle with a checkmark.
pub const CHECKED: [Action; 1] = [Action::ToggleSecureKeyboardEntry];
/// The View submenu that moves the workspace list, and its places.
pub const WORKSPACES_IN: &str = "Workspaces In";
pub const WORKSPACE_PLACES: [(&str, WorkspacesSlot); 2] =
    [("Title Bar", WorkspacesSlot::Titlebar), ("Sidebar", WorkspacesSlot::Sidebar)];
/// Boo's documentation.
pub const DOCS_URL: &str = "https://ph1p.github.io/boo/";

/// Whether a native menu accelerator can hold `spec`: muda has no mapping for
/// the brackets, Tab, Enter, Home/End or the F keys, so those chords work from
/// the keymap alone and the menu shows none.
fn holdable(spec: &str) -> bool {
    use eframe::egui::Key;
    boo_plugin::Shortcut::parse(spec).is_some_and(|s| {
        matches!(
            s.key,
            Key::Num0
                | Key::Num1
                | Key::Num2
                | Key::Num3
                | Key::Num4
                | Key::Num5
                | Key::Num6
                | Key::Num7
                | Key::Num8
                | Key::Num9
                | Key::ArrowLeft
                | Key::ArrowRight
                | Key::ArrowUp
                | Key::ArrowDown
                | Key::PageUp
                | Key::PageDown
                | Key::Comma
                | Key::Space
                | Key::Plus
                | Key::Minus
                | Key::Equals
        ) || s.key.name().len() == 1 && s.key.name().chars().all(|c| c.is_ascii_uppercase())
    })
}

/// An app action under its command title and its keymap shortcut for the
/// platform: the first of its chords the menu can hold. With smart number
/// keys a tab or workspace digit holds only its Alt chord (the HUD digits):
/// a menu key equivalent comes before the app, and Cmd+1..9 must reach it to
/// pick their level.
fn action(mac: bool, action: Action) -> Entry {
    let title = crate::app_commands::title(action).unwrap_or("");
    let keymap = crate::keymap::keymap_for(mac);
    let smart = keymap.smart_digits() && matches!(action, Action::SwitchWorkspace(_) | Action::SelectTab(_));
    let shortcut = keymap
        .specs_of(action)
        .into_iter()
        .find(|spec| holdable(spec) && (!smart || spec.contains("Alt")))
        .map(str::to_string);
    Entry::Item { title: title.to_string(), command: MenuCommand::Action(action), shortcut }
}

/// An app action under its own title.
fn titled(mac: bool, title: &str, a: Action) -> Entry {
    match action(mac, a) {
        Entry::Item { command, shortcut, .. } => Entry::Item { title: title.to_string(), command, shortcut },
        entry => entry,
    }
}

/// `entry` without its shortcut: the key keeps working, the menu shows none.
fn unbound(entry: Entry) -> Entry {
    match entry {
        Entry::Item { title, command, .. } => Entry::Item { title, command, shortcut: None },
        entry => entry,
    }
}

/// An Open Recent menu item: the workspace name and its folder, as
/// "boo \u{2014} ~/dev/boo". A name that is the folder's own shows the
/// folder alone.
pub fn open_recent_label(name: &str, folder: &str) -> String {
    if boo_core::path::last_path_component(folder) == name {
        folder.to_string()
    } else {
        format!("{name} \u{2014} {folder}")
    }
}

/// A Recently Closed menu item: an icon for its kind, its name and how
/// long ago it closed, as "▦ boo · 4 min ago".
pub fn recently_closed_label(kind: boo_core::closed::ClosedKind, name: &str, closed_at: u64, now: u64) -> String {
    use boo_core::closed::ClosedKind;
    use boo_core::content::ContentType;
    let icon = match kind {
        ClosedKind::Workspace => "\u{25A6}",
        ClosedKind::Pane(_) => "\u{25EB}",
        ClosedKind::Tab(ContentType::Terminal) => "\u{276F}",
        ClosedKind::Tab(ContentType::Browser) => "\u{25CE}",
        ClosedKind::Tab(_) => "\u{25A4}",
    };
    format!("{icon} {name} \u{00B7} {}", boo_core::closed::age_label(closed_at, now))
}

fn command(title: &str, command: MenuCommand, shortcut: Option<&str>) -> Entry {
    Entry::Item { title: title.to_string(), command, shortcut: shortcut.map(str::to_string) }
}
/// The installed menu bar and the commands chosen since the last frame.
#[derive(Default)]
pub struct MenuBar {
    #[cfg(any(target_os = "macos", windows))]
    native: Option<native::Installed>,
    /// Ids of chosen items that are not menu bar commands: context menu
    /// items, for [`super::context_menu::ContextMenus`].
    others: Vec<String>,
}

impl MenuBar {
    /// Builds the menu bar and attaches it to the app (macOS). Windows shows
    /// no bar: [`MenuBar::popup`] opens the menus from the menu button. Call once the event loop runs: from the eframe
    /// creation context. Elsewhere this is an empty bar.
    pub fn install(cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(any(target_os = "macos", windows))]
        {
            MenuBar { native: native::install(cc), others: Vec::new() }
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = cc;
            MenuBar::default()
        }
    }

    /// The commands chosen since the last call. Other chosen ids wait for
    /// [`MenuBar::take_others`].
    pub fn take(&mut self) -> Vec<MenuCommand> {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &self.native {
            let (commands, others) = native.take();
            self.others.extend(others);
            return commands;
        }
        Vec::new()
    }

    /// Ids of chosen items that belong to no menu bar command: native
    /// context menu items.
    pub fn take_others(&mut self) -> Vec<String> {
        std::mem::take(&mut self.others)
    }

    /// Whether native menus work here: their clicks reach the app only
    /// through the handler the menu bar installs.
    /// Enables the browser tab's items when `on`. Cheap to call each frame:
    /// it touches the menu only when the state changes.
    pub fn set_browser_items(&mut self, on: bool) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &mut self.native {
            native.set_enabled(&BROWSER_COMMANDS, on);
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = on;
    }

    /// Shows a checkmark on the items that run `action` while `on` (only
    /// for [`CHECKED`] actions). Cheap each frame: only changes touch the menu.
    pub fn set_action_checked(&mut self, action: Action, on: bool) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &mut self.native {
            native.set_action_checked(action, on);
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = (action, on);
    }

    /// Enables the items that run each action of `actions` whose flag is
    /// set, and disables the rest. Cheap each frame: only changes touch the menu.
    pub fn set_actions_enabled(&mut self, actions: &[(Action, bool)]) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &mut self.native {
            for &(action, on) in actions {
                native.set_action_enabled(action, on);
            }
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = actions;
    }

    /// Checks the View > Workspaces In item of `slot`. Cheap each frame:
    /// only changes touch the menu.
    pub fn set_workspaces_slot(&mut self, slot: WorkspacesSlot) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &mut self.native {
            native.set_workspaces_slot(slot);
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = slot;
    }

    /// Lists `rows` (labels, newest first) in File > Recently Closed. Cheap
    /// each frame: only changes touch the menu.
    pub fn set_recently_closed(&mut self, rows: &[String]) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &mut self.native {
            native.set_recently_closed(rows);
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = rows;
    }

    /// Lists `rows` (labels, newest first) in File > Open Recent. Cheap each
    /// frame: only changes touch the menu.
    pub fn set_open_recent(&mut self, rows: &[String]) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &mut self.native {
            native.set_open_recent(rows);
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = rows;
    }

    /// Re-reads the shortcuts of the app action items from the keymap, after
    /// the settings changed them.
    pub fn refresh_shortcuts(&mut self) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &self.native {
            native.refresh_shortcuts();
        }
    }

    /// Opens the menus under the menu button at `at` (points from the top-left
    /// of the active window), on Windows. Returns once the menu closed.
    #[cfg(windows)]
    pub fn popup(&self, ctx: &eframe::egui::Context, at: eframe::egui::Pos2) {
        let Some(native) = &self.native else { return };
        let Some(window) = super::os_window::OsWindow::key() else { return };
        let at = at * ctx.zoom_factor();
        native.popup(&window, (f64::from(at.x), f64::from(at.y)));
    }

    pub fn native(&self) -> bool {
        #[cfg(any(target_os = "macos", windows))]
        {
            self.native.is_some()
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            false
        }
    }
}

/// A native accelerator for a shortcut spec.
#[cfg(any(target_os = "macos", windows))]
#[derive(Debug, PartialEq, Eq)]
enum Accel {
    /// A key by its US position.
    Physical(muda::accelerator::Modifiers, muda::accelerator::Code),
    /// A key by the character it types (`+`, which QWERTZ has unshifted).
    Logical(muda::accelerator::Modifiers, &'static str),
}

/// The accelerator for `spec`. Primary is Cmd on macOS; elsewhere app actions
/// take Ctrl+Shift (`keys::shortcut`); specs that name Ctrl (the workspace digits) keep plain Ctrl.
#[cfg(any(target_os = "macos", windows))]
fn accelerator(spec: &str, mac: bool, app_action: bool) -> Option<Accel> {
    use eframe::egui::Key;
    use muda::accelerator::{Code, Modifiers};
    let shortcut = boo_plugin::Shortcut::parse(spec)?;
    let mut mods = Modifiers::empty();
    if shortcut.primary {
        mods |= if mac { Modifiers::META } else { Modifiers::CONTROL };
        if !mac && app_action {
            mods |= Modifiers::SHIFT;
        }
    }
    if shortcut.shift {
        mods |= Modifiers::SHIFT;
    }
    if shortcut.alt {
        mods |= Modifiers::ALT;
    }
    if shortcut.ctrl {
        mods |= Modifiers::CONTROL;
    }
    let code = match shortcut.key {
        // Cmd+`+` by character: QWERTZ types it unshifted, US with Shift+`=`
        // (which egui's font shortcut still takes when the menu does not).
        Key::Plus if mac => return Some(Accel::Logical(mods, "+")),
        Key::Plus | Key::Equals => Code::Equal,
        Key::Minus => Code::Minus,
        Key::Comma => Code::Comma,
        Key::Space => Code::Space,
        Key::ArrowLeft => Code::ArrowLeft,
        Key::ArrowRight => Code::ArrowRight,
        Key::ArrowUp => Code::ArrowUp,
        Key::ArrowDown => Code::ArrowDown,
        Key::PageUp => Code::PageUp,
        Key::PageDown => Code::PageDown,
        Key::Num0 => Code::Digit0,
        Key::Num1 => Code::Digit1,
        Key::Num2 => Code::Digit2,
        Key::Num3 => Code::Digit3,
        Key::Num4 => Code::Digit4,
        Key::Num5 => Code::Digit5,
        Key::Num6 => Code::Digit6,
        Key::Num7 => Code::Digit7,
        Key::Num8 => Code::Digit8,
        Key::Num9 => Code::Digit9,
        key => letter(key)?,
    };
    Some(Accel::Physical(mods, code))
}

#[cfg(any(target_os = "macos", windows))]
fn letter(key: eframe::egui::Key) -> Option<muda::accelerator::Code> {
    use eframe::egui::Key;
    use muda::accelerator::Code;
    Some(match key {
        Key::A => Code::KeyA,
        Key::B => Code::KeyB,
        Key::C => Code::KeyC,
        Key::D => Code::KeyD,
        Key::E => Code::KeyE,
        Key::F => Code::KeyF,
        Key::G => Code::KeyG,
        Key::H => Code::KeyH,
        Key::I => Code::KeyI,
        Key::J => Code::KeyJ,
        Key::K => Code::KeyK,
        Key::L => Code::KeyL,
        Key::M => Code::KeyM,
        Key::N => Code::KeyN,
        Key::O => Code::KeyO,
        Key::P => Code::KeyP,
        Key::Q => Code::KeyQ,
        Key::R => Code::KeyR,
        Key::S => Code::KeyS,
        Key::T => Code::KeyT,
        Key::U => Code::KeyU,
        Key::V => Code::KeyV,
        Key::W => Code::KeyW,
        Key::X => Code::KeyX,
        Key::Y => Code::KeyY,
        Key::Z => Code::KeyZ,
        _ => return None,
    })
}
