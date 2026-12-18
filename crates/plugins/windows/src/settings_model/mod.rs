//! The app settings the settings window shows, as data: one page per
//! section, groups of fields, each with the `settings.json` key and the
//! default `boo_core::settings::AppSettings` reads for it. Pure: no egui.

use boo_plugin::serde_json::Value;
use boo_plugin::style::Icon;
use boo_plugin::Host;

mod agents;
mod appearance;
mod editor;
mod general;
mod terminal;
#[cfg(test)]
mod tests;

use agents::*;
use appearance::*;
use editor::*;
use general::*;
use terminal::*;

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
    /// A font family name: a text box that suggests installed families.
    Font {
        default: &'static str,
        placeholder: &'static str,
    },
    /// A path: a text box with a Browse button, red when nothing is there.
    /// `folder` picks a folder, else a file.
    Path {
        default: &'static str,
        placeholder: &'static str,
        folder: bool,
    },
    /// A global hotkey in the `cmd+shift+t` syntax, set by a recorder cell;
    /// empty is off.
    Hotkey {
        default: &'static str,
        placeholder: &'static str,
    },
    /// A regular expression: a text box, red when it does not compile.
    Regex {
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
    /// A unit shown after a number ("pt", "days"). "%" on a size that is a
    /// fraction (max 1 or less) shows it as a percentage.
    pub unit: &'static str,
    /// A ranged number drawn as a slider instead of a drag box.
    pub slider: bool,
    /// The change only takes effect after a restart.
    pub restart: bool,
}

impl Field {
    const fn app(key: &'static str, label: &'static str, kind: Kind) -> Self {
        Self { scope: Scope::App, key, label, help: "", kind, unit: "", slider: false, restart: false }
    }

    const fn plugin(plugin: &'static str, key: &'static str, label: &'static str, kind: Kind) -> Self {
        Self { scope: Scope::Plugin(plugin), key, label, help: "", kind, unit: "", slider: false, restart: false }
    }

    const fn help(mut self, help: &'static str) -> Self {
        self.help = help;
        self
    }

    const fn unit(mut self, unit: &'static str) -> Self {
        self.unit = unit;
        self
    }

    const fn slider(mut self) -> Self {
        self.slider = true;
        self
    }

    const fn restart(mut self) -> Self {
        self.restart = true;
        self
    }

    /// The value an unset field reads as.
    pub fn default_value(&self) -> Value {
        match self.kind {
            Kind::Bool(d) => Value::Bool(d),
            Kind::IntChoice { default, .. } | Kind::Int { default, .. } => Value::from(default),
            Kind::StrChoice { default, .. }
            | Kind::Hotkey { default, .. }
            | Kind::Text { default, .. }
            | Kind::Font { default, .. }
            | Kind::Path { default, .. }
            | Kind::Regex { default, .. } => Value::from(default),
            Kind::Size { default, .. } => Value::from(default),
        }
    }

    /// Whether `value` (as [`Field::read`] returns it) differs from the default.
    pub fn is_modified(&self, value: &Value) -> bool {
        let default = self.default_value();
        match (value.as_f64(), default.as_f64()) {
            (Some(a), Some(b)) if value.is_number() => (a - b).abs() > 1e-9,
            _ => *value != default,
        }
    }

    /// What is wrong with the text `value` of a path or regex field, if
    /// anything. Empty is never wrong (unset). `home` expands a leading `~`.
    pub fn problem(&self, value: &str, home: &std::path::Path) -> Option<String> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        match self.kind {
            Kind::Path { folder, .. } => {
                let path = expand_home(value, home);
                let ok = if folder { path.is_dir() } else { path.is_file() };
                (!ok).then(|| if folder { "Folder not found".to_string() } else { "File not found".to_string() })
            }
            Kind::Regex { .. } => regex::Regex::new(value).err().map(|e| {
                let msg = e.to_string();
                // The last line of a regex error is the readable part.
                let line = msg.lines().last().unwrap_or("").trim().trim_start_matches("error: ").to_string();
                format!("Invalid expression: {line}")
            }),
            _ => None,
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
            Kind::Text { default, .. }
            | Kind::Hotkey { default, .. }
            | Kind::Font { default, .. }
            | Kind::Path { default, .. }
            | Kind::Regex { default, .. } => match stored {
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

/// `path` with a leading `~` expanded to `home`.
pub fn expand_home(path: &str, home: &std::path::Path) -> std::path::PathBuf {
    match path.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
        _ => std::path::PathBuf::from(path),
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
    Developer,
}

impl Section {
    pub const ALL: [Section; 17] = [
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
        Self::Developer,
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
            Self::Developer => "Developer",
        }
    }

    /// The page name of the section: its title in kebab case, `status-bar`.
    pub fn page(self) -> String {
        self.title().to_lowercase().replace(' ', "-")
    }

    /// The section named `page` (see [`Section::page`]), for
    /// [`boo_plugin::Window::open_page`].
    pub fn from_page(page: &str) -> Option<Section> {
        Self::ALL.into_iter().find(|section| section.page() == page)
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
            Self::Developer => Icon::Bug,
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
            Self::Developer => DEVELOPER,
            Self::Permissions | Self::Profiles | Self::Rules | Self::Plugins => &[],
        }
    }
}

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

const fn hotkey(key: &'static str, label: &'static str, default: &'static str, placeholder: &'static str) -> Field {
    Field::app(key, label, Kind::Hotkey { default, placeholder })
}

const fn font(key: &'static str, label: &'static str, default: &'static str, placeholder: &'static str) -> Field {
    Field::app(key, label, Kind::Font { default, placeholder })
}

const fn size(key: &'static str, label: &'static str, default: f64, min: f64, max: f64) -> Field {
    Field::app(key, label, Kind::Size { default, min, max })
}

const fn folder(key: &'static str, label: &'static str, placeholder: &'static str) -> Field {
    Field::app(key, label, Kind::Path { default: "", placeholder, folder: true })
}

const fn file(key: &'static str, label: &'static str, placeholder: &'static str) -> Field {
    Field::app(key, label, Kind::Path { default: "", placeholder, folder: false })
}

const fn regex(key: &'static str, label: &'static str, default: &'static str, placeholder: &'static str) -> Field {
    Field::app(key, label, Kind::Regex { default, placeholder })
}

/// Every field of every page.
pub fn all_fields() -> impl Iterator<Item = &'static Field> {
    Section::ALL.into_iter().flat_map(|s| s.groups().iter()).flat_map(|g| g.fields.iter())
}

/// Whether `field` matches the settings search `query` (label, help or key).
pub fn matches(field: &Field, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty() || [field.label, field.help, field.key].iter().any(|s| s.to_lowercase().contains(&query))
}

/// The fields of one group a search found.
#[derive(Clone, Debug)]
pub struct Hit {
    pub section: Section,
    pub group: &'static Group,
    pub fields: Vec<&'static Field>,
}

impl Hit {
    /// "Section › Group", or just the section for an untitled group.
    pub fn title(&self) -> String {
        if self.group.title.is_empty() {
            self.section.title().to_string()
        } else {
            format!("{} \u{203A} {}", self.section.title(), self.group.title)
        }
    }
}

/// The groups with a field matching `query` (a field, its group or its
/// section by name), in section order. Empty for an empty query.
pub fn search(query: &str) -> Vec<Hit> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for section in Section::ALL {
        let section_match = section.title().to_lowercase().contains(&query);
        for group in section.groups() {
            let group_match = section_match || group.title.to_lowercase().contains(&query);
            let fields: Vec<&Field> = group.fields.iter().filter(|f| group_match || matches(f, &query)).collect();
            if !fields.is_empty() {
                hits.push(Hit { section, group, fields });
            }
        }
    }
    hits
}

/// Up to `limit` installed families matching `query`: names that start with
/// it first, then names that contain it (case-insensitive). The family that
/// is already typed in full needs no suggestion.
pub fn font_suggestions<'a>(fonts: &'a [String], query: &str, limit: usize) -> Vec<&'a str> {
    let query = query.trim().to_lowercase();
    let mut starts: Vec<&str> = Vec::new();
    let mut contains: Vec<&str> = Vec::new();
    for f in fonts {
        let l = f.to_lowercase();
        if l == query {
            return Vec::new();
        }
        if l.starts_with(&query) {
            starts.push(f);
        } else if l.contains(&query) {
            contains.push(f);
        }
    }
    starts.extend(contains);
    starts.truncate(limit);
    starts
}

#[cfg(test)]
mod font_tests {
    use super::*;
    use boo_plugin::serde_json::json;

    fn fonts() -> Vec<String> {
        ["Menlo", "JetBrains Mono", "Fira Code", "Monaco", "SF Mono"].map(String::from).into()
    }

    #[test]
    fn suggestions_rank_prefixes_before_substrings() {
        let all = fonts();
        assert_eq!(font_suggestions(&all, "mo", 8), ["Monaco", "JetBrains Mono", "SF Mono"]);
        assert_eq!(font_suggestions(&all, "MEN", 8), ["Menlo"]);
        assert_eq!(font_suggestions(&all, "mono", 1), ["JetBrains Mono"]);
        assert_eq!(font_suggestions(&all, "", 2), ["Menlo", "JetBrains Mono"]);
    }

    #[test]
    fn a_full_name_needs_no_suggestion() {
        assert!(font_suggestions(&fonts(), " menlo ", 8).is_empty());
    }

    #[test]
    fn font_fields_resolve_like_text() {
        let f = all_fields().find(|f| f.key == "fontName").unwrap();
        assert_eq!(f.resolve(Some(&json!("Menlo"))), json!("Menlo"));
        assert_eq!(f.resolve(None), json!("SF Mono"));
    }
}
