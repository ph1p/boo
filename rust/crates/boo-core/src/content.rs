//! What a tab shows: its content type and the state saved for it.
//!
//! The JSON matches Swift's synthesized `Codable` for `ContentState`, an
//! enum with associated values: `{"terminal":{"_0":{"workingDirectory":"~"}}}`.
//! Each state saves only the keys the Swift app saves; runtime fields such as
//! a terminal's title or shell PID come back with their defaults.

use crate::path;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use std::sync::RwLock;

/// The kind of content a tab displays; the raw names are Swift's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContentType {
    Terminal,
    Browser,
    Editor,
    ImageViewer,
    PdfViewer,
    MarkdownPreview,
    PluginView,
    CastPlayer,
    VideoPlayer,
}

impl ContentType {
    pub const ALL: [ContentType; 9] = [
        Self::Terminal,
        Self::Browser,
        Self::Editor,
        Self::ImageViewer,
        Self::PdfViewer,
        Self::MarkdownPreview,
        Self::PluginView,
        Self::CastPlayer,
        Self::VideoPlayer,
    ];

    /// The raw value Swift writes (`pdfViewer`, not `pdf_viewer`).
    pub fn raw(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Browser => "browser",
            Self::Editor => "editor",
            Self::ImageViewer => "imageViewer",
            Self::PdfViewer => "pdfViewer",
            Self::MarkdownPreview => "markdownPreview",
            Self::PluginView => "pluginView",
            Self::CastPlayer => "castPlayer",
            Self::VideoPlayer => "videoPlayer",
        }
    }

    pub fn from_raw(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.raw() == raw)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Browser => "Browser",
            Self::Editor => "Editor",
            Self::ImageViewer => "Image",
            Self::PdfViewer => "PDF",
            Self::MarkdownPreview => "Markdown",
            Self::PluginView => "Panel",
            Self::CastPlayer => "Recording",
            Self::VideoPlayer => "Video",
        }
    }

    /// Title of a new tab of this type before its content names it.
    pub fn default_tab_title(self) -> &'static str {
        match self {
            Self::Terminal => "shell",
            Self::Browser => "New Tab",
            Self::Editor => "Untitled",
            Self::ImageViewer => "Image",
            Self::PdfViewer => "PDF",
            Self::MarkdownPreview => "Markdown",
            Self::PluginView => "Panel",
            Self::CastPlayer => "Recording",
            Self::VideoPlayer => "Video",
        }
    }
}

pub const BLANK_URL: &str = "about:blank";

static NEW_TAB_URL: RwLock<String> = RwLock::new(String::new());

/// URL for new browser tabs: the configured home page, else `about:blank`.
pub fn new_tab_url() -> String {
    let home = NEW_TAB_URL.read().map(|url| url.trim().to_string()).unwrap_or_default();
    if home.is_empty() {
        BLANK_URL.into()
    } else {
        home
    }
}

/// Sets the home page new browser tabs open (the `browserHomePage` setting).
pub fn set_new_tab_url(url: &str) {
    if let Ok(mut home) = NEW_TAB_URL.write() {
        *home = url.to_string();
    }
}

fn default_working_directory() -> String {
    "~".into()
}
fn default_browser_title() -> String {
    "New Tab".into()
}
fn default_blank_url() -> String {
    BLANK_URL.into()
}
fn default_editor_title() -> String {
    "Untitled".into()
}
fn one() -> i64 {
    1
}
fn one_f64() -> f64 {
    1.0
}
fn default_icon_symbol() -> String {
    "puzzlepiece".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalContentState {
    #[serde(skip)]
    pub title: String,
    #[serde(default = "default_working_directory")]
    pub working_directory: String,
    #[serde(skip)]
    pub shell_pid: i32,
    #[serde(skip)]
    pub foreground_process: String,
}

impl Default for TerminalContentState {
    fn default() -> Self {
        Self {
            title: String::new(),
            working_directory: default_working_directory(),
            shell_pid: 0,
            foreground_process: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserContentState {
    #[serde(default = "default_browser_title")]
    pub title: String,
    #[serde(default = "default_blank_url")]
    pub url: String,
    #[serde(skip)]
    pub can_go_back: bool,
    #[serde(skip)]
    pub can_go_forward: bool,
}

impl Default for BrowserContentState {
    fn default() -> Self {
        Self { title: default_browser_title(), url: default_blank_url(), can_go_back: false, can_go_forward: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorContentState {
    #[serde(default = "default_editor_title")]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    #[serde(default)]
    pub is_dirty: bool,
    #[serde(default = "one")]
    pub cursor_line: i64,
    #[serde(default = "one")]
    pub cursor_column: i64,
}

impl Default for EditorContentState {
    fn default() -> Self {
        Self { title: default_editor_title(), file_path: None, is_dirty: false, cursor_line: 1, cursor_column: 1 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageViewerContentState {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default = "one_f64")]
    pub zoom: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CastPlayerContentState {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub file_path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownPreviewContentState {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub scroll_position: f64,
    /// Shows the markdown source instead of the rendered page.
    #[serde(default)]
    pub shows_source: bool,
}

/// A plugin-owned view. A plain viewer keeps only its icon; a panel tab
/// (a sidebar panel shown in a pane, an "island") also keeps its panel id
/// and title, so it comes back after a restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginViewContentState {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default = "default_icon_symbol")]
    pub icon_symbol: String,
    /// The sidebar panel this tab shows; empty for a plugin viewer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub panel: String,
}

impl PluginViewContentState {
    /// A tab that shows the sidebar panel `panel`. An empty title falls
    /// back to the panel id, an empty icon to the default glyph.
    pub fn panel(panel: &str, title: &str, icon_symbol: &str) -> Self {
        let or = |value: &str, fallback: String| if value.is_empty() { fallback } else { value.to_string() };
        Self {
            title: or(title, panel.to_string()),
            icon_symbol: or(icon_symbol, default_icon_symbol()),
            panel: panel.to_string(),
        }
    }
}

/// A sidebar panel that can open as a tab ("island").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PanelInfo {
    pub id: String,
    pub name: String,
    pub icon: String,
}

impl Default for PluginViewContentState {
    fn default() -> Self {
        Self { title: String::new(), icon_symbol: default_icon_symbol(), panel: String::new() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfViewerContentState {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub file_path: String,
    /// Zero-based index of the page shown at the top.
    #[serde(default)]
    pub page_index: i64,
    /// Scale factor; 0 means fit to width.
    #[serde(default)]
    pub zoom: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoPlayerContentState {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub file_path: String,
    /// Playback position in seconds.
    #[serde(default)]
    pub position: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ContentState {
    Terminal(TerminalContentState),
    Browser(BrowserContentState),
    Editor(EditorContentState),
    ImageViewer(ImageViewerContentState),
    PdfViewer(PdfViewerContentState),
    MarkdownPreview(MarkdownPreviewContentState),
    /// Plugin-owned view; its state does not outlive the session.
    PluginView(PluginViewContentState),
    CastPlayer(CastPlayerContentState),
    VideoPlayer(VideoPlayerContentState),
}

impl Default for ContentState {
    fn default() -> Self {
        Self::Terminal(TerminalContentState::default())
    }
}

impl ContentState {
    /// The sidebar panel this tab shows, when it is a panel tab ("island").
    pub fn panel(&self) -> Option<&str> {
        match self {
            Self::PluginView(view) if !view.panel.is_empty() => Some(&view.panel),
            _ => None,
        }
    }

    pub fn content_type(&self) -> ContentType {
        match self {
            Self::Terminal(_) => ContentType::Terminal,
            Self::Browser(_) => ContentType::Browser,
            Self::Editor(_) => ContentType::Editor,
            Self::ImageViewer(_) => ContentType::ImageViewer,
            Self::PdfViewer(_) => ContentType::PdfViewer,
            Self::MarkdownPreview(_) => ContentType::MarkdownPreview,
            Self::PluginView(_) => ContentType::PluginView,
            Self::CastPlayer(_) => ContentType::CastPlayer,
            Self::VideoPlayer(_) => ContentType::VideoPlayer,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Terminal(s) => &s.title,
            Self::Browser(s) => &s.title,
            Self::Editor(s) => &s.title,
            Self::ImageViewer(s) => &s.title,
            Self::PdfViewer(s) => &s.title,
            Self::MarkdownPreview(s) => &s.title,
            Self::PluginView(s) => &s.title,
            Self::CastPlayer(s) => &s.title,
            Self::VideoPlayer(s) => &s.title,
        }
    }

    pub fn set_title(&mut self, title: impl Into<String>) {
        let slot = match self {
            Self::Terminal(s) => &mut s.title,
            Self::Browser(s) => &mut s.title,
            Self::Editor(s) => &mut s.title,
            Self::ImageViewer(s) => &mut s.title,
            Self::PdfViewer(s) => &mut s.title,
            Self::MarkdownPreview(s) => &mut s.title,
            Self::PluginView(s) => &mut s.title,
            Self::CastPlayer(s) => &mut s.title,
            Self::VideoPlayer(s) => &mut s.title,
        };
        *slot = title.into();
    }

    /// The local file this content shows (a `file://` page for a browser).
    pub fn file_path(&self) -> Option<String> {
        let path = match self {
            Self::Editor(s) => s.file_path.clone(),
            Self::ImageViewer(s) => Some(s.file_path.clone()),
            Self::PdfViewer(s) => Some(s.file_path.clone()),
            Self::MarkdownPreview(s) => Some(s.file_path.clone()),
            Self::CastPlayer(s) => Some(s.file_path.clone()),
            Self::VideoPlayer(s) => Some(s.file_path.clone()),
            Self::Browser(s) => path::file_url_path(&s.url),
            Self::Terminal(_) | Self::PluginView(_) => None,
        };
        path.filter(|path| !path.is_empty())
    }

    /// Folder of `file_path`, used as the tab's working directory.
    pub fn file_directory(&self) -> Option<String> {
        self.file_path().map(|path| path::deleting_last_path_component(&path))
    }

    /// State for a `kind` tab showing the file at `file`, titled with its
    /// name; None for types that do not show a file.
    pub fn for_file(file: &str, kind: ContentType) -> Option<Self> {
        let title = path::last_path_component(file).to_string();
        let file_path = file.to_string();
        Some(match kind {
            ContentType::Editor => {
                Self::Editor(EditorContentState { title, file_path: Some(file_path), ..EditorContentState::default() })
            }
            ContentType::ImageViewer => Self::ImageViewer(ImageViewerContentState { title, file_path, zoom: 1.0 }),
            ContentType::PdfViewer => {
                Self::PdfViewer(PdfViewerContentState { title, file_path, ..PdfViewerContentState::default() })
            }
            ContentType::MarkdownPreview => Self::MarkdownPreview(MarkdownPreviewContentState {
                title,
                file_path,
                ..MarkdownPreviewContentState::default()
            }),
            ContentType::CastPlayer => Self::CastPlayer(CastPlayerContentState { title, file_path }),
            ContentType::VideoPlayer => {
                Self::VideoPlayer(VideoPlayerContentState { title, file_path, ..VideoPlayerContentState::default() })
            }
            ContentType::Terminal | ContentType::Browser | ContentType::PluginView => return None,
        })
    }

    /// A fresh state for a new `kind` tab.
    pub fn default_for(kind: ContentType, title: &str, working_directory: &str) -> Self {
        let title = title.to_string();
        match kind {
            ContentType::Terminal => Self::Terminal(TerminalContentState {
                title,
                working_directory: working_directory.to_string(),
                ..TerminalContentState::default()
            }),
            ContentType::Browser => {
                Self::Browser(BrowserContentState { title, url: new_tab_url(), ..BrowserContentState::default() })
            }
            ContentType::Editor => Self::Editor(EditorContentState { title, ..EditorContentState::default() }),
            ContentType::ImageViewer => {
                Self::ImageViewer(ImageViewerContentState { title, file_path: String::new(), zoom: 1.0 })
            }
            ContentType::PdfViewer => Self::PdfViewer(PdfViewerContentState { title, ..Default::default() }),
            ContentType::MarkdownPreview => {
                Self::MarkdownPreview(MarkdownPreviewContentState { title, ..Default::default() })
            }
            ContentType::PluginView => Self::PluginView(PluginViewContentState { title, ..Default::default() }),
            ContentType::CastPlayer => Self::CastPlayer(CastPlayerContentState { title, file_path: String::new() }),
            ContentType::VideoPlayer => Self::VideoPlayer(VideoPlayerContentState { title, ..Default::default() }),
        }
    }

    /// Changes terminal state; does nothing for other content.
    pub fn update_terminal(&mut self, change: impl FnOnce(&mut TerminalContentState)) {
        if let Self::Terminal(state) = self {
            change(state);
        }
    }

    fn payload(&self) -> Result<Value, serde_json::Error> {
        match self {
            Self::Terminal(s) => serde_json::to_value(s),
            Self::Browser(s) => serde_json::to_value(s),
            Self::Editor(s) => serde_json::to_value(s),
            Self::ImageViewer(s) => serde_json::to_value(s),
            Self::PdfViewer(s) => serde_json::to_value(s),
            Self::MarkdownPreview(s) => serde_json::to_value(s),
            Self::PluginView(s) => serde_json::to_value(s),
            Self::CastPlayer(s) => serde_json::to_value(s),
            Self::VideoPlayer(s) => serde_json::to_value(s),
        }
    }

    /// The Swift JSON shape: `{"<type>":{"_0":{…}}}`.
    pub fn to_value(&self) -> Value {
        let mut inner = Map::new();
        inner.insert("_0".into(), self.payload().unwrap_or(Value::Object(Map::new())));
        let mut outer = Map::new();
        outer.insert(self.content_type().raw().into(), Value::Object(inner));
        Value::Object(outer)
    }

    pub fn from_value(value: &Value) -> Result<Self, serde_json::Error> {
        let object = value.as_object().ok_or_else(|| serde_json::Error::custom("content state is not an object"))?;
        let (key, inner) = object
            .iter()
            .next()
            .filter(|_| object.len() == 1)
            .ok_or_else(|| serde_json::Error::custom("content state needs exactly one case"))?;
        let kind = ContentType::from_raw(key)
            .ok_or_else(|| serde_json::Error::custom(format!("unknown content type {key}")))?;
        let payload = inner.get("_0").cloned().unwrap_or(Value::Object(Map::new()));
        fn parse<T: serde::de::DeserializeOwned>(payload: Value) -> Result<T, serde_json::Error> {
            serde_json::from_value(payload)
        }
        Ok(match kind {
            ContentType::Terminal => Self::Terminal(parse(payload)?),
            ContentType::Browser => Self::Browser(parse(payload)?),
            ContentType::Editor => Self::Editor(parse(payload)?),
            ContentType::ImageViewer => Self::ImageViewer(parse(payload)?),
            ContentType::PdfViewer => Self::PdfViewer(parse(payload)?),
            ContentType::MarkdownPreview => Self::MarkdownPreview(parse(payload)?),
            ContentType::PluginView => Self::PluginView(parse(payload)?),
            ContentType::CastPlayer => Self::CastPlayer(parse(payload)?),
            ContentType::VideoPlayer => Self::VideoPlayer(parse(payload)?),
        })
    }
}

impl Serialize for ContentState {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ContentState {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn terminal_saves_only_its_folder() {
        let state = ContentState::Terminal(TerminalContentState {
            title: "zsh".into(),
            working_directory: "/tmp".into(),
            shell_pid: 42,
            foreground_process: "vim".into(),
        });
        assert_eq!(state.to_value(), json!({"terminal": {"_0": {"workingDirectory": "/tmp"}}}));
        let back = ContentState::from_value(&state.to_value()).unwrap();
        assert_eq!(back.title(), "");
        assert!(matches!(back, ContentState::Terminal(ref s) if s.working_directory == "/tmp" && s.shell_pid == 0));
    }

    #[test]
    fn swift_shapes_decode() {
        let editor = ContentState::from_value(&json!({"editor": {"_0": {
            "title": "a.rs", "filePath": "/x/a.rs", "isDirty": false, "cursorLine": 3, "cursorColumn": 7
        }}}))
        .unwrap();
        assert_eq!(editor.file_directory().as_deref(), Some("/x"));
        assert_eq!(editor.title(), "a.rs");

        // Sessions from before `showsSource` lack the key.
        let markdown = ContentState::from_value(&json!({"markdownPreview": {"_0": {
            "title": "R", "filePath": "/r.md", "scrollPosition": 12.5
        }}}))
        .unwrap();
        assert!(
            matches!(markdown, ContentState::MarkdownPreview(ref s) if !s.shows_source && s.scroll_position == 12.5)
        );

        let plugin = ContentState::from_value(&json!({"pluginView": {"_0": {"iconSymbol": "star"}}})).unwrap();
        assert_eq!(plugin.to_value(), json!({"pluginView": {"_0": {"iconSymbol": "star"}}}));

        assert!(ContentState::from_value(&json!({"hologram": {"_0": {}}})).is_err());
    }

    #[test]
    fn editor_without_file_omits_the_key() {
        let value = ContentState::default_for(ContentType::Editor, "Untitled", "~").to_value();
        assert_eq!(
            value,
            json!({"editor": {"_0": {"title": "Untitled", "isDirty": false, "cursorLine": 1, "cursorColumn": 1}}})
        );
    }

    #[test]
    fn browser_file_pages_have_a_path() {
        let page = ContentState::Browser(BrowserContentState {
            url: "file:///Users/me/site/index%20a.html".into(),
            ..Default::default()
        });
        assert_eq!(page.file_path().as_deref(), Some("/Users/me/site/index a.html"));
        assert_eq!(page.file_directory().as_deref(), Some("/Users/me/site"));
        let web = ContentState::Browser(BrowserContentState { url: "https://boo.dev".into(), ..Default::default() });
        assert_eq!(web.file_path(), None);
    }

    #[test]
    fn for_file_titles_with_the_name() {
        let pdf = ContentState::for_file("/docs/manual.pdf", ContentType::PdfViewer).unwrap();
        assert_eq!(pdf.title(), "manual.pdf");
        assert_eq!(pdf.content_type(), ContentType::PdfViewer);
        assert!(ContentState::for_file("/x", ContentType::Terminal).is_none());
        let empty = ContentState::default_for(ContentType::ImageViewer, "Image", "~");
        assert_eq!(empty.file_path(), None);
    }

    #[test]
    fn raw_names_round_trip() {
        for kind in ContentType::ALL {
            assert_eq!(ContentType::from_raw(kind.raw()), Some(kind));
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(kind.raw()));
        }
    }

    #[test]
    fn set_title_reaches_every_case() {
        for kind in ContentType::ALL {
            let mut state = ContentState::default_for(kind, "a", "/");
            state.set_title("b");
            assert_eq!(state.title(), "b");
        }
    }
}
