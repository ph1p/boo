use super::*;

pub(super) const EDITOR: &[Group] = &[
    Group {
        title: "Editing",
        fields: &[
            int_choice("editorTabSize", "Tab size", 4, &[(2, "2"), (4, "4"), (8, "8")]),
            b("editorInsertSpaces", "Insert spaces", true),
            b("editorDetectIndentation", "Detect indentation", true),
            b("editorWordWrap", "Word wrap", false),
        ],
    },
    Group {
        title: "Display",
        fields: &[
            b("editorLineNumbers", "Line numbers", true),
            b("editorMinimap", "Minimap", false),
            str_choice(
                "editorRenderWhitespace",
                "Show whitespace",
                "selection",
                &[
                    ("none", "None"),
                    ("boundary", "Boundary"),
                    ("selection", "Selection"),
                    ("trailing", "Trailing"),
                    ("all", "All"),
                ],
            ),
            b("editorBracketPairColors", "Colored bracket pairs", true),
            b("editorStickyScroll", "Sticky scroll", false),
            b("editorShowStatusStrip", "Status bar", true),
            Field::app(
                "editorRulerColumn",
                "Ruler column",
                Kind::Int { default: 0, min: 0, max: 400, positive: false },
            )
            .unit("columns")
            .help("0: no ruler."),
        ],
    },
    Group {
        title: "Cursor",
        fields: &[
            str_choice(
                "editorCursorStyle",
                "Editor cursor style",
                "line",
                &[("line", "Line"), ("block", "Block"), ("underline", "Underline")],
            ),
            b("editorCursorBlinking", "Blinking editor cursor", true),
        ],
    },
    Group {
        title: "Saving",
        fields: &[
            str_choice(
                "editorAutosave",
                "Autosave",
                "off",
                &[("off", "Off"), ("afterDelay", "After a delay"), ("onFocusChange", "On focus change")],
            ),
            b("editorFormatOnSave", "Format on save", false),
            b("editorTrimTrailingWhitespace", "Trim trailing whitespace", false),
            b("editorInsertFinalNewline", "Insert final newline", false),
            b("editorReloadOnExternalChange", "Reload when changed on disk", true),
        ],
    },
];

pub(super) const BROWSER: &[Group] = &[
    Group {
        title: "General",
        fields: &[
            text("browserHomePage", "Home page", "https://google.com", "https://"),
            b("browserPersistentWebsiteDataEnabled", "Allow persistent website data", false),
            b("browserConfirmClose", "Ask before closing a browser tab", true),
        ],
    },
    Group {
        title: "Agents",
        fields: &[
            b("agentBrowserAccessEnabled", "Let agents use the browser", true),
            b("agentBrowserMCPEnabled", "Browser tools over MCP", false),
        ],
    },
    Group {
        title: "History",
        fields: &[
            b("browserHistoryEnabled", "Save browsing history", true),
            Field::app(
                "browserHistoryLimit",
                "History limit",
                Kind::Int { default: 5000, min: 1, max: 100_000, positive: true },
            )
            .unit("entries")
            .help("Older entries are removed automatically."),
        ],
    },
];
