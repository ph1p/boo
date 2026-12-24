use super::*;

pub(super) const GENERAL: &[Group] = &[
    Group {
        title: "New Workspaces",
        fields: &[
            folder("defaultFolder", "Default folder", "Home folder").help("Where new workspaces open."),
            str_choice(
                "defaultTabType",
                "First tab",
                "terminal",
                &[
                    ("terminal", "Terminal"),
                    ("browser", "Browser"),
                    ("editor", "Editor"),
                    ("imageViewer", "Image"),
                    ("pdfViewer", "PDF"),
                    ("markdownPreview", "Markdown"),
                    ("castPlayer", "Recording"),
                    ("videoPlayer", "Video"),
                ],
            ),
            text("defaultMainPage", "First tab address", "", "URL or path")
                .help("The URL or file path the first tab opens, for browser and file tabs."),
        ],
    },
    Group {
        title: "File Tree",
        fields: &[text("fileEditorCommand", "File tree editor command", "", "e.g. nvim")
            .help("The command the file tree runs to edit a file in a terminal. Empty uses $EDITOR.")],
    },
    Group {
        title: "Sync",
        fields: &[folder("syncFolder", "Settings sync folder", "Off")
            .help("Boo mirrors your settings and themes to this folder (iCloud Drive, Dropbox...). Empty is off.")],
    },
    Group {
        title: "Privacy",
        fields: &[
            b("secureKeyboardEntry", "Secure Keyboard Entry", false)
                .help("Stops other apps from reading what you type in Boo, for passwords."),
            b("confirmMultilinePaste", "Ask before a paste runs", true)
                .help("Asks when the text has line breaks and the program would run them as Return."),
            b("redactSecrets", "Hide secrets Boo passes on", true)
                .help("Masks keys and tokens in recordings, in Remote Control and in text sent to an agent."),
        ],
    },
    Group {
        title: "Closing",
        fields: &[
            int_choice(
                "undoCloseSeconds",
                "Undo close",
                10,
                &[(0, "Off"), (5, "5 s"), (10, "10 s"), (20, "20 s"), (30, "30 s"), (60, "60 s")],
            ),
            int_choice(
                "keepClosedMinutes",
                "Keep closed items for",
                10,
                &[(1, "1 min"), (5, "5 min"), (10, "10 min"), (30, "30 min"), (60, "60 min"), (0, "Until quit")],
            )
            .help("How long File > Recently Closed lists a closed tab or workspace."),
        ],
    },
    Group {
        title: "Advanced",
        fields: &[
            b("autoDetectContentType", "Open files in their viewer", true)
                .help("Images, PDFs, Markdown and recordings a command opens show in a viewer tab."),
            Field::app(
                "remoteControlPort",
                "Remote control port",
                Kind::Int { default: 8899, min: 1024, max: 65535, positive: true },
            )
            .help("The local port the boo CLI and remote clients connect to.")
            .restart(),
        ],
    },
];

pub(super) const DEVELOPER: &[Group] = &[Group {
    title: "Logging",
    fields: &[b("debugLogging", "Debug logging", false)
        .help("Writes ~/.boo/logs/boo.log: startup timings, terminal starts and errors. Rolls over at 5 MB.")],
}];

pub(super) const NOTIFICATIONS: &[Group] = &[
    Group {
        title: "Activity",
        fields: &[
            b("activityNotificationsEnabled", "Command notifications", true),
            b("portNotificationsEnabled", "New port notifications", true),
            int_choice(
                "notifyMinCommandSeconds",
                "Minimum command duration",
                10,
                &[(0, "Any"), (5, "5 s"), (10, "10 s"), (30, "30 s"), (60, "1 min")],
            ),
            b("notificationGroupBursts", "Group bursts", true),
            int_choice(
                "notificationExpiryMinutes",
                "Remove after",
                15,
                &[(0, "Never"), (5, "5 min"), (15, "15 min"), (60, "1 hour")],
            ),
            b("errorAgentButtonEnabled", "Offer an agent when a command fails", true),
        ],
    },
    Group {
        title: "Agents",
        fields: &[
            b("notifyAgentNeedsInput", "Agent needs input", true),
            b("notifyAgentDone", "Agent finished", true),
            b("notifyAgentError", "Agent failed", true),
        ],
    },
    Group {
        title: "Delivery",
        fields: &[
            b("notifySound", "Play a sound", true),
            b("notifyDockBadge", "Badge the Dock icon", true),
            b("notifyOnlyWhenAway", "Only when Boo is in the background", false),
        ],
    },
];

pub(super) const SHORTCUTS: &[Group] = &[
    Group { title: "Leader", fields: &[b("tmuxLeaderPreset", "tmux-style leader key", false)] },
    Group {
        title: "Number Keys",
        fields: &[
            str_choice(
                "digitKeysSelect",
                "\u{2318}1\u{2013}9 selects",
                "auto",
                &[("auto", "Automatic"), ("workspace", "Workspaces"), ("tab", "Tabs")],
            )
            .help(
                "Automatic: tabs while the pane has several, or the pointer is on a tab bar; workspaces on the strip or sidebar. \u{21e7}\u{2318}1\u{2013}9 reaches the other one, \u{2325}\u{2318}1\u{2013}9 always selects tabs.",
            ),
            b("bookmarkDigitShortcuts", "\u{2303}1\u{2013}9 jumps to bookmarks", true),
        ],
    },
    Group {
        title: "Quick Terminal",
        fields: &[
            b("quickTerminalEnabled", "Global hotkey", true),
            hotkey("quickTerminalHotkey", "Shortcut", "opt+space", "opt+space"),
            size("quickTerminalHeight", "Height", 0.4, 0.2, 0.9)
                .unit("%")
                .slider()
                .help("How much of the screen's height the quick terminal covers."),
            b("quickTerminalHideOnResign", "Hide when it loses focus", true),
        ],
    },
];

pub(super) const STATUS_BAR: &[Group] = &[Group {
    title: "Appearance",
    fields: &[
        Field::plugin(GIT_PANEL, "showBranch", "Git branch", Kind::Bool(true)),
        int_choice(
            "statusBarClockFormat",
            "Clock format",
            0,
            &[(0, "14:05"), (1, "14:05:09"), (2, "2:05 PM"), (3, "Mon 4 14:05")],
        ),
        int_choice("statusBarPathStyle", "Path style", 0, &[(0, "~/d/project"), (1, "project"), (2, "Compact")]),
        Field::app(
            "statusBarBranchMaxLength",
            "Branch name length",
            Kind::Int { default: 20, min: 4, max: 80, positive: true },
        )
        .unit("characters")
        .help("Longer branch names are cut off with an ellipsis."),
        b("statusBarSeparators", "Separators", true),
    ],
}];
