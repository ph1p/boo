//! The editor settings, read once a frame.

use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Whitespace {
    None,
    /// Every blank except single spaces between words.
    Boundary,
    /// Blanks inside a selection.
    #[default]
    Selection,
    Trailing,
    All,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum CursorStyle {
    #[default]
    Line,
    Block,
    Underline,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Autosave {
    #[default]
    Off,
    AfterDelay,
    OnFocusChange,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Prefs {
    pub(super) tab_size: usize,
    pub(super) insert_spaces: bool,
    pub(super) detect_indent: bool,
    pub(super) word_wrap: bool,
    pub(super) line_numbers: bool,
    pub(super) whitespace: Whitespace,
    pub(super) bracket_colors: bool,
    pub(super) status_strip: bool,
    /// The column of the ruler; 0 shows none.
    pub(super) ruler: usize,
    pub(super) cursor: CursorStyle,
    pub(super) blink: bool,
    pub(super) autosave: Autosave,
    pub(super) trim_trailing: bool,
    pub(super) final_newline: bool,
    pub(super) reload_external: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            tab_size: TAB_WIDTH,
            insert_spaces: true,
            detect_indent: true,
            word_wrap: false,
            line_numbers: true,
            whitespace: Whitespace::default(),
            bracket_colors: true,
            status_strip: true,
            ruler: 0,
            cursor: CursorStyle::default(),
            blink: true,
            autosave: Autosave::default(),
            trim_trailing: false,
            final_newline: false,
            reload_external: true,
        }
    }
}

impl Prefs {
    pub(super) fn read(cx: &PluginContext) -> Self {
        let d = Self::default();
        let int = |key, default: usize| cx.setting_f64(key, default as f64).max(0.0) as usize;
        Self {
            tab_size: int("editorTabSize", d.tab_size).clamp(1, 16),
            insert_spaces: cx.setting_bool("editorInsertSpaces", d.insert_spaces),
            detect_indent: cx.setting_bool("editorDetectIndentation", d.detect_indent),
            word_wrap: cx.setting_bool("editorWordWrap", d.word_wrap),
            line_numbers: cx.setting_bool("editorLineNumbers", d.line_numbers),
            whitespace: match cx.setting_string("editorRenderWhitespace", "selection").as_str() {
                "none" => Whitespace::None,
                "boundary" => Whitespace::Boundary,
                "trailing" => Whitespace::Trailing,
                "all" => Whitespace::All,
                _ => Whitespace::Selection,
            },
            bracket_colors: cx.setting_bool("editorBracketPairColors", d.bracket_colors),
            status_strip: cx.setting_bool("editorShowStatusStrip", d.status_strip),
            ruler: int("editorRulerColumn", 0).min(LINE_CLIP),
            cursor: match cx.setting_string("editorCursorStyle", "line").as_str() {
                "block" => CursorStyle::Block,
                "underline" => CursorStyle::Underline,
                _ => CursorStyle::Line,
            },
            blink: cx.setting_bool("editorCursorBlinking", d.blink),
            autosave: match cx.setting_string("editorAutosave", "off").as_str() {
                "afterDelay" => Autosave::AfterDelay,
                "onFocusChange" => Autosave::OnFocusChange,
                _ => Autosave::Off,
            },
            trim_trailing: cx.setting_bool("editorTrimTrailingWhitespace", d.trim_trailing),
            final_newline: cx.setting_bool("editorInsertFinalNewline", d.final_newline),
            reload_external: cx.setting_bool("editorReloadOnExternalChange", d.reload_external),
        }
    }

    /// One indent level for `doc`: what the file uses when detection is on
    /// and it shows one, else a tab or `tab_size` spaces.
    pub(super) fn indent(&self, doc: &Document) -> String {
        match &doc.detected_indent {
            Some(found) if self.detect_indent => found.clone(),
            _ if !self.insert_spaces => "\t".into(),
            _ => " ".repeat(self.tab_size),
        }
    }
}

/// Which blanks of `text` (one line) `mode` shows, as char indices; `selected`
/// says whether a char index lies in a selection.
pub(super) fn shown_blanks(text: &str, mode: Whitespace, selected: impl Fn(usize) -> bool) -> Vec<usize> {
    if mode == Whitespace::None {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().take(LINE_CLIP).collect();
    let blank = |i: usize| chars.get(i).is_some_and(|c| *c == ' ' || *c == '\t');
    let lead = chars.iter().take_while(|c| **c == ' ' || **c == '\t').count();
    let trail = chars.len() - chars.iter().rev().take_while(|c| **c == ' ' || **c == '\t').count();
    (0..chars.len())
        .filter(|&i| blank(i))
        .filter(|&i| match mode {
            Whitespace::None => false,
            Whitespace::All => true,
            Whitespace::Trailing => i >= trail,
            Whitespace::Selection => selected(i),
            Whitespace::Boundary => {
                chars[i] == '\t' || i < lead || i >= trail || blank(i + 1) || (i > 0 && blank(i - 1))
            }
        })
        .collect()
}
