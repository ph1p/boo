//! Workspace look and layout overrides, and workspace groups.

use crate::pane::WorkspaceColor;
use crate::Id;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// Sidebar visibility and width one workspace (or tab) overrides; `None`
/// uses the global value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SidebarWorkspaceState {
    pub is_visible: Option<bool>,
    pub width: Option<f64>,
}

/// An sRGB color with components 0–1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
}

impl Rgb {
    pub fn new(red: f64, green: f64, blue: f64) -> Self {
        Self { red, green, blue }
    }

    /// From 8-bit channels.
    pub fn from_rgb8([r, g, b]: [u8; 3]) -> Self {
        Self::new(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0)
    }

    /// As 8-bit channels, each clamped to 0–1 first.
    pub fn to_rgb8(self) -> [u8; 3] {
        let to = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        [to(self.red), to(self.green), to(self.blue)]
    }

    /// A preset's color.
    pub fn of(color: WorkspaceColor) -> Option<Self> {
        color.rgb().map(|(r, g, b)| Self::from_rgb8([r, g, b]))
    }

    /// Parses "#RRGGBB" or "RRGGBB" (spaces and tabs around it are ignored).
    pub fn from_hex(hex: &str) -> Option<Self> {
        let trimmed = hex.trim_matches([' ', '\t']);
        let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if digits.chars().count() != 6 {
            return None;
        }
        let value = u32::from_str_radix(digits, 16).ok()?;
        let channel = |shift: u32| f64::from((value >> shift) & 0xFF) / 255.0;
        Some(Self::new(channel(16), channel(8), channel(0)))
    }

    /// "#RRGGBB", components clamped to 0–1.
    pub fn hex_string(&self) -> String {
        let channel = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02X}{:02X}{:02X}", channel(self.red), channel(self.green), channel(self.blue))
    }
}

/// Settings one workspace overrides. Every `None` field inherits the global
/// settings. JSON matches Swift's `Codable` (camelCase, nil keys left out).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSettings {
    /// Profile for tabs no rule claims; wins over the global default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_profile: Option<String>,
    /// Sidebar plugin tab shown until one is picked in this window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_default_tab: Option<String>,
    /// `SidebarPosition` raw value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_position: Option<i64>,
    /// `TabOverflowMode` raw value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_overflow_mode: Option<i64>,
    /// `VerticalTabSide` raw value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertical_tab_side: Option<i64>,
    /// `NewTabCwdMode` raw value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_tab_cwd_mode: Option<i64>,
    /// Status bar segments hidden in this workspace. When set, it replaces
    /// the global visibility of every segment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_bar_hidden_segments: Option<Vec<String>>,
    /// Terminal theme of this workspace's tabs (a profile's theme still wins).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme_name: Option<String>,
    /// Replaces `theme_name` while Boo follows a light system appearance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_theme_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
}

impl WorkspaceSettings {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether the two settings draw the same terminal (theme, light theme,
    /// font and size; profiles aside).
    pub fn same_surface_look(&self, other: &Self) -> bool {
        self.theme_name == other.theme_name
            && self.light_theme_name == other.light_theme_name
            && self.font_name == other.font_name
            && self.font_size == other.font_size
    }

    /// Hides or shows one status bar segment in this workspace.
    pub fn set_segment(&mut self, id: &str, hidden: bool) {
        let mut list: Vec<String> =
            self.status_bar_hidden_segments.take().unwrap_or_default().into_iter().filter(|s| s != id).collect();
        if hidden {
            list.push(id.to_string());
        }
        self.status_bar_hidden_segments = Some(list);
    }
}

/// The settings a window uses while a workspace is active: the workspace's
/// value where it has one, else the global one. `P` and `M` are the sidebar
/// position and tab overflow mode enums, built from their Swift raw values.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveSettings<P, M> {
    pub sidebar_position: P,
    pub tab_overflow_mode: M,
    /// None: every segment follows its global toggle.
    pub status_bar_hidden_segments: Option<BTreeSet<String>>,
    pub sidebar_default_tab: Option<String>,
}

impl<P: TryFrom<i64>, M: TryFrom<i64>> EffectiveSettings<P, M> {
    /// An unknown raw value inherits the global setting.
    pub fn resolve(workspace: Option<&WorkspaceSettings>, sidebar_position: P, tab_overflow_mode: M) -> Self {
        Self {
            sidebar_position: workspace
                .and_then(|w| w.sidebar_position)
                .and_then(|raw| P::try_from(raw).ok())
                .unwrap_or(sidebar_position),
            tab_overflow_mode: workspace
                .and_then(|w| w.tab_overflow_mode)
                .and_then(|raw| M::try_from(raw).ok())
                .unwrap_or(tab_overflow_mode),
            status_bar_hidden_segments: workspace
                .and_then(|w| w.status_bar_hidden_segments.as_ref())
                .map(|segments| segments.iter().cloned().collect()),
            sidebar_default_tab: workspace.and_then(|w| w.sidebar_default_tab.clone()),
        }
    }
}

/// A named, collapsible group of workspaces, app-wide. Members are workspace
/// ids (`Workspace::id` as an uppercase string): saved with the session and,
/// unlike the folder, distinct for two workspaces on the same folder.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceGroup {
    pub id: String,
    pub name: String,
    pub is_collapsed: bool,
    pub members: Vec<String>,
    /// Tint of the group's tray and header; `None` keeps the neutral chrome.
    pub color: WorkspaceColor,
    /// User-picked "#RRGGBB"; overrides `color` when set.
    pub custom_color_hex: Option<String>,
}

impl WorkspaceGroup {
    pub fn new(name: impl Into<String>, members: Vec<String>) -> Self {
        Self {
            id: Id::new().to_string(),
            name: name.into(),
            is_collapsed: false,
            members,
            color: WorkspaceColor::None,
            custom_color_hex: None,
        }
    }

    /// Custom color first, then the preset, None for neutral chrome.
    pub fn resolved_color(&self) -> Option<Rgb> {
        self.custom_color_hex.as_deref().and_then(Rgb::from_hex).or_else(|| Rgb::of(self.color))
    }

    /// The settings form (`collapsed`, `customColor` keys), as Swift stores it.
    pub fn to_dictionary(&self) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("id".into(), Value::from(self.id.clone()));
        map.insert("name".into(), Value::from(self.name.clone()));
        map.insert("collapsed".into(), Value::from(self.is_collapsed));
        map.insert("members".into(), Value::from(self.members.clone()));
        map.insert("color".into(), Value::from(self.color.raw()));
        if let Some(hex) = &self.custom_color_hex {
            map.insert("customColor".into(), Value::from(hex.clone()));
        }
        map
    }

    /// None without an id or name; an invalid custom color is dropped.
    pub fn from_dictionary(map: &Map<String, Value>) -> Option<Self> {
        let id = map.get("id")?.as_str()?.to_string();
        let name = map.get("name")?.as_str()?.to_string();
        // Swift's `as? [String]` fails for the whole array when one item is not a string.
        let members = map
            .get("members")
            .and_then(Value::as_array)
            .and_then(|items| items.iter().map(|item| item.as_str().map(str::to_string)).collect::<Option<Vec<_>>>())
            .unwrap_or_default();
        Some(Self {
            id,
            name,
            is_collapsed: map.get("collapsed").and_then(Value::as_bool).unwrap_or(false),
            members,
            color: map
                .get("color")
                .and_then(Value::as_str)
                .and_then(WorkspaceColor::from_raw)
                .unwrap_or(WorkspaceColor::None),
            custom_color_hex: map
                .get("customColor")
                .and_then(Value::as_str)
                .filter(|hex| Rgb::from_hex(hex).is_some())
                .map(str::to_string),
        })
    }
}
