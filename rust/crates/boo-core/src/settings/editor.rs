//! Recording, content and built-in editor settings.

use super::{
    json, AppSettings, EditorAutosave, EditorCursorStyle, EditorRenderWhitespace, LinkOpenMode, MarkdownOpenMode,
    RecordingStopAction, SettingsStore, DEFAULT_RECORDING_TEMPLATE,
};
use crate::content::{self, ContentType};
use serde_json::Value;

impl<S: SettingsStore> AppSettings<S> {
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
}
