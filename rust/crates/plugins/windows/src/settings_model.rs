//! The app settings the settings window shows, as data: one page per
//! section, groups of fields, each with the `settings.json` key and the
//! default `boo_core::settings::AppSettings` reads for it. Pure: no egui.

use boo_plugin::serde_json::Value;
use boo_plugin::style::Icon;
use boo_plugin::Host;

/// Where a field is stored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scope {
    /// A top-level app setting.
    App,
    /// `pluginSettings.<id>.<key>` (settings Swift keeps per plugin).
    Plugin(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bool(bool),
    /// An `Int` raw value picked from labeled options.
    IntChoice {
        default: i64,
        options: &'static [(i64, &'static str)],
    },
    /// A `String` raw value picked from labeled options.
    StrChoice {
        default: &'static str,
        options: &'static [(&'static str, &'static str)],
    },
    /// An integer kept in `min..=max`; `positive` reads 0 and below as unset.
    Int {
        default: i64,
        min: i64,
        max: i64,
        positive: bool,
    },
    /// A size: 0 and below read as unset.
    Size {
        default: f64,
        min: f64,
        max: f64,
    },
    Text {
        default: &'static str,
        placeholder: &'static str,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Field {
    pub scope: Scope,
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
}

impl Field {
    const fn app(key: &'static str, label: &'static str, kind: Kind) -> Self {
        Self { scope: Scope::App, key, label, help: "", kind }
    }

    const fn plugin(plugin: &'static str, key: &'static str, label: &'static str, kind: Kind) -> Self {
        Self { scope: Scope::Plugin(plugin), key, label, help: "", kind }
    }

    const fn help(mut self, help: &'static str) -> Self {
        self.help = help;
        self
    }

    /// The value an unset field reads as.
    pub fn default_value(&self) -> Value {
        match self.kind {
            Kind::Bool(d) => Value::Bool(d),
            Kind::IntChoice { default, .. } | Kind::Int { default, .. } => Value::from(default),
            Kind::StrChoice { default, .. } | Kind::Text { default, .. } => Value::from(default),
            Kind::Size { default, .. } => Value::from(default),
        }
    }

    /// `stored` as this field reads it: coerced like `AppSettings`, unknown
    /// choices and out-of-range values falling back to the default.
    pub fn resolve(&self, stored: Option<&Value>) -> Value {
        let Some(stored) = stored.filter(|v| !v.is_null()) else { return self.default_value() };
        match self.kind {
            Kind::Bool(d) => Value::Bool(as_bool(stored).unwrap_or(d)),
            Kind::IntChoice { default, options } => {
                let raw = as_int(stored).filter(|raw| options.iter().any(|(o, _)| o == raw));
                Value::from(raw.unwrap_or(default))
            }
            Kind::StrChoice { default, options } => {
                let raw = stored.as_str().filter(|raw| options.iter().any(|(o, _)| o == raw));
                Value::from(raw.unwrap_or(default))
            }
            Kind::Int { default, min, max, positive } => match as_int(stored) {
                Some(v) if positive && v <= 0 => Value::from(default),
                Some(v) => Value::from(v.clamp(min, max)),
                None => Value::from(default),
            },
            Kind::Size { default, min, max } => match stored.as_f64() {
                Some(v) if v > 0.0 => Value::from(v.clamp(min, max)),
                _ => Value::from(default),
            },
            Kind::Text { default, .. } => match stored {
                Value::String(s) => Value::from(s.as_str()),
                Value::Number(n) => Value::from(n.to_string()),
                _ => Value::from(default),
            },
        }
    }

    /// The stored value, resolved.
    pub fn read(&self, host: &dyn Host) -> Value {
        let stored = match self.scope {
            Scope::App => host.app_setting(self.key),
            Scope::Plugin(plugin) => host.plugin_setting(plugin, self.key),
        };
        self.resolve(stored.as_ref())
    }

    pub fn write(&self, host: &mut dyn Host, value: Value) {
        match self.scope {
            Scope::App => host.set_app_setting(self.key, value),
            Scope::Plugin(plugin) => host.set_plugin_setting(plugin, self.key, value),
        }
    }
}

/// Swift's `bool(forKey:)`: booleans, numbers and "true"/"yes"/"1".
pub fn as_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_f64().map(|v| v != 0.0),
        Value::String(s) => Some(matches!(s.to_ascii_lowercase().as_str(), "true" | "yes" | "1")),
        _ => None,
    }
}

pub fn as_int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|v| v.round() as i64)),
        Value::Bool(b) => Some(i64::from(*b)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A group of fields under a heading.
#[derive(Clone, Copy, Debug)]
pub struct Group {
    pub title: &'static str,
    pub fields: &'static [Field],
}

/// The sections of the settings sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    General,
    Terminal,
    Recordings,
    Theme,
    Fonts,
    Layout,
    Editor,
    Browser,
    Notifications,
    Shortcuts,
    StatusBar,
    Permissions,
    Profiles,
    Rules,
    Agents,
    Plugins,
}

impl Section {
    pub const ALL: [Section; 16] = [
        Self::General,
        Self::Terminal,
        Self::Recordings,
        Self::Theme,
        Self::Fonts,
        Self::Layout,
        Self::Editor,
        Self::Browser,
        Self::Notifications,
        Self::Shortcuts,
        Self::StatusBar,
        Self::Permissions,
        Self::Profiles,
        Self::Rules,
        Self::Agents,
        Self::Plugins,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Terminal => "Terminal",
            Self::Recordings => "Recordings",
            Self::Theme => "Theme",
            Self::Fonts => "Fonts",
            Self::Layout => "Layout",
            Self::Editor => "Editor",
            Self::Browser => "Browser",
            Self::Notifications => "Notifications",
            Self::Shortcuts => "Shortcuts",
            Self::StatusBar => "Status Bar",
            Self::Permissions => "Permissions",
            Self::Profiles => "Profiles",
            Self::Rules => "Rules",
            Self::Agents => "Agents",
            Self::Plugins => "Plugins",
        }
    }

    /// The sidebar icon (the Swift settings sidebar's SF symbol, in Lucide).
    pub fn icon(self) -> Icon {
        match self {
            Self::General => Icon::Settings,
            Self::Terminal => Icon::SquareTerminal,
            Self::Recordings => Icon::CircleDot,
            Self::Theme => Icon::Palette,
            Self::Fonts => Icon::Type,
            Self::Layout => Icon::LayoutGrid,
            Self::Editor => Icon::Pencil,
            Self::Browser => Icon::Globe,
            Self::Notifications => Icon::Bell,
            Self::Shortcuts => Icon::Keyboard,
            Self::StatusBar => Icon::Activity,
            Self::Permissions => Icon::Shield,
            Self::Profiles => Icon::Users,
            Self::Rules => Icon::ListChecks,
            Self::Agents => Icon::Bot,
            Self::Plugins => Icon::Puzzle,
        }
    }

    /// The plain fields of the page; Theme, Recordings, Shortcuts, Plugins
    /// and the file-backed pages (Permissions, Profiles, Rules) draw more.
    pub fn groups(self) -> &'static [Group] {
        match self {
            Self::General => GENERAL,
            Self::Terminal => TERMINAL,
            Self::Recordings => RECORDINGS,
            Self::Theme => THEME,
            Self::Fonts => FONTS,
            Self::Layout => LAYOUT,
            Self::Editor => EDITOR,
            Self::Browser => BROWSER,
            Self::Notifications => NOTIFICATIONS,
            Self::Shortcuts => SHORTCUTS,
            Self::StatusBar => STATUS_BAR,
            Self::Agents => AGENTS,
            Self::Permissions | Self::Profiles | Self::Rules | Self::Plugins => &[],
        }
    }
}

const EXPLORER: &str = "file-tree-local";
const GIT_PANEL: &str = "git-panel";

const fn b(key: &'static str, label: &'static str, default: bool) -> Field {
    Field::app(key, label, Kind::Bool(default))
}

const fn int_choice(
    key: &'static str,
    label: &'static str,
    default: i64,
    options: &'static [(i64, &'static str)],
) -> Field {
    Field::app(key, label, Kind::IntChoice { default, options })
}

const fn str_choice(
    key: &'static str,
    label: &'static str,
    default: &'static str,
    options: &'static [(&'static str, &'static str)],
) -> Field {
    Field::app(key, label, Kind::StrChoice { default, options })
}

const fn text(key: &'static str, label: &'static str, default: &'static str, placeholder: &'static str) -> Field {
    Field::app(key, label, Kind::Text { default, placeholder })
}

const fn size(key: &'static str, label: &'static str, default: f64, min: f64, max: f64) -> Field {
    Field::app(key, label, Kind::Size { default, min, max })
}

const GENERAL: &[Group] = &[
    Group {
        title: "New Workspaces",
        fields: &[
            text("defaultFolder", "Default folder", "", "Home folder").help("Where new workspaces open."),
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
            text("defaultMainPage", "Main page", "", "URL or path"),
        ],
    },
    Group { title: "File Tree", fields: &[text("fileEditorCommand", "Edit files with", "", "e.g. nvim")] },
    Group { title: "Sync", fields: &[text("syncFolder", "Sync folder", "", "Off")] },
    Group {
        title: "Closing",
        fields: &[int_choice(
            "undoCloseSeconds",
            "Undo close",
            10,
            &[(0, "Off"), (5, "5 s"), (10, "10 s"), (20, "20 s"), (30, "30 s"), (60, "60 s")],
        )],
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
            .help("The local port the boo CLI and remote clients connect to."),
            b("debugLogging", "Debug logging", false),
        ],
    },
];

const TERMINAL: &[Group] = &[
    Group {
        title: "Look",
        fields: &[
            int_choice("cursorStyle", "Cursor", 0, &[(0, "Block"), (1, "Beam"), (2, "Underline"), (3, "Outline")]),
            b("cursorBlink", "Blinking cursor", true),
            text("terminalShader", "Shader", "", "None"),
        ],
    },
    Group {
        title: "Input",
        fields: &[b("secureKeyboardEntry", "Secure Keyboard Entry", false)
            .help("Stops other apps from reading what you type in Boo, for passwords.")],
    },
    Group {
        title: "Sessions",
        fields: &[
            int_choice("newTabCwdMode", "New tabs and panes open in", 0, &[(0, "Same folder"), (1, "Default folder")]),
            b("restoreScrollback", "Restore scrollback", true),
            str_choice(
                "agentRecovery",
                "After a crash or force quit, agents",
                "resume",
                &[("resume", "Resume"), ("ask", "Ask"), ("off", "Stay closed")],
            ),
            b("resumeAgentsAfterQuit", "Also after a normal quit", false),
            b("resumeAgentsImmediately", "Start agents right away", true),
            b("continueInterruptedAgents", "Continue interrupted work", false),
            b("tmuxIntegration", "Native tmux windows", true),
            str_choice(
                "tmuxMode",
                "Typing `tmux` opens it as tabs and splits",
                "ask",
                &[("always", "Always"), ("ask", "Ask"), ("never", "Never")],
            ),
        ],
    },
    Group {
        title: "tmux",
        fields: &[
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
            text("historyIgnorePattern", "Ignore pattern", boo_core_defaults::HISTORY_IGNORE, "Regular expression"),
            Field::app(
                "historyRetentionDays",
                "Keep for (days)",
                Kind::Int { default: 365, min: 0, max: 3650, positive: false },
            )
            .help("Older commands are removed at launch. 0 keeps them forever."),
        ],
    },
];

/// Defaults `boo_core` keeps as constants.
mod boo_core_defaults {
    pub const HISTORY_IGNORE: &str = r"^\s|(?i)(token|secret|password|passwd|api_key|apikey)=";
}

const THEME: &[Group] = &[
    Group {
        title: "Appearance Mode",
        fields: &[
            // On with nothing stored; `AppSettings::auto_theme` turns it off once a
            // theme is picked, and the host reads that through.
            b("autoTheme", "Match system dark/light mode", true)
                .help("Pick one theme for light mode and one for dark mode; Boo switches with the system."),
        ],
    },
    Group {
        title: "Window",
        fields: &[
            int_choice("chromeContrast", "Interface contrast", 1, &[(0, "Subtle"), (1, "Balanced"), (2, "Strong")]),
            str_choice(
                "interfaceSize",
                "Interface size",
                "medium",
                &[("small", "Small"), ("medium", "Medium"), ("large", "Large")],
            )
            .help("Scales text, icons and bars. The terminal keeps its font size."),
            int_choice("windowMaterial", "Window material", 0, &[(0, "Solid"), (1, "Vibrancy")]),
            b("translucentTerminals", "Translucent terminals", false),
        ],
    },
    Group {
        title: "App Icon",
        fields: &[str_choice(
            "appIcon",
            "App icon",
            "dark",
            &[("dark", "Dark"), ("light", "Light"), ("orange", "Orange"), ("yellow", "Yellow"), ("blue", "Blue")],
        )],
    },
];

const RECORDINGS: &[Group] = &[
    Group {
        title: "Files",
        fields: &[
            text("recordingsFolder", "Folder", "", "~/.boo/recordings").help("Where new .cast recordings go."),
            text("recordingFileNameTemplate", "File name", "", "{date}-{time}-{title}")
                .help("A number is appended when the name is taken."),
            int_choice(
                "recordingIdleTimeLimit",
                "Shorten pauses to",
                2,
                &[(0, "Off"), (1, "1 s"), (2, "2 s"), (5, "5 s"), (10, "10 s"), (30, "30 s"), (60, "60 s")],
            )
            .help("Longer pauses are shortened on playback. Written into each new file, so other players honor it."),
        ],
    },
    Group {
        title: "While Recording",
        fields: &[
            b("highlightRecordingPane", "Highlight recording panes", true)
                .help("Draws a red frame around every pane whose terminal is being recorded."),
            int_choice(
                "recordingStopAction",
                "When a recording stops",
                0,
                &[(0, "Show toast"), (1, "Reveal in Finder"), (2, "Nothing")],
            ),
        ],
    },
];

const FONTS: &[Group] = &[
    Group { title: "All Fonts", fields: &[b("useOneFontEverywhere", "Use one font everywhere", false)] },
    Group {
        title: "Terminal",
        fields: &[text("fontName", "Family", "SF Mono", "SF Mono"), size("fontSize", "Size", 13.0, 10.0, 28.0)],
    },
    Group {
        title: "Editor",
        fields: &[
            text("editorFontName", "Family", "SF Mono", "SF Mono"),
            size("editorFontSize", "Size", 13.0, 9.0, 24.0),
            b("editorFontLigatures", "Ligatures", false),
        ],
    },
    Group {
        title: "Sidebar",
        fields: &[text("sidebarFontName", "Family", "", "System"), size("sidebarFontSize", "Size", 12.0, 10.0, 20.0)],
    },
    Group { title: "App", fields: &[text("appFontName", "Family", "", "System")] },
];

const LAYOUT: &[Group] = &[
    Group {
        title: "Sidebar",
        fields: &[
            int_choice("sidebarPosition", "Position", 1, &[(0, "Left"), (1, "Right")]),
            b("sidebarDefaultHidden", "Hide sidebar by default", false),
            b("sidebarGlobalState", "Share plugin sidebar state globally", false),
            str_choice(
                "sidebarStateScope",
                "Remember width and visibility per",
                "window",
                &[("window", "Window"), ("workspace", "Workspace"), ("tab", "Tab")],
            ),
        ],
    },
    Group {
        title: "Workspace Bar",
        fields: &[
            str_choice(
                "workspacesSlot",
                "Workspaces in",
                "titlebar",
                &[("titlebar", "Title bar"), ("sidebar", "Sidebar"), ("rail", "Rail"), ("top", "Top bar")],
            )
            .help("Show the workspace list as a switcher in the title bar, in the sidebar, as a rail of tiles, or as a bar."),
            int_choice("workspaceBarPosition", "Position", 1, &[(0, "Left"), (1, "Top"), (2, "Right")])
                .help("Position of the workspace switcher bar."),
            b("autoColorWorkspaces", "Color new workspaces by project", false),
            b("openWorkspaceEditorOnCreate", "Edit name and color of new workspaces", true),
        ],
    },
    Group {
        title: "Tab Groups",
        fields: &[
            b("openGroupEditorOnCreate", "Edit name and color of new groups", true),
            b("newTabsJoinActiveGroup", "New tabs join the active group", true),
        ],
    },
    Group {
        title: "Pane Controls",
        fields: &[int_choice(
            "paneControlsVisibility",
            "Show",
            0,
            &[(0, "On hover"), (1, "Focused pane"), (2, "Never")],
        )],
    },
    Group {
        title: "Tab Overflow",
        fields: &[int_choice("tabOverflowMode", "Behavior", 0, &[(0, "Scroll"), (1, "Wrap"), (2, "Vertical")])
            .help("How tabs behave when they exceed the available bar width.")],
    },
];

const EDITOR: &[Group] = &[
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
            .help("0: no ruler."),
        ],
    },
    Group {
        title: "Cursor",
        fields: &[
            str_choice(
                "editorCursorStyle",
                "Style",
                "line",
                &[("line", "Line"), ("block", "Block"), ("underline", "Underline")],
            ),
            b("editorCursorBlinking", "Blink", true),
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

const BROWSER: &[Group] = &[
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
            .help("Older entries are removed automatically."),
        ],
    },
];

const NOTIFICATIONS: &[Group] = &[Group {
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
}];

const SHORTCUTS: &[Group] = &[
    Group { title: "Leader", fields: &[b("tmuxLeaderPreset", "tmux-style leader key", false)] },
    Group {
        title: "Quick Terminal",
        fields: &[
            b("quickTerminalEnabled", "Global hotkey", true),
            text("quickTerminalHotkey", "Shortcut", "opt+space", "opt+space"),
            size("quickTerminalHeight", "Height (fraction of screen)", 0.4, 0.2, 0.9),
            b("quickTerminalHideOnResign", "Hide when it loses focus", true),
        ],
    },
];

const STATUS_BAR: &[Group] = &[
    Group {
        title: "Segments",
        fields: &[
            Field::plugin(EXPLORER, "showPath", "Path", Kind::Bool(true)),
            Field::plugin(GIT_PANEL, "showBranch", "Git branch", Kind::Bool(true)),
            b("statusBarShowTime", "Time", true),
            b("statusBarShowPaneInfo", "Pane info", true),
            b("statusBarShowPorts", "Ports", true),
            b("statusBarShowConnection", "Connection", true),
        ],
    },
    Group {
        title: "Appearance",
        fields: &[
            int_choice(
                "statusBarClockFormat",
                "Clock",
                0,
                &[(0, "14:05"), (1, "14:05:09"), (2, "2:05 PM"), (3, "Mon 4 14:05")],
            ),
            int_choice("statusBarPathStyle", "Path", 0, &[(0, "~/d/project"), (1, "project"), (2, "Compact")]),
            Field::app(
                "statusBarBranchMaxLength",
                "Branch name length",
                Kind::Int { default: 20, min: 4, max: 80, positive: true },
            )
            .help("Longer branch names are cut off with an ellipsis."),
            b("statusBarSeparators", "Separators", true),
        ],
    },
];

const AGENTS: &[Group] = &[
    Group {
        title: "Quick Access",
        fields: &[text("agentJumpHotkey", "Jump to waiting agent", "", "off")
            .help("From any app, brings Boo forward on the next agent that needs you. Like ctrl+opt+j; empty is off.")],
    },
    Group {
        title: "Costs",
        fields: &[b("agentCostTracking", "Track agent costs", false)
            .help("Reads Claude Code transcripts to estimate what agents cost. Off: no transcript is read for costs.")],
    },
    Group {
        title: "Budgets",
        fields: &[
            size("agentBudgetPerTask", "Per task (USD)", 0.0, 0.0, 10_000.0)
                .help("For one agent session. 0 is off. Budgets only warn."),
            size("agentBudgetPerDay", "Per day (USD)", 0.0, 0.0, 10_000.0)
                .help("Across all Claude Code sessions today. 0 is off."),
        ],
    },
];

/// Every field of every page.
pub fn all_fields() -> impl Iterator<Item = &'static Field> {
    Section::ALL.into_iter().flat_map(|s| s.groups().iter()).flat_map(|g| g.fields.iter())
}

/// Whether `field` matches the settings search `query` (label, help or key).
pub fn matches(field: &Field, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty() || [field.label, field.help, field.key].iter().any(|s| s.to_lowercase().contains(&query))
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::json;
    use boo_plugin::RecordingHost;
    use std::collections::HashSet;

    fn field(key: &str) -> &'static Field {
        all_fields().find(|f| f.key == key).unwrap()
    }

    #[test]
    fn keys_are_unique_per_scope() {
        let mut seen = HashSet::new();
        for f in all_fields() {
            assert!(seen.insert((format!("{:?}", f.scope), f.key)), "duplicate {}", f.key);
        }
    }

    #[test]
    fn defaults_match_app_settings() {
        assert_eq!(field("sidebarPosition").default_value(), json!(1));
        assert_eq!(field("fontSize").default_value(), json!(13.0));
        assert_eq!(field("undoCloseSeconds").default_value(), json!(10));
        assert_eq!(field("browserHomePage").default_value(), json!("https://google.com"));
        assert_eq!(field("editorRenderWhitespace").default_value(), json!("selection"));
        assert_eq!(field("historyRetentionDays").default_value(), json!(365));
        assert_eq!(field("tmuxMode").default_value(), json!("ask"));
        assert_eq!(field("interfaceSize").default_value(), json!("medium"));
    }

    #[test]
    fn every_choice_default_is_an_option() {
        for f in all_fields() {
            match f.kind {
                Kind::IntChoice { default, options } => {
                    assert!(options.iter().any(|(o, _)| *o == default), "{}", f.key)
                }
                Kind::StrChoice { default, options } => {
                    assert!(options.iter().any(|(o, _)| *o == default), "{}", f.key)
                }
                _ => {}
            }
        }
    }

    #[test]
    fn resolves_stored_values_like_app_settings() {
        let tab = field("editorTabSize");
        assert_eq!(tab.resolve(Some(&json!(8))), json!(8));
        assert_eq!(tab.resolve(Some(&json!(3))), json!(4), "unknown choice");
        assert_eq!(tab.resolve(None), json!(4));
        assert_eq!(field("fontSize").resolve(Some(&json!(0))), json!(13.0), "0 reads as unset");
        assert_eq!(field("fontSize").resolve(Some(&json!(40.0))), json!(28.0), "clamped");
        assert_eq!(field("debugLogging").resolve(Some(&json!(1))), json!(true));
        assert_eq!(field("statusBarBranchMaxLength").resolve(Some(&json!(0))), json!(20));
        assert_eq!(field("statusBarBranchMaxLength").resolve(Some(&json!(200))), json!(80));
        assert_eq!(field("historyRetentionDays").resolve(Some(&json!(0))), json!(0), "0 keeps forever");
        assert_eq!(field("tmuxMode").resolve(Some(&json!("bogus"))), json!("ask"));
        assert_eq!(field("interfaceSize").resolve(Some(&json!("huge"))), json!("medium"));
        assert_eq!(field("interfaceSize").resolve(Some(&json!("large"))), json!("large"));
        assert_eq!(field("fontName").resolve(Some(&Value::Null)), json!("SF Mono"));
    }

    #[test]
    fn reads_and_writes_through_the_host() {
        let mut host = RecordingHost::new();
        let f = field("editorMinimap");
        assert_eq!(f.read(&host), json!(false));
        f.write(&mut host, json!(true));
        assert_eq!(host.app_settings.get("editorMinimap"), Some(&json!(true)));
        assert_eq!(f.read(&host), json!(true));

        let path = all_fields().find(|f| f.key == "showPath").unwrap();
        assert_eq!(path.read(&host), json!(true));
        path.write(&mut host, json!(false));
        assert_eq!(host.plugin_setting(EXPLORER, "showPath"), Some(json!(false)));
    }

    #[test]
    fn search_matches_labels_and_keys() {
        assert!(matches(field("editorMinimap"), "mini"));
        assert!(matches(field("editorMinimap"), "editorminimap"));
        assert!(matches(field("editorMinimap"), ""));
        assert!(!matches(field("editorMinimap"), "tmux"));
    }
}
