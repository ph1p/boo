use super::*;

pub(super) const THEME: &[Group] = &[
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
            int_choice("windowMaterial", "Window material", 0, &[(0, "Solid"), (1, "Vibrancy")]).restart(),
            b("translucentTerminals", "Translucent terminals", false),
        ],
    },
    Group {
        title: "",
        fields: &[str_choice(
            "appIcon",
            "App icon",
            "dark",
            &[("dark", "Dark"), ("light", "Light"), ("orange", "Orange"), ("yellow", "Yellow"), ("blue", "Blue")],
        )
        .help("The icon in the Dock and the app switcher.")],
    },
];

pub(super) const RECORDINGS: &[Group] = &[
    Group {
        title: "Files",
        fields: &[
            folder("recordingsFolder", "Recordings folder", "~/.boo/recordings").help("Where new .cast recordings go."),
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

pub(super) const FONTS: &[Group] = &[
    Group { title: "All Fonts", fields: &[b("useOneFontEverywhere", "Use one font everywhere", false)] },
    Group {
        title: "Terminal",
        fields: &[
            font("fontName", "Terminal font family", "SF Mono", "SF Mono"),
            size("fontSize", "Terminal font size", 13.0, 10.0, 28.0).unit("pt").slider(),
        ],
    },
    Group {
        title: "Editor",
        fields: &[
            font("editorFontName", "Editor font family", "SF Mono", "SF Mono"),
            size("editorFontSize", "Editor font size", 13.0, 9.0, 24.0).unit("pt").slider(),
        ],
    },
    Group {
        title: "Sidebar",
        fields: &[
            font("sidebarFontName", "Sidebar font family", "", "System"),
            size("sidebarFontSize", "Sidebar font size", 12.0, 10.0, 20.0).unit("pt").slider(),
        ],
    },
    Group { title: "App", fields: &[font("appFontName", "App font family", "", "System")] },
];

pub(super) const LAYOUT: &[Group] = &[
    Group {
        title: "Sidebar",
        fields: &[
            int_choice("sidebarPosition", "Sidebar position", 1, &[(0, "Left"), (1, "Right")]),
            str_choice("sidebarTabBarPosition", "Plugin tab bar", "bottom", &[("top", "Top"), ("bottom", "Bottom")])
                .help("Where the row of plugin tabs sits in the sidebar."),
            Field::app(
                "sidebarDockColumn",
                "Dock after pane column",
                Kind::Int { default: 0, min: 0, max: 8, positive: false },
            )
            .help("0 docks the sidebar at its edge of the window. A higher number docks it after that many pane columns. Dragging the sidebar sets this."),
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
                &[("titlebar", "Title bar"), ("sidebar", "Sidebar"), ("rail", "Rail")],
            )
            .help("Show the workspace list as a switcher in the title bar, in the sidebar, or as a rail of tiles."),
            b("autoColorWorkspaces", "Color new workspaces by project", false),
            b("openWorkspaceEditorOnCreate", "Edit name and color of new workspaces", true),
            b("workspaceGroupShowsLastOpened", "Show the last opened workspace beside its group", true)
                .help("A group in the title bar opens as a dropdown. It always shows its active workspace; with this on it also shows the one opened last."),
            str_choice(
                "workspaceBranch",
                "Git branch of the active workspace",
                "terminal",
                &[("off", "Hidden"), ("folder", "Workspace folder"), ("terminal", "Follow the terminal")],
            )
            .help("Follow the terminal: when the workspace folder is not in a git repository, show the branch of the folder the focused terminal is in."),
            b("pullRequestStatus", "Pull request of each workspace's branch", true)
                .help("Shows the branch's pull request and its checks in the workspace list. Asks GitHub with the gh command, every two minutes at most. Needs gh, logged in."),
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
            "Show pane controls",
            0,
            &[(0, "On hover"), (1, "Focused pane"), (2, "Never")],
        )],
    },
    Group {
        title: "Tab Overflow",
        fields: &[
            int_choice("tabOverflowMode", "When tabs overflow", 0, &[(0, "Scroll"), (1, "Wrap"), (2, "Vertical")])
                .help("Scroll keeps one row, Wrap adds rows (up to 40% of the pane), Vertical lists tabs in a column."),
            int_choice("verticalTabSide", "Vertical tabs side", 0, &[(0, "Left"), (1, "Right")])
                .help("Which side of the pane the vertical tab column sits on. A workspace can override it."),
        ],
    },
];
