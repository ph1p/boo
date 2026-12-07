//! The native menu bar (macOS, Windows): Boo, File, Edit, View, Workspace,
//! Pane, Window and Help, built with `muda`.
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
//! Copy and egui's copy therefore never both fire.

use boo_core::settings::WorkspacesSlot;

use crate::keys::Action;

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
const NOTHING_CLOSED: &str = "Nothing Recently Closed";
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

/// The menu bar. `mac` adds the macOS-only items (Hide, Show All, Bring All
/// to Front) and puts Settings and Quit in the Boo menu, as macOS apps do.
pub fn menus(mac: bool) -> Vec<Menu> {
    use Entry::{Native, Separator};
    let about = if cfg!(feature = "windows") {
        command("About Boo", MenuCommand::Command(ABOUT), None)
    } else {
        Native(NativeItem::About)
    };
    let settings = command("Settings\u{2026}", MenuCommand::Command(SETTINGS), Some("Primary+Comma"));
    let quit = command(if mac { "Quit Boo" } else { "Exit" }, MenuCommand::Quit, mac.then_some("Primary+Q"));

    let mut app = vec![about];
    if cfg!(feature = "update") {
        app.push(command("Check for Updates\u{2026}", MenuCommand::Command(CHECK_UPDATES), None));
    }
    app.extend([Separator, settings.clone()]);
    if mac {
        app.extend([Separator, action(mac, Action::ToggleSecureKeyboardEntry)]);
    }
    if mac {
        app.extend([Separator, Native(NativeItem::Hide), Native(NativeItem::HideOthers), Native(NativeItem::ShowAll)]);
    }
    app.extend([Separator, quit.clone()]);

    let mut file = vec![
        action(mac, Action::NewTab),
        action(mac, Action::NewBrowserTab),
        action(mac, Action::NewWorkspace),
        action(mac, Action::NewWindow),
        action(mac, Action::OpenFolder),
    ];
    if cfg!(feature = "agents") {
        file.extend([
            Separator,
            command("New Agent Task\u{2026}", MenuCommand::Command(NEW_AGENT_TASK), None),
            command("Review Changes\u{2026}", MenuCommand::Command(REVIEW_CHANGES), None),
        ]);
    }
    file.extend([
        Separator,
        action(mac, Action::CloseTab),
        action(mac, Action::CloseWindow),
        action(mac, Action::UndoClose),
        Entry::RecentlyClosed,
    ]);
    if !mac {
        file.extend([Separator, settings, Separator, quit]);
    }

    let edit = vec![
        Native(NativeItem::Undo),
        Native(NativeItem::Redo),
        Separator,
        Native(NativeItem::Cut),
        Native(NativeItem::Copy),
        Native(NativeItem::Paste),
        Native(NativeItem::SelectAll),
        Separator,
        action(mac, Action::Find),
        // No shortcut: Ctrl+R reaches the shell first.
        command("Search Command History", MenuCommand::Command(HISTORY), None),
    ];

    let mut view = vec![
        action(mac, Action::ToggleSidebar),
        Entry::WorkspacesIn,
        command("Command Palette", MenuCommand::Command(PALETTE), Some("Primary+Shift+P")),
        Separator,
        titled(mac, "Bigger Font", Action::FontBigger),
        titled(mac, "Smaller Font", Action::FontSmaller),
        titled(mac, "Actual Font Size", Action::FontReset),
        Separator,
        action(mac, Action::ToggleFrameHud),
        action(mac, Action::ToggleOrchestrator),
    ];
    if !mac {
        // macOS has its own item in the Window menu.
        view.push(action(mac, Action::ToggleFullScreen));
    }
    if cfg!(feature = "viewer-browser") {
        // The focused browser tab's, enabled only while one has focus. No
        // accelerators: a macOS menu would take Cmd+L and Cmd+R from terminal
        // tabs even with the item disabled. The browser viewer handles the keys.
        view.extend([
            Separator,
            command("Open Location\u{2026}", MenuCommand::Command(BROWSER_COMMANDS[0]), None),
            command("Reload Page", MenuCommand::Command(BROWSER_COMMANDS[1]), None),
            command("Back", MenuCommand::Command(BROWSER_COMMANDS[2]), None),
            command("Forward", MenuCommand::Command(BROWSER_COMMANDS[3]), None),
        ]);
    }

    // New Workspace sits in File too; one item may hold a shortcut.
    let mut workspace = vec![
        unbound(action(mac, Action::NewWorkspace)),
        action(mac, Action::QuickSwitcher),
        // muda has no Tab key: Ctrl+Tab works from the key table only.
        unbound(action(mac, Action::CycleWorkspaces { back: false })),
        unbound(action(mac, Action::CycleWorkspaces { back: true })),
        action(mac, Action::StepWorkspace { back: false }),
        action(mac, Action::StepWorkspace { back: true }),
        action(mac, Action::WorkspaceBack),
        Separator,
        action(mac, Action::MoveWorkspace { down: false }),
        action(mac, Action::MoveWorkspace { down: true }),
        action(mac, Action::SaveAsRecipe),
        action(mac, Action::SaveLayout { global: false }),
        action(mac, Action::SaveLayout { global: true }),
        action(mac, Action::RevertLayout),
        Separator,
    ];
    // Workspace 9 is the last one, whatever the count.
    workspace.extend((1..=9u8).map(|digit| action(mac, Action::SwitchWorkspace(digit))));
    workspace.extend([Separator, action(mac, Action::BookmarkFolder)]);
    workspace.extend((1..=9u8).map(|n| action(mac, Action::JumpToBookmark(n))));

    let mut pane = vec![
        action(mac, Action::SplitRight),
        action(mac, Action::SplitDown),
        action(mac, Action::ClosePane),
        action(mac, Action::ZoomPane),
        action(mac, Action::EqualizeSplits),
        Separator,
        action(mac, Action::FloatPane),
        action(mac, Action::DockPane),
        action(mac, Action::MinimisePane),
        action(mac, Action::RestoreMinimised),
        Separator,
        // No shortcut on the menu: a macOS menu would take Cmd+Arrow from
        // text fields, which move the cursor with it. The key still works.
        unbound(action(mac, Action::Focus(boo_core::PaneDirection::Left))),
        unbound(action(mac, Action::Focus(boo_core::PaneDirection::Right))),
        unbound(action(mac, Action::Focus(boo_core::PaneDirection::Up))),
        unbound(action(mac, Action::Focus(boo_core::PaneDirection::Down))),
        action(mac, Action::CyclePanes { back: false }),
        action(mac, Action::CyclePanes { back: true }),
        action(mac, Action::PickPane),
        action(mac, Action::FocusHistory { back: true }),
        action(mac, Action::FocusHistory { back: false }),
        Separator,
        action(mac, Action::ToggleBroadcast),
        Separator,
        action(mac, Action::ClearScreen),
        action(mac, Action::ClearScrollback),
        action(mac, Action::ScrollToTop),
        action(mac, Action::ScrollToBottom),
        Separator,
        // No shortcut on the menu: Cmd+Shift+Arrow selects text in a text
        // field, and the menu would take it. The key still works.
        unbound(action(mac, Action::JumpToPrompt { back: true })),
        unbound(action(mac, Action::JumpToPrompt { back: false })),
        action(mac, Action::CopyLastOutput),
        action(mac, Action::CopyMode),
        action(mac, Action::QuickSelect),
        Separator,
        action(mac, Action::ToggleRecording),
        action(mac, Action::AddRecordingMarker),
        action(mac, Action::RecordAllPanes),
        action(mac, Action::StopAllRecordings),
        action(mac, Action::ShowRecordingsFolder),
        command("Open Recording\u{2026}", MenuCommand::Command(crate::recording::OPEN_RECORDING), None),
    ];
    // Swift's Terminal menu. Send to Agent's Cmd+Opt+Return comes from the
    // key table: muda has no Return key here.
    let mut send = Vec::new();
    if cfg!(feature = "agents") {
        send.push(command("Send to Agent", MenuCommand::Command(SEND_TO_AGENT), None));
    }
    if cfg!(feature = "notes") {
        send.push(command("Append Selection to Note", MenuCommand::Command(APPEND_TO_NOTE), None));
    }
    if !send.is_empty() {
        pane.push(Separator);
        pane.extend(send);
    }
    pane.extend([
        Separator,
        command("Start/Stop Remote Control Server", MenuCommand::Command(crate::remote_control::TOGGLE), None),
        command("Copy Remote Control URL", MenuCommand::Command(crate::remote_control::COPY_URL), None),
    ]);

    let mut window = Vec::new();
    if mac {
        window.extend([
            Native(NativeItem::Minimize),
            Native(NativeItem::Zoom),
            Native(NativeItem::Fullscreen),
            Separator,
        ]);
    }
    window.extend([action(mac, Action::NextTab), action(mac, Action::PreviousTab)]);
    window.extend((1..=9u8).map(|n| action(mac, Action::SelectTab(n))));
    window.extend([
        Separator,
        action(mac, Action::CycleWindows { back: false }),
        action(mac, Action::CycleWindows { back: true }),
        action(mac, Action::MoveWorkspaceToNewWindow),
        action(mac, Action::MergeAllWindows),
        Separator,
        action(mac, Action::DetachPane),
        action(mac, Action::AttachPane),
        action(mac, Action::ToggleQuickTerminal),
    ]);
    if mac {
        window.extend([Separator, Native(NativeItem::BringAllToFront)]);
    }

    // The welcome tour (`chrome::onboarding`) replays the first-launch tour.
    let mut help = vec![titled(mac, "Show Welcome Tour", Action::Welcome { splash: false })];
    help.push(action(mac, Action::ToggleCheatsheet));
    help.push(command("Boo Documentation", MenuCommand::OpenUrl(DOCS_URL), None));

    vec![
        Menu { title: "Boo", entries: if mac { app } else { Vec::new() } },
        Menu { title: "File", entries: file },
        Menu { title: "Edit", entries: edit },
        Menu { title: "View", entries: view },
        Menu { title: "Workspace", entries: workspace },
        Menu { title: "Pane", entries: pane },
        Menu { title: "Window", entries: window },
        Menu { title: "Help", entries: help },
    ]
    .into_iter()
    .filter(|menu| !menu.entries.is_empty())
    .collect()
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
    /// Builds the menu bar and attaches it to the app (macOS) or the main
    /// window (Windows). Call once the event loop runs: from the eframe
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

    /// Re-reads the shortcuts of the app action items from the keymap, after
    /// the settings changed them.
    pub fn refresh_shortcuts(&mut self) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &self.native {
            native.refresh_shortcuts();
        }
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

#[cfg(any(target_os = "macos", windows))]
pub(in crate::native) mod native {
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
        /// View > Workspaces In, one item per place, and the place checked now.
        places: (Vec<(WorkspacesSlot, CheckMenuItem)>, Option<WorkspacesSlot>),
    }

    impl Installed {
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
                    Entry::Item { title, command: MenuCommand::Action(action), .. }
                        if super::CHECKED.contains(action) =>
                    {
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
        }
        #[cfg(windows)]
        {
            let _ = (&window_menu, &help_menu);
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let Ok(handle) = cc.window_handle() else { return None };
            let RawWindowHandle::Win32(win32) = handle.as_raw() else { return None };
            // SAFETY: the handle is eframe's live main window, on its thread.
            if let Err(error) = unsafe { bar.init_for_hwnd(win32.hwnd.get()) } {
                eprintln!("boo-gui: menu bar: {error}");
                return None;
            }
        }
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
            places: (places, None),
        })
    }

    fn predefined(item: NativeItem) -> PredefinedMenuItem {
        match item {
            NativeItem::About => PredefinedMenuItem::about(
                Some("About Boo"),
                Some(muda::AboutMetadata {
                    name: Some("Boo".into()),
                    version: Some(env!("CARGO_PKG_VERSION").into()),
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

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Key;

    fn items(menus: &[Menu]) -> Vec<(&str, &MenuCommand, Option<&str>)> {
        menus
            .iter()
            .flat_map(|menu| &menu.entries)
            .filter_map(|entry| match entry {
                Entry::Item { title, command, shortcut } => Some((title.as_str(), command, shortcut.as_deref())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn checked_toggles_are_in_the_menus_without_a_shortcut() {
        // Secure Keyboard Entry exists on macOS only.
        let menus = menus(true);
        for action in CHECKED {
            let found: Vec<_> =
                items(&menus).into_iter().filter(|(_, command, _)| **command == MenuCommand::Action(action)).collect();
            assert!(!found.is_empty(), "{action:?} has no menu item");
            // The check item drops shortcuts, so none may be listed.
            assert!(found.iter().all(|(_, _, shortcut)| shortcut.is_none()), "{action:?} lists a shortcut");
        }
    }

    #[test]
    fn every_item_has_a_title_and_a_parsing_shortcut() {
        for mac in [true, false] {
            for (title, _, shortcut) in items(&menus(mac)) {
                assert!(!title.is_empty());
                if let Some(spec) = shortcut {
                    assert!(boo_plugin::Shortcut::parse(spec).is_some(), "{spec}");
                }
            }
        }
    }

    /// One key, one item: a shortcut held twice would fire the first only.
    #[test]
    fn shortcuts_are_unique() {
        for mac in [true, false] {
            let menus = menus(mac);
            let mut specs: Vec<&str> = items(&menus).into_iter().filter_map(|(_, _, s)| s).collect();
            let all = specs.len();
            specs.sort_unstable();
            specs.dedup();
            assert_eq!(specs.len(), all);
        }
    }

    /// The menu takes the key on macOS, so its shortcut must be the one
    /// `keys.rs` runs the same action for.
    #[test]
    // The shortcut specs are chosen per platform at compile time, and this
    // resolves them as macOS keys: only meaningful on a macOS build.
    #[cfg(target_os = "macos")]
    fn action_shortcuts_match_the_key_table() {
        for (_, command, shortcut) in items(&menus(true)) {
            let (MenuCommand::Action(action), Some(spec)) = (command, shortcut) else { continue };
            let s = boo_plugin::Shortcut::parse(spec).unwrap();
            // A Ctrl shortcut (Jump to Bookmark) holds Ctrl, not Cmd.
            let mods = eframe::egui::Modifiers {
                shift: s.shift,
                alt: s.alt,
                ctrl: s.ctrl,
                mac_cmd: s.primary,
                command: s.primary,
            };
            let physical = Some(s.key);
            let key = if s.key == Key::Plus { Key::Equals } else { s.key };
            let pressed = crate::chrome::input::resolve_key(key, physical, mods, true);
            assert_eq!(pressed, Some(*action), "{spec}");
        }
    }

    /// QWERTZ moves `[ ] \` ; '` and friends; no menu shortcut may need them.
    #[test]
    fn shortcuts_avoid_keys_qwertz_moves() {
        let moved = [
            Key::OpenBracket,
            Key::CloseBracket,
            Key::Backslash,
            Key::Semicolon,
            Key::Quote,
            Key::Backtick,
            Key::Slash,
            Key::Equals,
        ];
        for (_, _, shortcut) in items(&menus(true)) {
            let Some(spec) = shortcut else { continue };
            let key = boo_plugin::Shortcut::parse(spec).unwrap().key;
            assert!(!moved.contains(&key), "{spec}");
        }
    }

    #[test]
    fn mac_menus_put_settings_and_quit_in_the_app_menu() {
        let mac = menus(true);
        assert_eq!(mac.first().map(|m| m.title), Some("Boo"));
        assert!(mac[0].entries.iter().any(|e| matches!(e, Entry::Item { command: MenuCommand::Quit, .. })));
        let other = menus(false);
        assert_eq!(other.first().map(|m| m.title), Some("File"));
        assert!(!other.iter().flat_map(|m| &m.entries).any(|e| matches!(e, Entry::Native(NativeItem::Hide))));
    }

    #[test]
    fn edit_uses_the_system_clipboard_items() {
        let edit = menus(true).into_iter().find(|m| m.title == "Edit").unwrap();
        for item in [
            NativeItem::Undo,
            NativeItem::Redo,
            NativeItem::Cut,
            NativeItem::Copy,
            NativeItem::Paste,
            NativeItem::SelectAll,
        ] {
            assert!(edit.entries.contains(&Entry::Native(item)), "{item:?}");
        }
        // No custom item holds the clipboard keys, so egui keeps them.
        for (_, _, shortcut) in items(&menus(true)) {
            assert!(!matches!(shortcut, Some("Primary+C" | "Primary+V" | "Primary+X" | "Primary+A" | "Primary+Z")));
        }
    }

    /// A macOS menu takes its keys from text fields too: leave them the ones
    /// a field edits with.
    #[test]
    fn shortcuts_leave_text_field_keys_alone() {
        let field =
            [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown, Key::A, Key::C, Key::V, Key::X, Key::Z];
        for (_, _, shortcut) in items(&menus(true)) {
            let Some(spec) = shortcut else { continue };
            let s = boo_plugin::Shortcut::parse(spec).unwrap();
            assert!(!(s.primary && !s.shift && !s.alt && !s.ctrl && field.contains(&s.key)), "{spec}");
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn every_shortcut_has_an_accelerator() {
        use muda::accelerator::{Code, Modifiers};
        for mac in [true, false] {
            for (_, command, shortcut) in items(&menus(mac)) {
                let Some(spec) = shortcut else { continue };
                assert!(accelerator(spec, mac, matches!(command, MenuCommand::Action(_))).is_some(), "{spec}");
            }
        }
        assert_eq!(accelerator("Primary+T", true, true), Some(Accel::Physical(Modifiers::META, Code::KeyT)));
        assert_eq!(
            accelerator("Primary+T", false, true),
            Some(Accel::Physical(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyT))
        );
        assert_eq!(accelerator("Ctrl+3", false, true), Some(Accel::Physical(Modifiers::CONTROL, Code::Digit3)));
        assert_eq!(accelerator("Primary+Plus", true, true), Some(Accel::Logical(Modifiers::META, "+")));
    }

    #[test]
    fn view_offers_every_workspace_place() {
        for mac in [true, false] {
            let view = menus(mac).into_iter().find(|m| m.title == "View").unwrap();
            assert!(view.entries.contains(&Entry::WorkspacesIn));
        }
        let places: Vec<_> = WORKSPACE_PLACES.iter().map(|(_, slot)| *slot).collect();
        assert_eq!(places.len(), WorkspacesSlot::ALL.len());
        assert!(WorkspacesSlot::ALL.iter().all(|slot| places.contains(slot)));
    }

    #[test]
    fn recently_closed_rows_show_kind_name_and_age() {
        use boo_core::closed::ClosedKind;
        assert_eq!(recently_closed_label(ClosedKind::Workspace, "api", 100, 100), "\u{25A6} api \u{00B7} just now");
        let tab = recently_closed_label(ClosedKind::Tab(boo_core::content::ContentType::Terminal), "zsh", 0, 600);
        assert_eq!(tab, "\u{276F} zsh \u{00B7} 10 min ago");
        let file = menus(true).into_iter().find(|menu| menu.title == "File").unwrap();
        let undo = file
            .entries
            .iter()
            .position(|e| matches!(e, Entry::Item { command: MenuCommand::Action(Action::UndoClose), .. }));
        assert_eq!(file.entries.get(undo.unwrap() + 1), Some(&Entry::RecentlyClosed));
    }
}
