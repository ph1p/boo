//! Boo's app settings (`AppSettings` in Swift): typed getters and setters over
//! a key-value store with UserDefaults semantics, mirrored to
//! `~/.boo/settings.json` on every change.
//!
//! Keys, defaults and clamps match Swift. UI types are plain data here: fonts
//! are a name plus a size, colors hex strings.

pub mod json;
#[cfg(test)]
mod tests;

use crate::content::{self, ContentType};
use crate::pane::WorkspaceColor;
use crate::status_layout::{self, Layout};
use crate::workspace::{groups, EffectiveSettings, Rgb, WorkspaceGroup, WorkspaceSettings};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::{fs, io};

// MARK: - Enums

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
int_enum!(NewTabCwdMode { SamePath = 0, DefaultFolder = 1 });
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

// MARK: - Stores

/// The key-value store behind the settings (UserDefaults in Swift). Values
/// are JSON; `null` is never stored.
pub trait SettingsStore {
    fn get(&self, key: &str) -> Option<Value>;
    fn set(&mut self, key: &str, value: Value);
    fn remove(&mut self, key: &str);
    fn keys(&self) -> Vec<String>;
}

/// A store in memory, for tests and hosts that persist elsewhere.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryStore {
    values: BTreeMap<String, Value>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SettingsStore for MemoryStore {
    fn get(&self, key: &str) -> Option<Value> {
        self.values.get(key).cloned()
    }

    fn set(&mut self, key: &str, value: Value) {
        self.values.insert(key.to_string(), value);
    }

    fn remove(&mut self, key: &str) {
        self.values.remove(key);
    }

    fn keys(&self) -> Vec<String> {
        self.values.keys().cloned().collect()
    }
}

/// A store kept in one JSON object file, rewritten atomically after every
/// change. Write errors are kept in `last_error`, not raised.
#[derive(Debug)]
pub struct JsonFileStore {
    path: PathBuf,
    values: BTreeMap<String, Value>,
    last_error: Option<String>,
}

impl JsonFileStore {
    /// Reads `path`; a missing file is an empty store, one that is not a JSON
    /// object an `InvalidData` error.
    pub fn open(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let values = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(Value::Object(map)) => map.into_iter().filter(|(_, v)| !v.is_null()).collect(),
                _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "settings store is not a JSON object")),
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(err) => return Err(err),
        };
        Ok(Self { path, values, last_error: None })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Writes the store now.
    pub fn flush(&self) -> io::Result<()> {
        let object: Map<String, Value> = self.values.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        write_atomically(&self.path, json::pretty_sorted(&Value::Object(object)).as_bytes())
    }

    fn persist(&mut self) {
        self.last_error = self.flush().err().map(|err| err.to_string());
    }
}

impl SettingsStore for JsonFileStore {
    fn get(&self, key: &str) -> Option<Value> {
        self.values.get(key).cloned()
    }

    fn set(&mut self, key: &str, value: Value) {
        self.values.insert(key.to_string(), value);
        self.persist();
    }

    fn remove(&mut self, key: &str) {
        if self.values.remove(key).is_some() {
            self.persist();
        }
    }

    fn keys(&self) -> Vec<String> {
        self.values.keys().cloned().collect()
    }
}

/// Writes through a temporary file in the same folder and renames it into
/// place, creating the folder first.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".tmp-{}", std::process::id()));
    let tmp = path.with_file_name(name);
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

// MARK: - UserDefaults coercion

/// `UserDefaults.bool(forKey:)` on a stored value.
pub fn coerce_bool(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.0),
        Value::String(s) => {
            let lower = s.trim().to_lowercase();
            lower == "true" || lower == "yes" || lower.parse::<f64>().is_ok_and(|v| v != 0.0)
        }
        _ => false,
    }
}

/// `UserDefaults.integer(forKey:)`: numbers truncated, bools 0/1, numeric strings parsed, else 0.
pub fn coerce_integer(value: &Value) -> i64 {
    match value {
        Value::Bool(b) => i64::from(*b),
        Value::Number(n) => n.as_i64().unwrap_or_else(|| n.as_f64().map_or(0, |v| v as i64)),
        Value::String(s) => s.trim().parse::<f64>().map_or(0, |v| v as i64),
        _ => 0,
    }
}

/// `UserDefaults.double(forKey:)`.
pub fn coerce_double(value: &Value) -> f64 {
    match value {
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Swift's `as? Int` on a stored value: an integral number only.
pub fn exact_integer(value: &Value) -> Option<i64> {
    let n = value.as_number()?;
    n.as_i64().or_else(|| n.as_f64().filter(|v| v.fract() == 0.0 && v.abs() < 9.2e18).map(|v| v as i64))
}

// MARK: - Keys

/// Every UserDefaults key the settings use, as Swift spells them.
pub mod keys {
    pub const THEME_NAME: &str = "themeName";
    pub const AUTO_THEME: &str = "autoTheme";
    pub const CUSTOM_THEMES: &str = "customThemesV2";
    pub const MIGRATED_PLUGIN_SETTINGS: &str = "migratedPluginSettings_v1";
    pub const DEFAULT_OFF_PLUGINS_APPLIED: &str = "defaultOffPluginsApplied";
    pub const PLUGIN_SETTINGS: &str = "pluginSettings";
    pub const DISABLED_PLUGIN_IDS: &str = "disabledPluginIDs";
    pub const SIDEBAR_PLUGIN_ORDER: &str = "sidebarPluginOrder";
    pub const WORKSPACE_GROUPS: &str = "workspaceGroups";
    pub const STATUS_BAR_SHOW_GIT_BRANCH: &str = "statusBarShowGitBranch";
    pub const SHOW_HIDDEN_FILES: &str = "showHiddenFiles";
    pub const EXPLORER_ICONS_ENABLED: &str = "explorerIconsEnabled";
    pub const SSH_CONTROL_MASTER_APPROVED: &str = "sshControlMasterApproved";
    pub const PALETTE_RECENTS: &str = "paletteRecents";
    pub const WELCOME_SHOWN: &str = "welcomeShown";
    pub const ACTIVE_SIDEBAR_TAB: &str = "activeSidebarTab";
    pub const STATUS_BAR_LAYOUT: &str = "statusBarLayout";
    pub const SIDEBAR_LAYOUT: &str = "sidebarLayout";
}

/// Keys mirrored to the sync folder. Left out: machine paths, per-machine
/// layout and state, the sync folder itself and security decisions.
pub const SYNCED_KEYS: &[&str] = &[
    "themeName",
    "autoTheme",
    "darkThemeName",
    "lightThemeName",
    "chromeContrast",
    "interfaceSize",
    "windowMaterial",
    "translucentTerminals",
    "cursorStyle",
    "fontSize",
    "fontName",
    "statusBarShowPath",
    "statusBarShowTime",
    "statusBarShowPaneInfo",
    "statusBarShowPorts",
    "statusBarShowConnection",
    "statusBarLeftOrder",
    "statusBarRightOrder",
    "statusBarHiddenSegments",
    "statusBarClockFormat",
    "statusBarPathStyle",
    "statusBarBranchMaxLength",
    "statusBarSeparators",
    "sidebarPosition",
    "workspaceBarPosition",
    "workspacesSlot",
    "sidebarDockColumn",
    "sidebarDefaultHidden",
    "tabOverflowMode",
    "verticalTabSide",
    "undoCloseSeconds",
    "keepClosedMinutes",
    "defaultTabType",
    "autoDetectContentType",
    "browserHomePage",
    "browserConfirmClose",
    "agentBrowserAccessEnabled",
    "agentBrowserMCPEnabled",
    "linkOpenMode",
    "disabledPluginIDs",
    "sidebarPluginOrder",
    "pluginSettings",
    "sidebarFontSize",
    "sidebarFontName",
    "appFontName",
    "useOneFontEverywhere",
    "sidebarTabBarPosition",
    "autoColorWorkspaces",
    "openWorkspaceEditorOnCreate",
    "openGroupEditorOnCreate",
    "newTabsJoinActiveGroup",
    "paneControlsVisibility",
    "highlightRecordingPane",
    "recordingStopAction",
    "recordingFileNameTemplate",
    "recordingIdleTimeLimit",
    "editorFontSize",
    "editorFontName",
    "editorTabSize",
    "editorInsertSpaces",
    "editorWordWrap",
    "editorLineNumbers",
    "editorMinimap",
    "editorFormatOnSave",
    "editorRulerColumn",
    "editorDetectIndentation",
    "editorRenderWhitespace",
    "editorBracketPairColors",
    "editorStickyScroll",
    "editorFontLigatures",
    "editorCursorStyle",
    "editorCursorBlinking",
    "editorAutosave",
    "editorReloadOnExternalChange",
    "editorShowStatusStrip",
    "editorTrimTrailingWhitespace",
    "editorInsertFinalNewline",
    "quickTerminalEnabled",
    "quickTerminalHotkey",
    "quickTerminalHeight",
    "quickTerminalHideOnResign",
    "agentJumpHotkey",
    "defaultProfile",
    "terminalShader",
    "defaultLinkTarget",
    "externalEditorPreset",
    "historyEnabled",
    "historyIgnorePattern",
    "historyRetentionDays",
    "historySearchShortcutEnabled",
    "agentCostTracking",
    "agentBudgetPerTask",
    "agentBudgetPerDay",
    "portNotificationsEnabled",
    "errorAgentButtonEnabled",
    "notifyMinCommandSeconds",
    "notificationGroupBursts",
    "notificationExpiryMinutes",
    "shortcutOverrides",
    "digitKeysSelect",
    "bookmarkDigitShortcuts",
    "agentRecovery",
    "resumeAgentsAfterQuit",
    "appIcon",
    "resumeAgentsImmediately",
    "continueInterruptedAgents",
];

/// Built-in plugins that start disabled, each once, so a user who enables
/// one keeps it enabled.
pub const DEFAULT_OFF_PLUGIN_IDS: [&str; 2] = ["kube", "1password"];
pub const AGENTS_PLUGIN_ID: &str = "agents";
/// The retired built-in agents list panel; saved layouts move to the Agents
/// plugin panel ([`AGENTS_PLUGIN_ID`]).
pub const RETIRED_AGENTS_PANEL_ID: &str = "agents.list";
pub const DEFAULT_HISTORY_IGNORE_PATTERN: &str = r"^\s|(?i)(token|secret|password|passwd|api_key|apikey)=";
pub const DEFAULT_RECORDING_TEMPLATE: &str = "{date}-{time}-{title}";
/// How many command palette recents are kept (`PaletteRanker.recentLimit`).
pub const PALETTE_RECENT_LIMIT: usize = 50;

const EXPLORER: &str = "file-tree-local";
const GIT_PANEL: &str = "git-panel";
const SIDEBAR: &str = "__sidebar";

/// `base`, else `base 2`, `base 3`, … : the first name not in `taken`.
pub fn unique_name(base: &str, taken: &HashSet<String>) -> String {
    if !taken.contains(base) {
        return base.to_string();
    }
    let mut n = 2;
    while taken.contains(&format!("{base} {n}")) {
        n += 1;
    }
    format!("{base} {n}")
}

// MARK: - AppSettings

/// The settings over `store`. Every setter writes the store and, when a
/// settings file is set, rewrites it (`settings.json`).
#[derive(Debug)]
pub struct AppSettings<S: SettingsStore> {
    store: S,
    settings_file: Option<PathBuf>,
    home: String,
    last_save_error: Option<String>,
}

macro_rules! bool_settings {
    ($($get:ident / $set:ident = $key:literal, $default:literal;)*) => {$(
        pub fn $get(&self) -> bool {
            self.bool_or($key, $default)
        }

        pub fn $set(&mut self, value: bool) {
            self.put($key, Value::Bool(value));
        }
    )*};
}

macro_rules! string_settings {
    ($($get:ident / $set:ident = $key:literal, $default:literal;)*) => {$(
        pub fn $get(&self) -> String {
            self.string($key).unwrap_or_else(|| $default.to_string())
        }

        pub fn $set(&mut self, value: &str) {
            self.put($key, Value::from(value));
        }
    )*};
}

/// A size read as `value > 0 ? value : default`.
macro_rules! size_settings {
    ($($get:ident / $set:ident = $key:literal, $default:literal;)*) => {$(
        pub fn $get(&self) -> f64 {
            let value = self.double($key);
            if value > 0.0 { value } else { $default }
        }

        pub fn $set(&mut self, value: f64) {
            self.put($key, json::num(value));
        }
    )*};
}

/// Swift's `object(forKey:) as? Int ?? default`.
macro_rules! int_settings {
    ($($get:ident / $set:ident = $key:literal, $default:literal;)*) => {$(
        pub fn $get(&self) -> i64 {
            self.object($key).as_ref().and_then(exact_integer).unwrap_or($default)
        }

        pub fn $set(&mut self, value: i64) {
            self.put($key, Value::from(value));
        }
    )*};
}

/// An `Int` enum: unset or unknown reads as the default.
macro_rules! int_choice_settings {
    ($($get:ident / $set:ident: $ty:ident = $key:literal, $default:ident;)*) => {$(
        pub fn $get(&self) -> $ty {
            if !self.has($key) {
                return $ty::$default;
            }
            $ty::from_raw(self.integer($key)).unwrap_or($ty::$default)
        }

        pub fn $set(&mut self, value: $ty) {
            self.put($key, Value::from(value.raw()));
        }
    )*};
}

/// A `String` enum: unset or unknown reads as the default.
macro_rules! str_choice_settings {
    ($($get:ident / $set:ident: $ty:ident = $key:literal, $default:ident;)*) => {$(
        pub fn $get(&self) -> $ty {
            self.string($key).and_then(|raw| $ty::from_raw(&raw)).unwrap_or($ty::$default)
        }

        pub fn $set(&mut self, value: $ty) {
            self.put($key, Value::from(value.raw()));
        }
    )*};
}

impl<S: SettingsStore> AppSettings<S> {
    /// Settings over `store` as they are. `settings_file` is where every change
    /// is mirrored (`~/.boo/settings.json`); `home` is the default folder.
    pub fn new(store: S, settings_file: Option<PathBuf>, home: impl Into<String>) -> Self {
        Self { store, settings_file, home: home.into(), last_save_error: None }
    }

    /// Starts as Swift's `AppSettings.init`: fills unset keys from the
    /// settings file, migrates old explorer and git keys into plugin settings,
    /// and disables the default-off plugins once.
    pub fn open(store: S, settings_file: Option<PathBuf>, home: impl Into<String>) -> Self {
        let mut settings = Self::new(store, settings_file, home);
        settings.load_from_file();
        settings.migrate_plugin_settings();
        settings.retire_sidebar_panel(RETIRED_AGENTS_PANEL_ID, AGENTS_PLUGIN_ID);
        settings.migrate_status_bar_layout();
        settings.apply_default_off_plugins();
        settings
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }

    pub fn into_store(self) -> S {
        self.store
    }

    pub fn settings_file(&self) -> Option<&Path> {
        self.settings_file.as_deref()
    }

    /// The error of the last failed settings file write, if the last one failed.
    pub fn last_save_error(&self) -> Option<&str> {
        self.last_save_error.as_deref()
    }

    // MARK: Raw access

    /// The stored value; `null` reads as unset.
    pub fn object(&self, key: &str) -> Option<Value> {
        self.store.get(key).filter(|value| !value.is_null())
    }

    pub fn has(&self, key: &str) -> bool {
        self.object(key).is_some()
    }

    /// Stores `value` and saves the settings file; `null` removes the key.
    pub fn put(&mut self, key: &str, value: Value) {
        self.put_quietly(key, value);
        let _ = self.save_to_file();
    }

    /// Stores without saving the settings file, as Swift's direct
    /// `UserDefaults.standard.set`.
    pub fn put_quietly(&mut self, key: &str, value: Value) {
        if value.is_null() {
            self.store.remove(key);
        } else {
            self.store.set(key, value);
        }
    }

    pub fn remove(&mut self, key: &str) {
        self.store.remove(key);
        let _ = self.save_to_file();
    }

    /// `bool(forKey:)` with a default for an unset key.
    pub fn bool_or(&self, key: &str, default: bool) -> bool {
        self.object(key).map_or(default, |value| coerce_bool(&value))
    }

    pub fn integer(&self, key: &str) -> i64 {
        self.object(key).map_or(0, |value| coerce_integer(&value))
    }

    pub fn double(&self, key: &str) -> f64 {
        self.object(key).map_or(0.0, |value| coerce_double(&value))
    }

    /// `string(forKey:)`: a string, or a number in its string form.
    pub fn string(&self, key: &str) -> Option<String> {
        match self.object(key)? {
            Value::String(s) => Some(s),
            Value::Number(n) => Some(json::number_string(&n)),
            _ => None,
        }
    }

    /// `stringArray(forKey:)`: None unless every item is a string.
    pub fn string_array(&self, key: &str) -> Option<Vec<String>> {
        self.object(key).as_ref().and_then(json::string_array)
    }

    fn strings(&self, key: &str) -> Vec<String> {
        self.string_array(key).unwrap_or_default()
    }

    // MARK: Theme

    string_settings! {
        theme_name / set_theme_name = "themeName", "Boo Dark";
        dark_theme_name / set_dark_theme_name = "darkThemeName", "Boo Dark";
        light_theme_name / set_light_theme_name = "lightThemeName", "Boo Light";
    }

    bool_settings! {
        translucent_terminals / set_translucent_terminals = "translucentTerminals", false;
    }

    int_choice_settings! {
        chrome_contrast / set_chrome_contrast: ChromeContrast = "chromeContrast", Balanced;
    }

    str_choice_settings! {
        interface_size / set_interface_size: InterfaceSize = "interfaceSize", Medium;
    }

    pub fn window_material(&self) -> WindowMaterial {
        WindowMaterial::from_stored(self.integer("windowMaterial"))
    }

    pub fn set_window_material(&mut self, value: WindowMaterial) {
        self.put("windowMaterial", Value::from(value.raw()));
    }

    /// The theme the app shows when it follows the system appearance.
    pub fn theme_for_appearance(&self, dark: bool) -> String {
        if dark {
            self.dark_theme_name()
        } else {
            self.light_theme_name()
        }
    }

    /// Whether the theme follows the system appearance (`autoTheme`).
    ///
    /// Unset, it is on until a theme is picked: with neither `autoTheme` nor
    /// `themeName` stored (a fresh install), Boo shows Boo Light or Boo Dark
    /// by the system appearance. A stored `themeName` without `autoTheme`
    /// (an explicit pick) keeps that theme, as the Swift app always did.
    pub fn auto_theme(&self) -> bool {
        self.object(keys::AUTO_THEME).map_or_else(|| !self.has(keys::THEME_NAME), |value| coerce_bool(&value))
    }

    pub fn set_auto_theme(&mut self, value: bool) {
        self.put(keys::AUTO_THEME, Value::Bool(value));
    }

    /// The stored value of `key`, or for a setting whose default depends on
    /// other settings (`autoTheme`), the value its getter reads. What a
    /// settings UI shows.
    pub fn effective_object(&self, key: &str) -> Option<Value> {
        match key {
            keys::AUTO_THEME => Some(Value::Bool(self.auto_theme())),
            keys::STATUS_BAR_LAYOUT => Some(self.status_bar_layout().to_value()),
            keys::SIDEBAR_LAYOUT => Some(self.sidebar_layout().to_value()),
            _ => self.object(key),
        }
    }

    /// With auto theme on, switches `themeName` to the dark or light theme;
    /// returns whether it changed. An unset `autoTheme` is stored as on
    /// first, so the `themeName` written here does not read as a pick.
    pub fn apply_system_appearance(&mut self, dark: bool) -> bool {
        if !self.auto_theme() {
            return false;
        }
        let target = self.theme_for_appearance(dark);
        if target == self.theme_name() {
            return false;
        }
        if !self.has(keys::AUTO_THEME) {
            self.put_quietly(keys::AUTO_THEME, Value::Bool(true));
        }
        self.set_theme_name(&target);
        true
    }

    /// The saved custom themes (`customThemesV2`), each a JSON object with
    /// at least a `name`. Unreadable data reads as none, as in Swift.
    pub fn custom_themes(&self) -> Vec<Value> {
        let Some(Value::Array(items)) = self.object(keys::CUSTOM_THEMES) else {
            return Vec::new();
        };
        if items.iter().all(|item| item.get("name").and_then(Value::as_str).is_some()) {
            items
        } else {
            Vec::new()
        }
    }

    pub fn set_custom_themes(&mut self, themes: Vec<Value>) {
        self.put(keys::CUSTOM_THEMES, Value::Array(themes));
    }

    fn custom_theme_names(&self) -> Vec<String> {
        let themes = self.custom_themes();
        themes.iter().filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string)).collect()
    }

    /// `base`, or `base 2`, … : a name no built-in or custom theme uses.
    pub fn unique_theme_name(&self, base: &str, built_in: &[&str]) -> String {
        let mut taken: HashSet<String> = built_in.iter().map(|s| s.to_string()).collect();
        taken.extend(self.custom_theme_names());
        unique_name(base, &taken)
    }

    /// Saves `theme` (a custom theme object) in place of `replacing`, or at
    /// the end, under a unique name; selects it and returns its name.
    pub fn save_custom_theme(&mut self, theme: Value, replacing: Option<&str>, built_in: &[&str]) -> String {
        let mut customs = self.custom_themes();
        let name_of = |theme: &Value| theme.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
        let insert_at = match replacing.and_then(|old| customs.iter().position(|t| name_of(t) == old)) {
            Some(index) => {
                customs.remove(index);
                index
            }
            None => customs.len(),
        };
        let mut taken: HashSet<String> = built_in.iter().map(|s| s.to_string()).collect();
        taken.extend(customs.iter().map(name_of));
        let name = unique_name(&name_of(&theme), &taken);
        let mut saved = theme;
        if let Value::Object(map) = &mut saved {
            map.insert("name".into(), Value::from(name.clone()));
        }
        customs.insert(insert_at.min(customs.len()), saved);
        self.set_custom_themes(customs);
        self.set_theme_name(&name);
        name
    }

    // MARK: Terminal and fonts

    int_choice_settings! {
        cursor_style / set_cursor_style: CursorStyle = "cursorStyle", Block;
    }

    size_settings! {
        font_size / set_font_size = "fontSize", 13.0;
        sidebar_font_size / set_sidebar_font_size = "sidebarFontSize", 12.0;
        editor_font_size / set_editor_font_size = "editorFontSize", 13.0;
        // `boo_plugin::style::Size::SIDEBAR_DEFAULT` (the GUI checks they agree).
        sidebar_width / set_sidebar_width = "sidebarWidth", 260.0;
        orchestrator_drawer_width / set_orchestrator_drawer_width = "orchestratorDrawerWidth", 420.0;
    }

    string_settings! {
        font_name / set_font_name = "fontName", "SF Mono";
        sidebar_font_name / set_sidebar_font_name = "sidebarFontName", "";
        app_font_name / set_app_font_name = "appFontName", "";
        editor_font_name / set_editor_font_name = "editorFontName", "SF Mono";
        terminal_shader / set_terminal_shader = "terminalShader", "";
        file_editor_command / set_file_editor_command = "fileEditorCommand", "";
    }

    bool_settings! {
        use_one_font_everywhere / set_use_one_font_everywhere = "useOneFontEverywhere", false;
        // Swift always blinks (Ghostty's `cursor-style-blink`); the Rust port lets it be turned off.
        cursor_blink / set_cursor_blink = "cursorBlink", true;
    }

    pub fn terminal_font(&self) -> Font {
        Font { name: self.font_name(), size: self.font_size() }
    }

    /// The editor font; its name is the terminal's while one font is used everywhere.
    pub fn editor_font(&self) -> Font {
        Font { name: self.effective_editor_font_name(), size: self.editor_font_size() }
    }

    pub fn sidebar_font(&self) -> Font {
        Font { name: self.effective_sidebar_font_name(), size: self.sidebar_font_size() }
    }

    pub fn effective_editor_font_name(&self) -> String {
        if self.use_one_font_everywhere() {
            self.font_name()
        } else {
            self.editor_font_name()
        }
    }

    pub fn effective_sidebar_font_name(&self) -> String {
        if self.use_one_font_everywhere() {
            self.font_name()
        } else {
            self.sidebar_font_name()
        }
    }

    pub fn effective_app_font_name(&self) -> String {
        if self.use_one_font_everywhere() {
            self.font_name()
        } else {
            self.app_font_name()
        }
    }

    // MARK: Explorer (plugin settings of `file-tree-local`)

    pub fn show_hidden_files(&self) -> bool {
        self.plugin_bool(EXPLORER, "showHiddenFiles", false)
    }

    pub fn set_show_hidden_files(&mut self, value: bool) {
        self.set_plugin_setting(EXPLORER, "showHiddenFiles", Value::Bool(value));
    }

    pub fn explorer_icons_enabled(&self) -> bool {
        self.plugin_bool(EXPLORER, "showIcons", true)
    }

    pub fn set_explorer_icons_enabled(&mut self, value: bool) {
        self.set_plugin_setting(EXPLORER, "showIcons", Value::Bool(value));
    }

    pub fn explorer_show_filter_bar(&self) -> bool {
        self.plugin_bool(EXPLORER, "showFilterBar", true)
    }

    pub fn explorer_git_decorations(&self) -> bool {
        self.plugin_bool(EXPLORER, "gitDecorations", true)
    }

    pub fn explorer_dim_ignored(&self) -> bool {
        self.plugin_bool(EXPLORER, "dimIgnored", true)
    }

    pub fn explorer_show_navigation_bar(&self) -> bool {
        self.plugin_bool(EXPLORER, "showNavigationBar", true)
    }

    pub fn explorer_sticky_folders(&self) -> bool {
        self.plugin_bool(EXPLORER, "stickyFolders", true)
    }

    pub fn explorer_follow_terminal(&self) -> bool {
        self.plugin_bool(EXPLORER, "followTerminal", true)
    }

    pub fn explorer_navigation_mode(&self) -> ExplorerNavigationMode {
        ExplorerNavigationMode::from_raw(&self.plugin_string(EXPLORER, "navigationMode", "browse"))
            .unwrap_or(ExplorerNavigationMode::Browse)
    }

    // MARK: Layout

    bool_settings! {
        tmux_leader_preset / set_tmux_leader_preset = "tmuxLeaderPreset", false;
        debug_logging / set_debug_logging = "debugLogging", false;
        quick_terminal_enabled / set_quick_terminal_enabled = "quickTerminalEnabled", true;
        quick_terminal_hide_on_resign / set_quick_terminal_hide_on_resign = "quickTerminalHideOnResign", true;
        sidebar_default_hidden / set_sidebar_default_hidden = "sidebarDefaultHidden", false;
        sidebar_global_state / set_sidebar_global_state = "sidebarGlobalState", false;
        auto_color_workspaces / set_auto_color_workspaces = "autoColorWorkspaces", false;
        open_workspace_editor_on_create / set_open_workspace_editor_on_create = "openWorkspaceEditorOnCreate", true;
        open_group_editor_on_create / set_open_group_editor_on_create = "openGroupEditorOnCreate", true;
        new_tabs_join_active_group / set_new_tabs_join_active_group = "newTabsJoinActiveGroup", true;
    }

    int_choice_settings! {
        sidebar_position / set_sidebar_position: SidebarPosition = "sidebarPosition", Right;
        workspace_bar_position / set_workspace_bar_position: WorkspaceBarPosition = "workspaceBarPosition", Top;
        tab_overflow_mode / set_tab_overflow_mode: TabOverflowMode = "tabOverflowMode", Scroll;
        vertical_tab_side / set_vertical_tab_side: VerticalTabSide = "verticalTabSide", Left;
        new_tab_cwd_mode / set_new_tab_cwd_mode: NewTabCwdMode = "newTabCwdMode", SamePath;
        pane_controls_visibility / set_pane_controls_visibility: PaneControlsVisibility = "paneControlsVisibility", Hover;
    }

    str_choice_settings! {
        sidebar_tab_bar_position / set_sidebar_tab_bar_position: SidebarTabBarPosition = "sidebarTabBarPosition", Bottom;
    }

    /// Where the workspace list lives; unset or unknown reads as the title
    /// bar, the retired rail as the sidebar panel.
    pub fn workspaces_slot(&self) -> WorkspacesSlot {
        match self.string("workspacesSlot").as_deref() {
            Some("rail") => WorkspacesSlot::Sidebar,
            raw => raw.and_then(WorkspacesSlot::from_raw).unwrap_or(WorkspacesSlot::Titlebar),
        }
    }

    pub fn set_workspaces_slot(&mut self, value: WorkspacesSlot) {
        self.put("workspacesSlot", Value::from(value.raw()));
    }

    int_settings! {
        // Where the sidebar island docks: 0 at its `sidebarPosition` edge, k
        // after the k-th full-height pane column boundary from the left.
        sidebar_dock_column / set_sidebar_dock_column = "sidebarDockColumn", 0;
    }

    string_settings! {
        default_main_page / set_default_main_page = "defaultMainPage", "";
        quick_terminal_hotkey / set_quick_terminal_hotkey = "quickTerminalHotkey", "opt+space";
        agent_jump_hotkey / set_agent_jump_hotkey = "agentJumpHotkey", "";
        sync_folder / set_sync_folder = "syncFolder", "";
    }

    /// The folder new windows open in; the home folder when unset.
    pub fn default_folder(&self) -> String {
        self.string("defaultFolder").unwrap_or_else(|| self.home.clone())
    }

    pub fn set_default_folder(&mut self, value: &str) {
        self.put("defaultFolder", Value::from(value));
    }

    /// Always comfortable: compact was removed.
    pub fn sidebar_density(&self) -> SidebarDensity {
        SidebarDensity::Comfortable
    }

    /// The global layout with a workspace's overrides applied.
    pub fn effective_settings(
        &self,
        workspace: Option<&WorkspaceSettings>,
    ) -> EffectiveSettings<SidebarPosition, TabOverflowMode> {
        EffectiveSettings::resolve(workspace, self.sidebar_position(), self.tab_overflow_mode())
    }

    /// The side vertical tabs sit on: the workspace's own, else the global one.
    pub fn effective_vertical_tab_side(&self, workspace: Option<&WorkspaceSettings>) -> VerticalTabSide {
        workspace
            .and_then(|w| w.vertical_tab_side)
            .and_then(|raw| VerticalTabSide::try_from(raw).ok())
            .unwrap_or_else(|| self.vertical_tab_side())
    }

    /// Fraction of the screen height, 0.2 to 0.9; 0.4 when unset.
    pub fn quick_terminal_height(&self) -> f64 {
        let value = self.double("quickTerminalHeight");
        if value > 0.0 {
            value.clamp(0.2, 0.9)
        } else {
            0.4
        }
    }

    pub fn set_quick_terminal_height(&mut self, value: f64) {
        self.put("quickTerminalHeight", json::num(value.clamp(0.2, 0.9)));
    }

    /// Saves the sidebar's visibility and width as the defaults for new
    /// windows; writes the file once, and only when one changed.
    pub fn remember_sidebar_defaults(&mut self, hidden: Option<bool>, width: Option<f64>) {
        let mut changed = false;
        if let Some(hidden) = hidden.filter(|h| *h != self.sidebar_default_hidden()) {
            self.put_quietly("sidebarDefaultHidden", Value::Bool(hidden));
            changed = true;
        }
        if let Some(width) = width.filter(|w| *w > 0.0 && (self.sidebar_width() - w).abs() > 0.001) {
            self.put_quietly("sidebarWidth", json::num(width));
            changed = true;
        }
        if changed {
            let _ = self.save_to_file();
        }
    }

    /// Seconds a closed tab can be reopened, 0 to 60; 10 when unset.
    pub fn undo_close_seconds(&self) -> i64 {
        if !self.has("undoCloseSeconds") {
            return 10;
        }
        self.integer("undoCloseSeconds").clamp(0, 60)
    }

    pub fn set_undo_close_seconds(&mut self, value: i64) {
        self.put("undoCloseSeconds", Value::from(value.clamp(0, 60)));
    }

    /// Minutes a closed tab or workspace stays in Recently Closed, 0 to 60;
    /// 0 keeps it until Boo quits. 10 when unset.
    pub fn keep_closed_minutes(&self) -> i64 {
        if !self.has("keepClosedMinutes") {
            return 10;
        }
        self.integer("keepClosedMinutes").clamp(0, 60)
    }

    pub fn set_keep_closed_minutes(&mut self, value: i64) {
        self.put("keepClosedMinutes", Value::from(value.clamp(0, 60)));
    }

    /// How long a recently closed item lives, in seconds; `None` until quit.
    pub fn closed_items_lifetime(&self) -> Option<u64> {
        match self.keep_closed_minutes() {
            0 => None,
            minutes => Some(minutes as u64 * 60),
        }
    }

    /// The stored scope, else the one the old per-workspace toggle implies.
    pub fn sidebar_state_scope(&self) -> SidebarStateScope {
        if let Some(scope) = self.string("sidebarStateScope").and_then(|raw| SidebarStateScope::from_raw(&raw)) {
            return scope;
        }
        if self.bool_or("sidebarPerWorkspaceState", false) {
            SidebarStateScope::Workspace
        } else {
            SidebarStateScope::Window
        }
    }

    /// Also keeps the old `sidebarPerWorkspaceState` toggle in step.
    pub fn set_sidebar_state_scope(&mut self, scope: SidebarStateScope) {
        self.put_quietly("sidebarPerWorkspaceState", Value::Bool(scope != SidebarStateScope::Window));
        self.put("sidebarStateScope", Value::from(scope.raw()));
    }

    pub fn sidebar_per_workspace_state(&self) -> bool {
        self.sidebar_state_scope() != SidebarStateScope::Window
    }

    /// Unchanged values leave the scope alone (a tab scope stays a tab scope).
    pub fn set_sidebar_per_workspace_state(&mut self, value: bool) {
        if value == self.sidebar_per_workspace_state() {
            return;
        }
        self.set_sidebar_state_scope(if value { SidebarStateScope::Workspace } else { SidebarStateScope::Window });
    }

    // MARK: Profiles and links

    /// The global default profile; None when unset or empty.
    pub fn default_profile(&self) -> Option<String> {
        self.string("defaultProfile").filter(|name| !name.is_empty())
    }

    pub fn set_default_profile(&mut self, name: Option<&str>) {
        self.put("defaultProfile", Value::from(name.unwrap_or_default()));
    }

    str_choice_settings! {
        default_link_target / set_default_link_target: LinkTarget = "defaultLinkTarget", Editor;
        external_editor_preset / set_external_editor_preset: ExternalEditorPreset = "externalEditorPreset", Vscode;
    }

    string_settings! {
        external_editor_template / set_external_editor_template = "externalEditorTemplate", "";
    }

    // MARK: History

    bool_settings! {
        history_enabled / set_history_enabled = "historyEnabled", true;
        history_search_shortcut_enabled / set_history_search_shortcut_enabled = "historySearchShortcutEnabled", true;
    }

    pub fn history_ignore_pattern(&self) -> String {
        self.string("historyIgnorePattern").unwrap_or_else(|| DEFAULT_HISTORY_IGNORE_PATTERN.to_string())
    }

    pub fn set_history_ignore_pattern(&mut self, value: &str) {
        self.put("historyIgnorePattern", Value::from(value));
    }

    /// 365 when unset; 0 keeps history forever.
    pub fn history_retention_days(&self) -> i64 {
        if self.has("historyRetentionDays") {
            self.integer("historyRetentionDays")
        } else {
            365
        }
    }

    pub fn set_history_retention_days(&mut self, value: i64) {
        self.put("historyRetentionDays", Value::from(value.max(0)));
    }

    // MARK: Agents and notifications

    bool_settings! {
        agent_cost_tracking / set_agent_cost_tracking = "agentCostTracking", false;
        port_notifications_enabled / set_port_notifications_enabled = "portNotificationsEnabled", true;
        error_agent_button_enabled / set_error_agent_button_enabled = "errorAgentButtonEnabled", true;
        activity_notifications_enabled / set_activity_notifications_enabled = "activityNotificationsEnabled", true;
        notification_group_bursts / set_notification_group_bursts = "notificationGroupBursts", true;
        notify_agent_needs_input / set_notify_agent_needs_input = "notifyAgentNeedsInput", true;
        notify_agent_done / set_notify_agent_done = "notifyAgentDone", true;
        notify_agent_error / set_notify_agent_error = "notifyAgentError", true;
        notify_sound / set_notify_sound = "notifySound", true;
        notify_dock_badge / set_notify_dock_badge = "notifyDockBadge", true;
        notify_only_when_away / set_notify_only_when_away = "notifyOnlyWhenAway", false;
        resume_agents_after_quit / set_resume_agents_after_quit = "resumeAgentsAfterQuit", false;
        resume_agents_immediately / set_resume_agents_immediately = "resumeAgentsImmediately", true;
        continue_interrupted_agents / set_continue_interrupted_agents = "continueInterruptedAgents", false;
        secure_keyboard_entry / set_secure_keyboard_entry = "secureKeyboardEntry", false;
        // macOS: Ctrl+1..9 jump to bookmarks; off leaves Ctrl+digit to Spaces and programs.
        bookmark_digit_shortcuts / set_bookmark_digit_shortcuts = "bookmarkDigitShortcuts", true;
    }

    /// Whether terminals run in the background `boo-ptyd` server, so they
    /// outlive the app (default on where unix sockets exist).
    pub fn persistent_terminals(&self) -> bool {
        self.bool_or("persistentTerminals", cfg!(unix))
    }

    pub fn set_persistent_terminals(&mut self, value: bool) {
        self.put("persistentTerminals", Value::Bool(value));
    }

    string_settings! {
        // A full ntfy topic URL (https://ntfy.sh/my-topic); empty turns push off.
        ntfy_url / set_ntfy_url = "ntfyUrl", "";
    }

    int_settings! {
        notify_min_command_seconds / set_notify_min_command_seconds = "notifyMinCommandSeconds", 10;
        notification_expiry_minutes / set_notification_expiry_minutes = "notificationExpiryMinutes", 15;
    }

    fn positive_double(&self, key: &str) -> Option<f64> {
        Some(self.double(key)).filter(|value| *value > 0.0)
    }

    /// None when unset or not positive.
    pub fn agent_budget_per_task(&self) -> Option<f64> {
        self.positive_double("agentBudgetPerTask")
    }

    pub fn set_agent_budget_per_task(&mut self, value: Option<f64>) {
        self.put("agentBudgetPerTask", json::num(value.unwrap_or(0.0)));
    }

    pub fn agent_budget_per_day(&self) -> Option<f64> {
        self.positive_double("agentBudgetPerDay")
    }

    pub fn set_agent_budget_per_day(&mut self, value: Option<f64>) {
        self.put("agentBudgetPerDay", json::num(value.unwrap_or(0.0)));
    }

    str_choice_settings! {
        agent_recovery / set_agent_recovery: AgentRecoveryMode = "agentRecovery", Resume;
        app_icon / set_app_icon: AppIconStyle = "appIcon", Dark;
        digit_keys_select / set_digit_keys_select: DigitKeysSelect = "digitKeysSelect", Auto;
    }

    /// The remote control port, 1024 to 65535; 8899 otherwise.
    pub fn remote_control_port(&self) -> i64 {
        let value = self.integer("remoteControlPort");
        if (1024..=65535).contains(&value) {
            value
        } else {
            8899
        }
    }

    pub fn set_remote_control_port(&mut self, value: i64) {
        self.put("remoteControlPort", Value::from(value));
    }

    /// Not saved to the settings file.
    pub fn welcome_shown(&self) -> bool {
        self.bool_or(keys::WELCOME_SHOWN, false)
    }

    pub fn set_welcome_shown(&mut self, value: bool) {
        self.put_quietly(keys::WELCOME_SHOWN, Value::Bool(value));
    }

    pub fn shortcut_overrides(&self) -> BTreeMap<String, String> {
        let Some(Value::Object(map)) = self.object("shortcutOverrides") else {
            return BTreeMap::new();
        };
        map.iter()
            .map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
            .collect::<Option<_>>()
            .unwrap_or_default()
    }

    pub fn set_shortcut_overrides(&mut self, overrides: &BTreeMap<String, String>) {
        let map: Map<String, Value> = overrides.iter().map(|(k, v)| (k.clone(), Value::from(v.clone()))).collect();
        self.put("shortcutOverrides", Value::Object(map));
    }

    /// Recent command palette entries, newest first. Not saved to the file.
    pub fn palette_recents(&self) -> Vec<String> {
        self.strings(keys::PALETTE_RECENTS)
    }

    pub fn set_palette_recents(&mut self, recents: &[String]) {
        let kept = &recents[..recents.len().min(PALETTE_RECENT_LIMIT)];
        self.put_quietly(keys::PALETTE_RECENTS, Value::from(kept.to_vec()));
    }

    // MARK: Scrollback and tmux

    bool_settings! {
        restore_scrollback / set_restore_scrollback = "restoreScrollback", true;
        tmux_integration / set_tmux_integration = "tmuxIntegration", true;
        tmux_auto_unpause / set_tmux_auto_unpause = "tmuxAutoUnpause", false;
        tmux_external_windows_in_background / set_tmux_external_windows_in_background =
            "tmuxExternalWindowsInBackground", true;
        tmux_mirror_paste_buffer / set_tmux_mirror_paste_buffer = "tmuxMirrorPasteBuffer", false;
        tmux_reattach_on_launch / set_tmux_reattach_on_launch = "tmuxReattachOnLaunch", false;
    }

    int_settings! {
        tmux_history_lines / set_tmux_history_lines = "tmuxHistoryLines", 1000;
        tmux_pause_after_seconds / set_tmux_pause_after_seconds = "tmuxPauseAfterSeconds", 0;
        tmux_attach_window_limit / set_tmux_attach_window_limit = "tmuxAttachWindowLimit", 10;
    }

    /// Never while tmux integration is off; else the stored mode, or ask.
    pub fn tmux_mode(&self) -> TmuxMode {
        if !self.tmux_integration() {
            return TmuxMode::Never;
        }
        self.string("tmuxMode").and_then(|raw| TmuxMode::from_raw(&raw)).unwrap_or(TmuxMode::Ask)
    }

    pub fn set_tmux_mode(&mut self, mode: TmuxMode) {
        self.put("tmuxMode", Value::from(mode.raw()));
    }

    // MARK: Recording and content

    bool_settings! {
        highlight_recording_pane / set_highlight_recording_pane = "highlightRecordingPane", true;
        auto_detect_content_type / set_auto_detect_content_type = "autoDetectContentType", true;
        browser_persistent_website_data_enabled / set_browser_persistent_website_data_enabled =
            "browserPersistentWebsiteDataEnabled", false;
        agent_browser_access_enabled / set_agent_browser_access_enabled = "agentBrowserAccessEnabled", true;
        agent_browser_mcp_enabled / set_agent_browser_mcp_enabled = "agentBrowserMCPEnabled", false;
        browser_confirm_close / set_browser_confirm_close = "browserConfirmClose", true;
        browser_history_enabled / set_browser_history_enabled = "browserHistoryEnabled", true;
    }

    int_choice_settings! {
        recording_stop_action / set_recording_stop_action: RecordingStopAction = "recordingStopAction", Toast;
    }

    str_choice_settings! {
        default_tab_type / set_default_tab_type: ContentType = "defaultTabType", Terminal;
        markdown_open_mode / set_markdown_open_mode: MarkdownOpenMode = "markdownOpenMode", Preview;
        link_open_mode / set_link_open_mode: LinkOpenMode = "linkOpenMode", BrowserTab;
    }

    string_settings! {
        recordings_folder / set_recordings_folder = "recordingsFolder", "";
        browser_home_page / set_browser_home_page = "browserHomePage", "https://google.com";
    }

    /// Hands `browserHomePage` to `content::new_tab_url`. Call after opening
    /// the settings and after changing the home page.
    pub fn publish_new_tab_url(&self) {
        content::set_new_tab_url(&self.browser_home_page());
    }

    /// A blank template reads as the default `{date}-{time}-{title}`.
    pub fn recording_file_name_template(&self) -> String {
        let raw = self.string("recordingFileNameTemplate").unwrap_or_default();
        if raw.trim_matches([' ', '\t']).is_empty() {
            DEFAULT_RECORDING_TEMPLATE.to_string()
        } else {
            raw
        }
    }

    pub fn set_recording_file_name_template(&mut self, value: &str) {
        self.put("recordingFileNameTemplate", Value::from(value));
    }

    /// Seconds of idle time kept in a recording; 2 when unset, never negative.
    pub fn recording_idle_time_limit(&self) -> f64 {
        if self.has("recordingIdleTimeLimit") {
            self.double("recordingIdleTimeLimit").max(0.0)
        } else {
            2.0
        }
    }

    pub fn set_recording_idle_time_limit(&mut self, value: f64) {
        self.put("recordingIdleTimeLimit", json::num(value.max(0.0)));
    }

    pub fn browser_history_limit(&self) -> i64 {
        let value = self.integer("browserHistoryLimit");
        if value > 0 {
            value
        } else {
            5000
        }
    }

    pub fn set_browser_history_limit(&mut self, value: i64) {
        self.put("browserHistoryLimit", Value::from(value));
    }

    // MARK: Editor

    bool_settings! {
        editor_insert_spaces / set_editor_insert_spaces = "editorInsertSpaces", true;
        editor_word_wrap / set_editor_word_wrap = "editorWordWrap", false;
        editor_line_numbers / set_editor_line_numbers = "editorLineNumbers", true;
        editor_minimap / set_editor_minimap = "editorMinimap", false;
        editor_format_on_save / set_editor_format_on_save = "editorFormatOnSave", false;
        editor_detect_indentation / set_editor_detect_indentation = "editorDetectIndentation", true;
        editor_bracket_pair_colors / set_editor_bracket_pair_colors = "editorBracketPairColors", true;
        editor_sticky_scroll / set_editor_sticky_scroll = "editorStickyScroll", false;
        editor_font_ligatures / set_editor_font_ligatures = "editorFontLigatures", false;
        editor_cursor_blinking / set_editor_cursor_blinking = "editorCursorBlinking", true;
        editor_reload_on_external_change / set_editor_reload_on_external_change =
            "editorReloadOnExternalChange", true;
        editor_show_status_strip / set_editor_show_status_strip = "editorShowStatusStrip", true;
        editor_trim_trailing_whitespace / set_editor_trim_trailing_whitespace = "editorTrimTrailingWhitespace", false;
        editor_insert_final_newline / set_editor_insert_final_newline = "editorInsertFinalNewline", false;
    }

    str_choice_settings! {
        editor_render_whitespace / set_editor_render_whitespace: EditorRenderWhitespace =
            "editorRenderWhitespace", Selection;
        editor_cursor_style / set_editor_cursor_style: EditorCursorStyle = "editorCursorStyle", Line;
        editor_autosave / set_editor_autosave: EditorAutosave = "editorAutosave", Off;
    }

    pub fn editor_tab_size(&self) -> i64 {
        let value = self.integer("editorTabSize");
        if value > 0 {
            value
        } else {
            4
        }
    }

    pub fn set_editor_tab_size(&mut self, value: i64) {
        self.put("editorTabSize", Value::from(value));
    }

    /// 0: no ruler.
    pub fn editor_ruler_column(&self) -> i64 {
        self.integer("editorRulerColumn")
    }

    pub fn set_editor_ruler_column(&mut self, value: i64) {
        self.put("editorRulerColumn", Value::from(value));
    }

    // MARK: Status bar

    bool_settings! {
        status_bar_show_path / set_status_bar_show_path = "statusBarShowPath", true;
        status_bar_separators / set_status_bar_separators = "statusBarSeparators", true;
    }

    int_choice_settings! {
        status_bar_clock_format / set_status_bar_clock_format: StatusBarClockFormat =
            "statusBarClockFormat", HoursMinutes;
        status_bar_path_style / set_status_bar_path_style: StatusBarPathStyle = "statusBarPathStyle", Abbreviated;
    }

    /// Kept in the git panel's plugin settings.
    pub fn status_bar_show_git_branch(&self) -> bool {
        self.plugin_bool(GIT_PANEL, "showBranch", true)
    }

    pub fn set_status_bar_show_git_branch(&mut self, value: bool) {
        self.set_plugin_setting(GIT_PANEL, "showBranch", Value::Bool(value));
    }

    /// Longest branch name shown; 20 when unset. The setter clamps to 4…80.
    pub fn status_bar_branch_max_length(&self) -> i64 {
        let value = self.integer("statusBarBranchMaxLength");
        if value > 0 {
            value
        } else {
            20
        }
    }

    pub fn set_status_bar_branch_max_length(&mut self, value: i64) {
        self.put("statusBarBranchMaxLength", Value::from(value.clamp(4, 80)));
    }

    /// Segment order and visibility (`statusBarLayout`). Before the first
    /// save it reads the older keys the Swift app writes.
    pub fn status_bar_layout(&self) -> Layout {
        self.object(keys::STATUS_BAR_LAYOUT)
            .and_then(|value| Layout::from_value(&value))
            .unwrap_or_else(|| self.legacy_status_bar_layout())
    }

    /// The global sidebar column (`sidebarLayout`): the switcher, the main
    /// panel and the islands kept open. A workspace may override it.
    pub fn sidebar_layout(&self) -> crate::sidebar_layout::SidebarLayout {
        self.object(keys::SIDEBAR_LAYOUT)
            .and_then(|value| crate::sidebar_layout::SidebarLayout::from_value(&value))
            .unwrap_or_default()
    }

    pub fn set_sidebar_layout(&mut self, layout: &crate::sidebar_layout::SidebarLayout) {
        self.put(keys::SIDEBAR_LAYOUT, layout.to_value());
    }

    pub fn set_status_bar_layout(&mut self, layout: &Layout) {
        self.put(keys::STATUS_BAR_LAYOUT, layout.to_value());
    }

    fn update_status_bar_layout(&mut self, change: impl FnOnce(&mut Layout)) {
        let mut layout = self.status_bar_layout();
        change(&mut layout);
        self.set_status_bar_layout(&layout);
    }

    /// The layout the older keys describe: both orders, the hidden list and
    /// each built-in segment's own toggle (`path` the explorer's `showPath`).
    fn legacy_status_bar_layout(&self) -> Layout {
        let mut hidden = self.strings("statusBarHiddenSegments");
        let mut hide = |id: &str, shown: bool| {
            if !shown && !hidden.iter().any(|s| s == id) {
                hidden.push(id.to_string());
            }
        };
        hide("path", self.plugin_bool(EXPLORER, "showPath", true));
        hide("git-branch", self.status_bar_show_git_branch());
        for id in ["time", "pane-info", "ports", "environment"] {
            if let Some(key) = Self::segment_toggle(id) {
                hide(id, self.bool_or(key, true));
            }
        }
        Layout { left: self.strings("statusBarLeftOrder"), right: self.strings("statusBarRightOrder"), hidden }
    }

    /// Writes `statusBarLayout` from the older keys once, when they differ
    /// from the default. The older keys stay as they are.
    fn migrate_status_bar_layout(&mut self) {
        if self.has(keys::STATUS_BAR_LAYOUT) {
            return;
        }
        let legacy = self.legacy_status_bar_layout();
        if legacy != Layout::default() {
            self.put_quietly(keys::STATUS_BAR_LAYOUT, legacy.to_value());
        }
    }

    pub fn status_bar_show_time(&self) -> bool {
        !self.is_status_bar_segment_hidden("time")
    }

    pub fn set_status_bar_show_time(&mut self, value: bool) {
        self.set_status_bar_segment("time", !value);
    }

    pub fn status_bar_show_pane_info(&self) -> bool {
        !self.is_status_bar_segment_hidden("pane-info")
    }

    pub fn set_status_bar_show_pane_info(&mut self, value: bool) {
        self.set_status_bar_segment("pane-info", !value);
    }

    pub fn status_bar_show_ports(&self) -> bool {
        !self.is_status_bar_segment_hidden("ports")
    }

    pub fn set_status_bar_show_ports(&mut self, value: bool) {
        self.set_status_bar_segment("ports", !value);
    }

    pub fn status_bar_show_connection(&self) -> bool {
        !self.is_status_bar_segment_hidden("environment")
    }

    pub fn set_status_bar_show_connection(&mut self, value: bool) {
        self.set_status_bar_segment("environment", !value);
    }

    pub fn status_bar_left_order(&self) -> Vec<String> {
        self.status_bar_layout().left
    }

    pub fn set_status_bar_left_order(&mut self, ids: &[String]) {
        self.update_status_bar_layout(|layout| layout.left = ids.to_vec());
    }

    pub fn status_bar_right_order(&self) -> Vec<String> {
        self.status_bar_layout().right
    }

    pub fn set_status_bar_right_order(&mut self, ids: &[String]) {
        self.update_status_bar_layout(|layout| layout.right = ids.to_vec());
    }

    /// Hidden segments that have no toggle of their own (plugin segments),
    /// as the Swift app keeps them.
    pub fn status_bar_hidden_segments(&self) -> Vec<String> {
        let layout = self.status_bar_layout();
        layout.hidden.into_iter().filter(|id| Self::segment_toggle(id).is_none()).collect()
    }

    /// Replaces the hidden segments that have no toggle of their own.
    pub fn set_status_bar_hidden_segments(&mut self, ids: &[String]) {
        self.update_status_bar_layout(|layout| {
            layout.hidden.retain(|id| Self::segment_toggle(id).is_some());
            for id in ids {
                layout.set_hidden(id, true);
            }
        });
    }

    /// The key of a built-in segment's own toggle in the older layout.
    fn segment_toggle(id: &str) -> Option<&'static str> {
        match id {
            "time" => Some("statusBarShowTime"),
            "pane-info" => Some("statusBarShowPaneInfo"),
            "ports" => Some("statusBarShowPorts"),
            "environment" => Some("statusBarShowConnection"),
            _ => None,
        }
    }

    pub fn is_status_bar_segment_hidden(&self, id: &str) -> bool {
        self.status_bar_layout().is_hidden(id)
    }

    pub fn set_status_bar_segment(&mut self, id: &str, hidden: bool) {
        self.update_status_bar_layout(|layout| layout.set_hidden(id, hidden));
    }

    /// Saves both sides at once.
    pub fn set_status_bar_order(&mut self, left: &[String], right: &[String]) {
        self.update_status_bar_layout(|layout| {
            layout.set_order(status_layout::Arrangement { left: left.to_vec(), right: right.to_vec() })
        });
    }

    /// Back to the default order with every segment shown.
    pub fn reset_status_bar_layout(&mut self) {
        self.set_status_bar_layout(&Layout::default());
    }

    // MARK: Plugins

    pub fn disabled_plugin_ids(&self) -> Vec<String> {
        self.strings(keys::DISABLED_PLUGIN_IDS)
    }

    pub fn set_disabled_plugin_ids(&mut self, ids: &[String]) {
        self.put(keys::DISABLED_PLUGIN_IDS, Value::from(ids.to_vec()));
    }

    pub fn is_plugin_enabled(&self, id: &str) -> bool {
        !self.disabled_plugin_ids().iter().any(|d| d == id)
    }

    pub fn set_plugin_enabled(&mut self, id: &str, enabled: bool) {
        if enabled == self.is_plugin_enabled(id) {
            return;
        }
        let mut ids: Vec<String> = self.disabled_plugin_ids().into_iter().filter(|d| d != id).collect();
        if !enabled {
            ids.push(id.to_string());
        }
        self.set_disabled_plugin_ids(&ids);
    }

    pub fn agents_enabled(&self) -> bool {
        self.is_plugin_enabled(AGENTS_PLUGIN_ID)
    }

    pub fn set_agents_enabled(&mut self, enabled: bool) {
        self.set_plugin_enabled(AGENTS_PLUGIN_ID, enabled);
    }

    /// Plugin ids in sidebar tab order (`sidebarPluginOrder`).
    pub fn sidebar_tab_order(&self) -> Vec<String> {
        self.strings(keys::SIDEBAR_PLUGIN_ORDER)
    }

    pub fn set_sidebar_tab_order(&mut self, ids: &[String]) {
        self.put(keys::SIDEBAR_PLUGIN_ORDER, Value::from(ids.to_vec()));
    }

    /// Every plugin's settings by plugin id, each an object. Read as Swift's
    /// `as? [String: [String: Any]]`: one non-object entry empties it all.
    pub fn plugin_settings(&self) -> Map<String, Value> {
        match self.object(keys::PLUGIN_SETTINGS) {
            Some(Value::Object(map)) if map.values().all(Value::is_object) => map,
            _ => Map::new(),
        }
    }

    /// Stores without saving the file, as Swift's `pluginSettingsDict` setter.
    pub fn set_plugin_settings(&mut self, all: Map<String, Value>) {
        self.put_quietly(keys::PLUGIN_SETTINGS, Value::Object(all));
    }

    /// One plugin's settings.
    pub fn plugin_settings_for(&self, plugin_id: &str) -> Map<String, Value> {
        match self.plugin_settings().remove(plugin_id) {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        }
    }

    pub fn plugin_value(&self, plugin_id: &str, key: &str) -> Option<Value> {
        self.plugin_settings_for(plugin_id).remove(key)
    }

    pub fn plugin_bool(&self, plugin_id: &str, key: &str, default: bool) -> bool {
        self.plugin_value(plugin_id, key).as_ref().and_then(json::swift_bool).unwrap_or(default)
    }

    pub fn plugin_string(&self, plugin_id: &str, key: &str, default: &str) -> String {
        match self.plugin_value(plugin_id, key) {
            Some(Value::String(s)) => s,
            _ => default.to_string(),
        }
    }

    pub fn plugin_double(&self, plugin_id: &str, key: &str, default: f64) -> f64 {
        self.plugin_value(plugin_id, key).and_then(|v| v.as_f64()).unwrap_or(default)
    }

    /// Sets one plugin setting and saves the file.
    pub fn set_plugin_setting(&mut self, plugin_id: &str, key: &str, value: Value) {
        let mut all = self.plugin_settings();
        let mut plugin = match all.remove(plugin_id) {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        plugin.insert(key.to_string(), value);
        all.insert(plugin_id.to_string(), Value::Object(plugin));
        self.set_plugin_settings(all);
        let _ = self.save_to_file();
    }

    fn sidebar_value(&self, key: &str) -> Option<Value> {
        self.plugin_value(SIDEBAR, key)
    }

    /// Section heights by section id.
    pub fn sidebar_section_heights(&self) -> BTreeMap<String, f64> {
        let Some(Value::Object(map)) = self.sidebar_value("sectionHeights") else {
            return BTreeMap::new();
        };
        map.iter().map(|(k, v)| v.as_f64().map(|v| (k.clone(), v))).collect::<Option<_>>().unwrap_or_default()
    }

    /// Section order by plugin id.
    pub fn sidebar_section_order(&self) -> BTreeMap<String, Vec<String>> {
        let Some(Value::Object(map)) = self.sidebar_value("sectionOrder") else {
            return BTreeMap::new();
        };
        map.iter()
            .map(|(k, v)| json::string_array(v).map(|ids| (k.clone(), ids)))
            .collect::<Option<_>>()
            .unwrap_or_default()
    }

    pub fn sidebar_global_expanded_section_ids(&self) -> BTreeSet<String> {
        self.sidebar_value("globalExpandedSectionIDs")
            .as_ref()
            .and_then(json::string_array)
            .into_iter()
            .flatten()
            .collect()
    }

    pub fn sidebar_global_user_collapsed_section_ids(&self) -> BTreeSet<String> {
        self.sidebar_value("globalUserCollapsedSectionIDs")
            .as_ref()
            .and_then(json::string_array)
            .into_iter()
            .flatten()
            .collect()
    }

    pub fn sidebar_global_selected_plugin_tab_id(&self) -> Option<String> {
        match self.sidebar_value("globalSelectedPluginTabID") {
            Some(Value::String(id)) => Some(id),
            _ => None,
        }
    }

    /// Scroll offsets `(x, y)` by key; entries without two numbers are skipped.
    pub fn sidebar_global_scroll_offsets(&self) -> BTreeMap<String, (f64, f64)> {
        let Some(Value::Object(map)) = self.sidebar_value("globalScrollOffsets") else {
            return BTreeMap::new();
        };
        let numbers: Option<Vec<(String, Vec<f64>)>> = map
            .iter()
            .map(|(k, v)| {
                let items = v.as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<f64>>>()?;
                Some((k.clone(), items))
            })
            .collect();
        numbers.unwrap_or_default().into_iter().filter_map(|(k, v)| (v.len() == 2).then(|| (k, (v[0], v[1])))).collect()
    }

    /// Saves the sidebar's section layout under the `__sidebar` plugin
    /// settings; the optional global state is kept when None.
    pub fn save_sidebar_state(
        &mut self,
        heights: &BTreeMap<String, f64>,
        order: &BTreeMap<String, Vec<String>>,
        global_expanded_section_ids: Option<&BTreeSet<String>>,
        global_user_collapsed_section_ids: Option<&BTreeSet<String>>,
        global_selected_plugin_tab_id: Option<&str>,
        global_scroll_offsets: Option<&BTreeMap<String, (f64, f64)>>,
    ) {
        let mut sidebar = self.plugin_settings_for(SIDEBAR);
        let heights: Map<String, Value> = heights.iter().map(|(k, v)| (k.clone(), json::num(*v))).collect();
        sidebar.insert("sectionHeights".into(), Value::Object(heights));
        let order: Map<String, Value> = order.iter().map(|(k, v)| (k.clone(), Value::from(v.clone()))).collect();
        sidebar.insert("sectionOrder".into(), Value::Object(order));
        if let Some(ids) = global_expanded_section_ids {
            sidebar.insert("globalExpandedSectionIDs".into(), Value::from(ids.iter().cloned().collect::<Vec<_>>()));
        }
        if let Some(ids) = global_user_collapsed_section_ids {
            sidebar
                .insert("globalUserCollapsedSectionIDs".into(), Value::from(ids.iter().cloned().collect::<Vec<_>>()));
        }
        if let Some(id) = global_selected_plugin_tab_id {
            sidebar.insert("globalSelectedPluginTabID".into(), Value::from(id));
        }
        if let Some(offsets) = global_scroll_offsets {
            let offsets: Map<String, Value> = offsets
                .iter()
                .map(|(k, (x, y))| (k.clone(), Value::Array(vec![json::num(*x), json::num(*y)])))
                .collect();
            sidebar.insert("globalScrollOffsets".into(), Value::Object(offsets));
        }
        let mut all = self.plugin_settings();
        all.insert(SIDEBAR.into(), Value::Object(sidebar));
        self.set_plugin_settings(all);
        let _ = self.save_to_file();
    }

    /// Whether SSH ControlMaster sharing was approved; None until asked.
    pub fn ssh_control_master_approved(&self) -> Option<bool> {
        self.object(keys::SSH_CONTROL_MASTER_APPROVED).map(|value| coerce_bool(&value))
    }

    pub fn set_ssh_control_master_approved(&mut self, value: Option<bool>) {
        self.put(keys::SSH_CONTROL_MASTER_APPROVED, value.map_or(Value::Null, Value::Bool));
    }

    /// Moves a plugin's settings, sidebar order, selection, tab order and
    /// disabled state from `old_id` to `new_id` (a renamed plugin).
    pub fn migrate_plugin_identity(&mut self, old_id: &str, new_id: &str) {
        if old_id == new_id {
            return;
        }
        let mut changed = false;
        let mut all = self.plugin_settings();
        if !all.contains_key(new_id) {
            if let Some(old) = all.get(old_id).cloned() {
                all.insert(new_id.into(), old);
                changed = true;
            }
        }
        if let Some(Value::Object(sidebar)) = all.get_mut(SIDEBAR) {
            let order = sidebar.get("sectionOrder").and_then(Value::as_object).filter(|order| {
                order.values().all(|ids| json::string_array(ids).is_some())
                    && !order.contains_key(new_id)
                    && order.contains_key(old_id)
            });
            if let Some(mut order) = order.cloned() {
                if let Some(old) = order.remove(old_id) {
                    order.insert(new_id.into(), old);
                }
                sidebar.insert("sectionOrder".into(), Value::Object(order));
                changed = true;
            }
            if sidebar.get("globalSelectedPluginTabID").and_then(Value::as_str) == Some(old_id) {
                sidebar.insert("globalSelectedPluginTabID".into(), Value::from(new_id));
                changed = true;
            }
        }
        if changed {
            self.set_plugin_settings(all);
        }
        let order = self.sidebar_tab_order();
        let migrated: Vec<String> =
            order.iter().map(|id| if id == old_id { new_id.into() } else { id.clone() }).collect();
        if migrated != order {
            let mut seen = HashSet::new();
            let deduped: Vec<String> = migrated.into_iter().filter(|id| seen.insert(id.clone())).collect();
            self.put_quietly(keys::SIDEBAR_PLUGIN_ORDER, Value::from(deduped));
            changed = true;
        }
        let mut disabled = self.disabled_plugin_ids();
        if disabled.iter().any(|id| id == old_id) {
            disabled.retain(|id| id != old_id && id != new_id);
            disabled.push(new_id.into());
            self.put_quietly(keys::DISABLED_PLUGIN_IDS, Value::from(disabled));
            changed = true;
        }
        if changed {
            let _ = self.save_to_file();
        }
    }

    /// Moves a saved layout off a retired built-in sidebar panel onto `into`:
    /// strip order, section order and the selected tab follow it, its hidden
    /// mark and saved sizes go. Hiding a built-in panel never disabled a
    /// plugin, so `into` stays enabled. Saves only when something changed.
    pub fn retire_sidebar_panel(&mut self, old_id: &str, into: &str) {
        if old_id == into {
            return;
        }
        let mut changed = false;
        let mut all = self.plugin_settings();
        if all.remove(old_id).is_some() {
            changed = true;
        }
        if let Some(Value::Object(sidebar)) = all.get_mut(SIDEBAR) {
            if let Some(Value::Object(order)) = sidebar.get_mut("sectionOrder") {
                if let Some(old) = order.remove(old_id) {
                    order.entry(into.to_string()).or_insert(old);
                    changed = true;
                }
            }
            if sidebar.get("globalSelectedPluginTabID").and_then(Value::as_str) == Some(old_id) {
                sidebar.insert("globalSelectedPluginTabID".into(), Value::from(into));
                changed = true;
            }
        }
        if changed {
            self.set_plugin_settings(all);
        }
        let order = self.sidebar_tab_order();
        if order.iter().any(|id| id == old_id) {
            let mut seen = HashSet::new();
            let migrated: Vec<String> = order
                .into_iter()
                .map(|id| if id == old_id { into.to_string() } else { id })
                .filter(|id| seen.insert(id.clone()))
                .collect();
            self.put_quietly(keys::SIDEBAR_PLUGIN_ORDER, Value::from(migrated));
            changed = true;
        }
        let mut disabled = self.disabled_plugin_ids();
        if disabled.iter().any(|id| id == old_id) {
            disabled.retain(|id| id != old_id);
            self.put_quietly(keys::DISABLED_PLUGIN_IDS, Value::from(disabled));
            changed = true;
        }
        if changed {
            let _ = self.save_to_file();
        }
    }

    /// Once: moves the old `statusBarShowGitBranch`, `showHiddenFiles` and
    /// `explorerIconsEnabled` keys into plugin settings.
    pub fn migrate_plugin_settings(&mut self) {
        if self.bool_or(keys::MIGRATED_PLUGIN_SETTINGS, false) {
            return;
        }
        let mut all = self.plugin_settings();
        let mut merge = |plugin: &str, entries: Vec<(&str, bool)>| {
            if entries.is_empty() {
                return;
            }
            let mut map = match all.remove(plugin) {
                Some(Value::Object(map)) => map,
                _ => Map::new(),
            };
            for (key, value) in entries {
                map.insert(key.into(), Value::Bool(value));
            }
            all.insert(plugin.into(), Value::Object(map));
        };
        let old = |key: &str| self.object(key).map(|value| coerce_bool(&value));
        merge(GIT_PANEL, old(keys::STATUS_BAR_SHOW_GIT_BRANCH).map(|v| ("showBranch", v)).into_iter().collect());
        let explorer: Vec<(&str, bool)> = [
            old(keys::SHOW_HIDDEN_FILES).map(|v| ("showHiddenFiles", v)),
            old(keys::EXPLORER_ICONS_ENABLED).map(|v| ("showIcons", v)),
        ]
        .into_iter()
        .flatten()
        .collect();
        merge(EXPLORER, explorer);
        self.set_plugin_settings(all);
        self.put_quietly(keys::MIGRATED_PLUGIN_SETTINGS, Value::Bool(true));
        let _ = self.save_to_file();
    }

    /// Disables each of `DEFAULT_OFF_PLUGIN_IDS` once.
    pub fn apply_default_off_plugins(&mut self) {
        let applied = self.strings(keys::DEFAULT_OFF_PLUGINS_APPLIED);
        let pending: Vec<String> = DEFAULT_OFF_PLUGIN_IDS
            .iter()
            .filter(|id| !applied.iter().any(|a| a == *id))
            .map(|s| s.to_string())
            .collect();
        if pending.is_empty() {
            return;
        }
        let mut disabled = self.disabled_plugin_ids();
        for id in &pending {
            if !disabled.contains(id) {
                disabled.push(id.clone());
            }
        }
        self.put_quietly(keys::DISABLED_PLUGIN_IDS, Value::from(disabled));
        let mut all_applied = applied;
        all_applied.extend(pending);
        self.put_quietly(keys::DEFAULT_OFF_PLUGINS_APPLIED, Value::from(all_applied));
        let _ = self.save_to_file();
    }

    // MARK: Workspace groups

    /// The saved groups; unreadable entries are skipped.
    pub fn workspace_groups(&self) -> Vec<WorkspaceGroup> {
        let Some(Value::Array(items)) = self.object(keys::WORKSPACE_GROUPS) else {
            return Vec::new();
        };
        if !items.iter().all(Value::is_object) {
            return Vec::new();
        }
        items.iter().filter_map(|item| item.as_object().and_then(WorkspaceGroup::from_dictionary)).collect()
    }

    /// Saves `groups`, dropping any without members.
    pub fn set_workspace_groups(&mut self, groups: &[WorkspaceGroup]) {
        let kept: Vec<Value> =
            groups.iter().filter(|g| !g.members.is_empty()).map(|g| Value::Object(g.to_dictionary())).collect();
        self.put(keys::WORKSPACE_GROUPS, Value::Array(kept));
    }

    fn update_groups(&mut self, body: impl FnOnce(&mut Vec<WorkspaceGroup>) -> bool) -> bool {
        let mut list = self.workspace_groups();
        let changed = body(&mut list);
        if changed {
            self.set_workspace_groups(&list);
        }
        changed
    }

    pub fn workspace_group_for_member(&self, member: &str) -> Option<WorkspaceGroup> {
        groups::group_for_member(&self.workspace_groups(), member).cloned()
    }

    pub fn workspace_group(&self, id: &str) -> Option<WorkspaceGroup> {
        self.workspace_groups().into_iter().find(|group| group.id == id)
    }

    /// Moves a workspace into group `to`, or out of every group with None.
    pub fn assign_workspace(&mut self, member: &str, to: Option<&str>) -> bool {
        self.update_groups(|list| groups::assign(list, member, to))
    }

    pub fn remove_workspaces_from_groups(&mut self, members: &[String]) -> bool {
        self.update_groups(|list| groups::remove_members(list, members))
    }

    /// A new group of `members`; None for a blank name or no members.
    pub fn create_workspace_group(&mut self, name: &str, members: &[String]) -> Option<String> {
        let mut list = self.workspace_groups();
        let id = groups::create(&mut list, name, members)?;
        self.set_workspace_groups(&list);
        Some(id)
    }

    pub fn next_workspace_group_name(&self) -> String {
        groups::next_name(&self.workspace_groups())
    }

    pub fn rename_workspace_group(&mut self, id: &str, name: &str) -> bool {
        self.update_groups(|list| groups::rename(list, id, name))
    }

    pub fn set_workspace_group_collapsed(&mut self, id: &str, collapsed: bool) -> bool {
        self.update_groups(|list| groups::set_collapsed(list, id, collapsed))
    }

    pub fn set_workspace_group_color(&mut self, id: &str, color: WorkspaceColor) -> bool {
        self.update_groups(|list| groups::set_color(list, id, color))
    }

    pub fn set_workspace_group_custom_color(&mut self, id: &str, color: Rgb) -> bool {
        self.update_groups(|list| groups::set_custom_color(list, id, color))
    }

    pub fn delete_workspace_group(&mut self, id: &str) -> bool {
        self.update_groups(|list| groups::delete(list, id))
    }

    // MARK: settings.json

    /// Everything `settings.json` holds: each setting as its getter reads it.
    pub fn file_dictionary(&self) -> Map<String, Value> {
        let b = Value::Bool;
        let s = |v: String| Value::from(v);
        let strings = |v: Vec<String>| Value::from(v);
        let mut dict: Vec<(&str, Value)> = vec![
            ("themeName", s(self.theme_name())),
            ("autoTheme", b(self.auto_theme())),
            ("darkThemeName", s(self.dark_theme_name())),
            ("lightThemeName", s(self.light_theme_name())),
            ("chromeContrast", Value::from(self.chrome_contrast().raw())),
            ("interfaceSize", Value::from(self.interface_size().raw())),
            ("windowMaterial", Value::from(self.window_material().raw())),
            ("translucentTerminals", b(self.translucent_terminals())),
            ("cursorStyle", Value::from(self.cursor_style().raw())),
            ("fontSize", json::num(self.font_size())),
            ("fontName", s(self.font_name())),
            ("statusBarShowPath", b(self.status_bar_show_path())),
            ("statusBarShowTime", b(self.status_bar_show_time())),
            ("statusBarShowPaneInfo", b(self.status_bar_show_pane_info())),
            ("statusBarShowPorts", b(self.status_bar_show_ports())),
            ("statusBarShowConnection", b(self.status_bar_show_connection())),
            ("statusBarLeftOrder", strings(self.status_bar_left_order())),
            ("statusBarRightOrder", strings(self.status_bar_right_order())),
            ("statusBarHiddenSegments", strings(self.status_bar_hidden_segments())),
            ("statusBarClockFormat", Value::from(self.status_bar_clock_format().raw())),
            ("statusBarPathStyle", Value::from(self.status_bar_path_style().raw())),
            ("statusBarBranchMaxLength", Value::from(self.status_bar_branch_max_length())),
            ("statusBarSeparators", b(self.status_bar_separators())),
            ("sidebarPosition", Value::from(self.sidebar_position().raw())),
            ("workspaceBarPosition", Value::from(self.workspace_bar_position().raw())),
            ("workspacesSlot", Value::from(self.workspaces_slot().raw())),
            ("sidebarDockColumn", Value::from(self.sidebar_dock_column())),
            ("defaultFolder", s(self.default_folder())),
            ("defaultMainPage", s(self.default_main_page())),
            ("sidebarWidth", json::num(self.sidebar_width())),
            ("sidebarDefaultHidden", b(self.sidebar_default_hidden())),
            ("tabOverflowMode", Value::from(self.tab_overflow_mode().raw())),
            ("verticalTabSide", Value::from(self.vertical_tab_side().raw())),
            ("undoCloseSeconds", Value::from(self.undo_close_seconds())),
            ("keepClosedMinutes", Value::from(self.keep_closed_minutes())),
            ("defaultTabType", Value::from(self.default_tab_type().raw())),
            ("autoDetectContentType", b(self.auto_detect_content_type())),
            ("browserHomePage", s(self.browser_home_page())),
            ("browserPersistentWebsiteDataEnabled", b(self.browser_persistent_website_data_enabled())),
            ("browserConfirmClose", b(self.browser_confirm_close())),
            ("agentBrowserAccessEnabled", b(self.agent_browser_access_enabled())),
            ("agentBrowserMCPEnabled", b(self.agent_browser_mcp_enabled())),
            ("linkOpenMode", Value::from(self.link_open_mode().raw())),
            ("disabledPluginIDs", strings(self.disabled_plugin_ids())),
            ("sidebarPluginOrder", strings(self.sidebar_tab_order())),
            ("pluginSettings", Value::Object(self.plugin_settings())),
            ("sidebarFontSize", json::num(self.sidebar_font_size())),
            ("sidebarFontName", s(self.sidebar_font_name())),
            ("appFontName", s(self.app_font_name())),
            ("useOneFontEverywhere", b(self.use_one_font_everywhere())),
            ("fileEditorCommand", s(self.file_editor_command())),
            ("sidebarTabBarPosition", Value::from(self.sidebar_tab_bar_position().raw())),
            ("sidebarGlobalState", b(self.sidebar_global_state())),
            ("sidebarPerWorkspaceState", b(self.sidebar_per_workspace_state())),
            ("sidebarStateScope", Value::from(self.sidebar_state_scope().raw())),
            ("autoColorWorkspaces", b(self.auto_color_workspaces())),
            ("openWorkspaceEditorOnCreate", b(self.open_workspace_editor_on_create())),
            ("openGroupEditorOnCreate", b(self.open_group_editor_on_create())),
            ("newTabsJoinActiveGroup", b(self.new_tabs_join_active_group())),
            ("paneControlsVisibility", Value::from(self.pane_controls_visibility().raw())),
            ("highlightRecordingPane", b(self.highlight_recording_pane())),
            ("recordingStopAction", Value::from(self.recording_stop_action().raw())),
            ("recordingsFolder", s(self.recordings_folder())),
            ("recordingFileNameTemplate", s(self.recording_file_name_template())),
            ("recordingIdleTimeLimit", json::num(self.recording_idle_time_limit())),
            ("editorFontSize", json::num(self.editor_font_size())),
            ("editorFontName", s(self.editor_font_name())),
            ("editorTabSize", Value::from(self.editor_tab_size())),
            ("editorInsertSpaces", b(self.editor_insert_spaces())),
            ("editorWordWrap", b(self.editor_word_wrap())),
            ("editorLineNumbers", b(self.editor_line_numbers())),
            ("editorMinimap", b(self.editor_minimap())),
            ("editorFormatOnSave", b(self.editor_format_on_save())),
            ("editorRulerColumn", Value::from(self.editor_ruler_column())),
            ("editorDetectIndentation", b(self.editor_detect_indentation())),
            ("editorRenderWhitespace", Value::from(self.editor_render_whitespace().raw())),
            ("editorBracketPairColors", b(self.editor_bracket_pair_colors())),
            ("editorStickyScroll", b(self.editor_sticky_scroll())),
            ("editorFontLigatures", b(self.editor_font_ligatures())),
            ("editorCursorStyle", Value::from(self.editor_cursor_style().raw())),
            ("editorCursorBlinking", b(self.editor_cursor_blinking())),
            ("editorAutosave", Value::from(self.editor_autosave().raw())),
            ("editorReloadOnExternalChange", b(self.editor_reload_on_external_change())),
            ("editorShowStatusStrip", b(self.editor_show_status_strip())),
            ("editorTrimTrailingWhitespace", b(self.editor_trim_trailing_whitespace())),
            ("editorInsertFinalNewline", b(self.editor_insert_final_newline())),
            ("quickTerminalEnabled", b(self.quick_terminal_enabled())),
            ("quickTerminalHotkey", s(self.quick_terminal_hotkey())),
            ("agentJumpHotkey", s(self.agent_jump_hotkey())),
            ("quickTerminalHeight", json::num(self.quick_terminal_height())),
            ("quickTerminalHideOnResign", b(self.quick_terminal_hide_on_resign())),
            ("defaultProfile", s(self.default_profile().unwrap_or_default())),
            ("terminalShader", s(self.terminal_shader())),
            ("defaultLinkTarget", Value::from(self.default_link_target().raw())),
            ("externalEditorPreset", Value::from(self.external_editor_preset().raw())),
            ("externalEditorTemplate", s(self.external_editor_template())),
            ("historyEnabled", b(self.history_enabled())),
            ("historyIgnorePattern", s(self.history_ignore_pattern())),
            ("historyRetentionDays", Value::from(self.history_retention_days())),
            ("historySearchShortcutEnabled", b(self.history_search_shortcut_enabled())),
            ("syncFolder", s(self.sync_folder())),
            ("agentCostTracking", b(self.agent_cost_tracking())),
            ("agentBudgetPerTask", json::num(self.agent_budget_per_task().unwrap_or(0.0))),
            ("agentBudgetPerDay", json::num(self.agent_budget_per_day().unwrap_or(0.0))),
            ("portNotificationsEnabled", b(self.port_notifications_enabled())),
            ("errorAgentButtonEnabled", b(self.error_agent_button_enabled())),
            ("notifyMinCommandSeconds", Value::from(self.notify_min_command_seconds())),
            ("notificationGroupBursts", b(self.notification_group_bursts())),
            ("notificationExpiryMinutes", Value::from(self.notification_expiry_minutes())),
            ("restoreScrollback", b(self.restore_scrollback())),
            ("persistentTerminals", b(self.persistent_terminals())),
            ("tmuxIntegration", b(self.tmux_integration())),
            // The stored mode, not the effective one (never while integration is off).
            ("tmuxMode", s(self.string("tmuxMode").unwrap_or_else(|| TmuxMode::Ask.raw().into()))),
            ("tmuxHistoryLines", Value::from(self.tmux_history_lines())),
            ("tmuxPauseAfterSeconds", Value::from(self.tmux_pause_after_seconds())),
            ("tmuxAutoUnpause", b(self.tmux_auto_unpause())),
            ("tmuxExternalWindowsInBackground", b(self.tmux_external_windows_in_background())),
            ("tmuxAttachWindowLimit", Value::from(self.tmux_attach_window_limit())),
            ("tmuxMirrorPasteBuffer", b(self.tmux_mirror_paste_buffer())),
            ("tmuxReattachOnLaunch", b(self.tmux_reattach_on_launch())),
            ("agentRecovery", Value::from(self.agent_recovery().raw())),
            ("appIcon", Value::from(self.app_icon().raw())),
            ("digitKeysSelect", Value::from(self.digit_keys_select().raw())),
            ("bookmarkDigitShortcuts", b(self.bookmark_digit_shortcuts())),
            ("resumeAgentsAfterQuit", b(self.resume_agents_after_quit())),
            ("resumeAgentsImmediately", b(self.resume_agents_immediately())),
            ("continueInterruptedAgents", b(self.continue_interrupted_agents())),
            ("shortcutOverrides", {
                let map = self.shortcut_overrides();
                Value::Object(map.into_iter().map(|(k, v)| (k, Value::from(v))).collect())
            }),
            (
                "workspaceGroups",
                Value::Array(self.workspace_groups().iter().map(|g| Value::Object(g.to_dictionary())).collect()),
            ),
        ];
        if self.has(keys::STATUS_BAR_LAYOUT) {
            dict.push((keys::STATUS_BAR_LAYOUT, self.status_bar_layout().to_value()));
        }
        if self.has(keys::SIDEBAR_LAYOUT) {
            dict.push((keys::SIDEBAR_LAYOUT, self.sidebar_layout().to_value()));
        }
        if let Some(approved) = self.ssh_control_master_approved() {
            dict.push((keys::SSH_CONTROL_MASTER_APPROVED, b(approved)));
        }
        dict.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    /// The settings file text: pretty-printed with sorted keys.
    pub fn file_text(&self) -> String {
        json::pretty_sorted(&Value::Object(self.file_dictionary()))
    }

    /// Writes the settings file, if there is one.
    pub fn save_to_file(&mut self) -> io::Result<()> {
        let Some(path) = self.settings_file.clone() else {
            return Ok(());
        };
        let result = write_atomically(&path, self.file_text().as_bytes());
        self.last_save_error = result.as_ref().err().map(|err| err.to_string());
        result
    }

    /// Fills keys the store lacks from the settings file (first launch);
    /// values holding `null` are skipped. A missing or unreadable file is ignored.
    pub fn load_from_file(&mut self) {
        let Some(path) = &self.settings_file else {
            return;
        };
        let Ok(bytes) = fs::read(path) else {
            return;
        };
        let Ok(Value::Object(dict)) = serde_json::from_slice::<Value>(&bytes) else {
            return;
        };
        for (key, value) in dict {
            if !json::contains_null(&value) && self.store.get(&key).is_none() {
                self.store.set(&key, value);
            }
        }
    }

    /// Re-reads `keys` from the settings file after an edit outside the app:
    /// each key takes the file's value, or is removed when the file lacks it.
    /// Returns whether any of them changed. A missing or unparsable file
    /// changes nothing (an editor may be mid-save).
    pub fn reload_keys_from_file(&mut self, keys: &[&str]) -> bool {
        let Some(path) = &self.settings_file else {
            return false;
        };
        let Ok(bytes) = fs::read(path) else {
            return false;
        };
        let Ok(Value::Object(dict)) = serde_json::from_slice::<Value>(&bytes) else {
            return false;
        };
        let mut changed = false;
        for &key in keys {
            let value = dict.get(key).filter(|value| !json::contains_null(value)).cloned();
            if self.store.get(key) == value {
                continue;
            }
            changed = true;
            match value {
                Some(value) => self.store.set(key, value),
                None => self.store.remove(key),
            }
        }
        changed
    }

    // MARK: Sync

    /// The synced subset of the settings, plus `customThemesV2`.
    pub fn sync_snapshot(&self) -> Map<String, Value> {
        let mut all = self.file_dictionary();
        let mut dict = Map::new();
        for key in SYNCED_KEYS {
            if let Some(value) = all.remove(*key) {
                dict.insert(key.to_string(), value);
            }
        }
        if let Some(themes) = self.object(keys::CUSTOM_THEMES) {
            dict.insert(keys::CUSTOM_THEMES.into(), themes);
        }
        dict
    }

    /// Applies a snapshot from the sync folder; other keys are ignored. With
    /// auto theme on, call `apply_system_appearance` afterwards.
    pub fn apply_sync_snapshot(&mut self, dict: &Map<String, Value>) {
        for key in SYNCED_KEYS {
            if let Some(value) = dict.get(*key).filter(|v| !json::contains_null(v)) {
                self.store.set(key, value.clone());
            }
        }
        if let Some(themes) = dict.get(keys::CUSTOM_THEMES).filter(|v| !v.is_null()) {
            self.store.set(keys::CUSTOM_THEMES, themes.clone());
        }
        let _ = self.save_to_file();
    }
}
