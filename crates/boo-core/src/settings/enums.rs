//! The enum-valued settings, each stored as its Swift raw value, and `Font`.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// An enum stored as a Swift `Int` raw value.
macro_rules! int_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $raw:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub fn raw(self) -> i64 {
                match self { $(Self::$variant => $raw),+ }
            }

            pub fn from_raw(raw: i64) -> Option<Self> {
                match raw { $($raw => Some(Self::$variant),)+ _ => None }
            }
        }

        impl TryFrom<i64> for $name {
            type Error = i64;

            fn try_from(raw: i64) -> Result<Self, i64> {
                Self::from_raw(raw).ok_or(raw)
            }
        }
    };
}

/// An enum stored as a Swift `String` raw value; extra literals after `|`
/// are legacy spellings `from_raw` also accepts. (De)serializes as the raw value.
macro_rules! str_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $raw:literal $(| $alias:literal)*),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub fn raw(self) -> &'static str {
                match self { $(Self::$variant => $raw),+ }
            }

            pub fn from_raw(raw: &str) -> Option<Self> {
                match raw { $($raw $(| $alias)* => Some(Self::$variant),)+ _ => None }
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.raw())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let raw = String::deserialize(deserializer)?;
                Self::from_raw(&raw).ok_or_else(|| {
                    serde::de::Error::custom(format!("unknown {} {raw:?}", stringify!($name)))
                })
            }
        }
    };
}

int_enum!(CursorStyle { Block = 0, Beam = 1, Underline = 2, BlockOutline = 3 });

impl CursorStyle {
    /// The names a profile's `cursorStyle` takes.
    pub const PROFILE_VALUES: [(&'static str, CursorStyle); 4] =
        [("block", Self::Block), ("beam", Self::Beam), ("underline", Self::Underline), ("outline", Self::BlockOutline)];

    /// A profile's `cursorStyle`, case-insensitive.
    pub fn from_profile_value(value: &str) -> Option<Self> {
        let lower = value.to_lowercase();
        Self::PROFILE_VALUES.iter().find(|(name, _)| *name == lower).map(|(_, style)| *style)
    }
}

int_enum!(SidebarPosition { Left = 0, Right = 1 });
int_enum!(WorkspaceBarPosition { Left = 0, Top = 1, Right = 2 });
int_enum!(SidebarDensity { Comfortable = 0, Compact = 1 });
int_enum!(StatusBarClockFormat { HoursMinutes = 0, HoursMinutesSeconds = 1, TwelveHour = 2, DateTime = 3 });

impl StatusBarClockFormat {
    /// The `DateFormatter` pattern (Unicode date format).
    pub fn date_format(self) -> &'static str {
        match self {
            Self::HoursMinutes => "HH:mm",
            Self::HoursMinutesSeconds => "HH:mm:ss",
            Self::TwelveHour => "h:mm a",
            Self::DateTime => "EEE d HH:mm",
        }
    }

    pub fn shows_seconds(self) -> bool {
        self == Self::HoursMinutesSeconds
    }
}

int_enum!(StatusBarPathStyle { Abbreviated = 0, LastComponent = 1, Compact = 2 });
int_enum!(TabOverflowMode { Scroll = 0, Wrap = 1, Vertical = 2 });
int_enum!(VerticalTabSide { Left = 0, Right = 1 });
int_enum!(PaneControlsVisibility { Hover = 0, Focused = 1, Never = 2 });
int_enum!(RecordingStopAction { Toast = 0, Reveal = 1, Nothing = 2 });
// Where a new tab or pane opens when nothing names its folder: the
// focused tab's folder, or the workspace's base folder.
int_enum!(NewTabCwdMode { SamePath = 0, WorkspaceFolder = 1 });
int_enum!(ChromeContrast { Subtle = 0, Balanced = 1, Strong = 2 });
int_enum!(WindowMaterial { Off = 0, Vibrancy = 1 });

impl WindowMaterial {
    /// Any non-zero stored value is vibrancy: a removed Glass mode was stored as 2.
    pub fn from_stored(value: i64) -> Self {
        if value == 0 {
            Self::Off
        } else {
            Self::Vibrancy
        }
    }

    pub fn is_translucent(self) -> bool {
        self != Self::Off
    }
}

str_enum!(
    /// How large the chrome is drawn (Settings › Theme › Interface size):
    /// text, icons, bars and spacing. The terminal keeps its own font size.
    /// The scale of each step lives in `boo_plugin::style::Scale`.
    InterfaceSize { Small = "small", Medium = "medium", Large = "large" }
);
str_enum!(
    /// Which git branch the workspace pill and the header title show: none,
    /// the workspace folder's, or that one and, outside a repository, the
    /// focused local terminal's folder's.
    WorkspaceBranch { Off = "off", Folder = "folder", Terminal = "terminal" }
);
str_enum!(SidebarStateScope { Window = "window", Workspace = "workspace", Tab = "tab" });
str_enum!(MarkdownOpenMode {
    Preview = "preview",
    BuiltInEditor = "builtInEditor",
    TerminalEditor = "editor",
    External = "external",
    MultiContent = "multiContent",
});

impl MarkdownOpenMode {
    pub const VISIBLE: [Self; 4] = [Self::Preview, Self::BuiltInEditor, Self::TerminalEditor, Self::External];

    /// The hidden legacy `multiContent` reads as the built-in editor.
    pub fn normalized(self) -> Self {
        if self == Self::MultiContent {
            Self::BuiltInEditor
        } else {
            self
        }
    }
}

str_enum!(ImageOpenMode { ImageViewer = "imageViewer", Kitty = "kitty", External = "external", MultiContent = "multiContent" });

impl ImageOpenMode {
    pub const VISIBLE: [Self; 3] = [Self::ImageViewer, Self::Kitty, Self::External];

    pub fn normalized(self) -> Self {
        if self == Self::MultiContent {
            Self::ImageViewer
        } else {
            self
        }
    }
}

str_enum!(TextOpenMode {
    Editor = "editor",
    TerminalEditor = "terminalEditor",
    External = "external",
    MultiContent = "multiContent",
});

impl TextOpenMode {
    pub const VISIBLE: [Self; 3] = [Self::Editor, Self::TerminalEditor, Self::External];

    pub fn normalized(self) -> Self {
        if self == Self::MultiContent {
            Self::Editor
        } else {
            self
        }
    }
}

str_enum!(LinkOpenMode { BrowserTab = "browserTab", ExternalBrowser = "externalBrowser" });
str_enum!(SidebarTabBarPosition { Top = "top", Bottom = "bottom" });
// Where the workspace list lives. `Titlebar` (the default) is a compact
// switcher beside the traffic lights; `Sidebar` puts a section at the top of
// the sidebar card, as a panel that can also move into a pane (and draws as
// a rail of tiles when narrow). A new key instead of a new
// `workspaceBarPosition` value, so the Swift app keeps reading its own. The
// retired "top" (the classic strip) reads as `Titlebar`, the retired "rail"
// as `Sidebar`: the rail is now the narrow panel.
str_enum!(WorkspacesSlot { Sidebar = "sidebar", Titlebar = "titlebar" });
str_enum!(EditorRenderWhitespace {
    None = "none",
    Boundary = "boundary",
    Selection = "selection",
    Trailing = "trailing",
    All = "all",
});
str_enum!(EditorCursorStyle { Line = "line", Block = "block", Underline = "underline" });
str_enum!(EditorAutosave { Off = "off", AfterDelay = "afterDelay", OnFocusChange = "onFocusChange" });
str_enum!(AgentRecoveryMode { Resume = "resume", Ask = "ask", Off = "off" });
str_enum!(ProgramResumeMode { Always = "always", Ask = "ask", Off = "off" });
str_enum!(TmuxMode { Always = "always", Ask = "ask", Never = "never" });
str_enum!(AppIconStyle { Dark = "dark", Light = "light", Orange = "orange", Yellow = "yellow", Blue = "blue" });
// What Cmd+1..9 selects (Ctrl+1..9 off macOS); Cmd+Shift+1..9 the other.
// Auto picks by context: tabs while the focused pane has several.
str_enum!(DigitKeysSelect { Auto = "auto", Workspace = "workspace", Tab = "tab" });
str_enum!(ExplorerNavigationMode { Browse = "browse", Terminal = "terminal" });
str_enum!(ExternalEditorPreset {
    Vscode = "vscode",
    Cursor = "cursor",
    Zed = "zed",
    Sublime = "sublime",
    Xcode = "xcode",
    TerminalEditor = "terminalEditor",
    Custom = "custom",
});

impl ExternalEditorPreset {
    /// A template with `{path}`, `{line}` and `{col}`; None for
    /// `TerminalEditor` (opens a tab) and `Custom` (the user's template).
    pub fn template(self) -> Option<&'static str> {
        match self {
            Self::Vscode => Some("vscode://file{path}:{line}:{col}"),
            Self::Cursor => Some("cursor://file{path}:{line}:{col}"),
            Self::Zed => Some("zed://file{path}:{line}:{col}"),
            Self::Sublime => {
                Some("'/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl' {path}:{line}:{col}")
            }
            Self::Xcode => Some("/usr/bin/xed -l {line} {path}"),
            Self::TerminalEditor | Self::Custom => None,
        }
    }
}

str_enum!(
    /// Where a file link opens. Also reads "monaco", the built-in editor's
    /// name before CodeMirror.
    LinkTarget { Editor = "editor" | "monaco", External = "external" }
);

impl LinkTarget {
    pub fn other(self) -> Self {
        match self {
            Self::Editor => Self::External,
            Self::External => Self::Editor,
        }
    }
}

/// A font as the settings hold it: a family name ("" for the system font)
/// and a point size.
#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    pub name: String,
    pub size: f64,
}
