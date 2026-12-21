use super::*;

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

    let mut app = vec![about.clone()];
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
        Entry::OpenRecent,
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
        action(mac, Action::ComposeScript),
        // No menu shortcut: plain Ctrl+R opens it only at a shell prompt
        // (`BooApp::history_search_key`); elsewhere the program gets the key.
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
    // The Terminal menu. Send to Agent's Cmd+Opt+Return comes from the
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
    // Without a Boo menu, its first two items end the Help menu.
    if !mac {
        help.push(Separator);
        if cfg!(feature = "update") {
            help.push(command("Check for Updates\u{2026}", MenuCommand::Command(CHECK_UPDATES), None));
        }
        help.push(about);
    }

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
