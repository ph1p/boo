use super::*;

pub(super) const TERMINAL: &[Group] = &[
    Group {
        title: "Look",
        fields: &[
            int_choice(
                "cursorStyle",
                "Terminal cursor",
                0,
                &[(0, "Block"), (1, "Beam"), (2, "Underline"), (3, "Outline")],
            ),
            b("cursorBlink", "Blinking terminal cursor", true),
            b("commandHeader", "Keep the command visible while scrolling", true)
                .help("While you read back through a long output, the command that printed it stays at the top. Click it to go to its start."),
            file("terminalShader", "Shader", "None").help("A shader file applied to the terminal. Empty is none."),
        ],
    },
    Group {
        title: "Sessions",
        fields: &[
            int_choice(
                "newTabCwdMode",
                "New tabs and panes open in",
                1,
                &[(1, "Workspace folder"), (0, "Current tab's folder")],
            )
            .help("The workspace folder is set in Edit Workspace. A workspace can override this."),
            b("restoreScrollback", "Restore scrollback", true),
            // Unix only: the background server listens on a unix socket.
            #[cfg(unix)]
            b("persistentTerminals", "Keep terminals running in the background", cfg!(unix))
                .help("Terminals survive closing the window. Applies after a restart.")
                .restart(),
            #[cfg(unix)]
            str_choice(
                "programResume",
                "Resume programs after a restart",
                "ask",
                &[("always", "Always"), ("ask", "Ask"), ("off", "Off")],
            )
            .help("Programs that support OSC 7577 start again in their terminal."),
        ],
    },
    Group {
        title: "tmux",
        fields: &[
            b("tmuxIntegration", "Native tmux windows", true),
            str_choice(
                "tmuxMode",
                "Typing `tmux` opens it as tabs and splits",
                "ask",
                &[("always", "Always"), ("ask", "Ask"), ("never", "Never")],
            ),
            int_choice(
                "tmuxHistoryLines",
                "Scrollback on attach",
                1000,
                &[(0, "None"), (500, "500"), (1000, "1000"), (2000, "2000"), (5000, "5000"), (10000, "10000")],
            )
            .help("Lines of each pane's history Boo copies from tmux when it opens."),
            int_choice(
                "tmuxAttachWindowLimit",
                "Ask which windows to open",
                10,
                &[(0, "Never"), (5, "Over 5"), (10, "Over 10"), (20, "Over 20"), (50, "Over 50")],
            ),
            b("tmuxExternalWindowsInBackground", "Open other clients' windows in the background", true),
            int_choice(
                "tmuxPauseAfterSeconds",
                "Pause panes that fall behind",
                0,
                &[(0, "Never"), (1, "1 s"), (2, "2 s"), (5, "5 s"), (10, "10 s"), (30, "30 s")],
            ),
            b("tmuxAutoUnpause", "Unpause right away", false),
            b("tmuxMirrorPasteBuffer", "Copy tmux buffers to the clipboard", false),
            b("tmuxReattachOnLaunch", "Reattach sessions on launch", false),
        ],
    },
    Group {
        title: "Links",
        fields: &[
            str_choice(
                "defaultLinkTarget",
                "Click on a file opens",
                "editor",
                &[("editor", "Editor"), ("external", "External editor")],
            ),
            str_choice(
                "externalEditorPreset",
                "External editor",
                "vscode",
                &[
                    ("vscode", "VS Code"),
                    ("cursor", "Cursor"),
                    ("zed", "Zed"),
                    ("sublime", "Sublime Text"),
                    ("xcode", "Xcode"),
                    ("terminalEditor", "Terminal editor"),
                    ("custom", "Custom"),
                ],
            ),
            text("externalEditorTemplate", "Command", "", "{path}:{line}:{col}"),
            str_choice(
                "linkOpenMode",
                "Click on a web link opens",
                "browserTab",
                &[("browserTab", "Browser tab"), ("externalBrowser", "External browser")],
            ),
        ],
    },
    Group {
        title: "Command History",
        fields: &[
            b("historyEnabled", "Record commands", true),
            b("historySearchShortcutEnabled", "\u{2303}R opens history search", true),
            regex("historyIgnorePattern", "Ignore pattern", boo_core_defaults::HISTORY_IGNORE, "Regular expression")
                .help("Commands matching this expression are not recorded."),
            Field::app(
                "historyRetentionDays",
                "Keep history for",
                Kind::Int { default: 365, min: 0, max: 3650, positive: false },
            )
            .unit("days")
            .help("Older commands are removed at launch. 0 keeps them forever."),
        ],
    },
];

/// Defaults `boo_core` keeps as constants.
mod boo_core_defaults {
    pub const HISTORY_IGNORE: &str = r"^\s|(?i)(token|secret|password|passwd|api_key|apikey)=";
}
