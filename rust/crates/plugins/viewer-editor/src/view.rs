//! The egui side of an editor tab.

use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use boo_plugin::egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use boo_plugin::egui::{self, Color32, FontId, Frame, Key, Modifiers, TextBuffer, TextStyle, Ui};
use boo_plugin::poll::{waker, Task};
use boo_plugin::style::{Button, ButtonSize, Icon, Space, Type};
use boo_plugin::{ui as kit, Confirm, Id, PluginContext, Theme};

use crate::document::{self, Document, Loaded};
use crate::highlight::{self, Language, Token};

/// Above this size the editor shows plain text: highlighting re-runs on every edit.
const MAX_HIGHLIGHT_BYTES: usize = 1024 * 1024;
/// Command prefix of a confirmed reload; the tab id follows.
pub const RELOAD_PREFIX: &str = "editor.reload:";
const WATCH_INTERVAL: Duration = Duration::from_millis(1500);
/// The width of the find field.
const FIND_FIELD_WIDTH: f32 = 220.0;

#[derive(Default)]
struct Find {
    open: bool,
    query: String,
    matches: Vec<Range<usize>>,
    current: Option<usize>,
    focus_query: bool,
}

/// The highlighted layout of the text it was built for.
struct Highlight {
    source: String,
    font: FontId,
    dark: bool,
    job: LayoutJob,
}

pub struct EditorTab {
    pub path: Option<PathBuf>,
    doc: Option<Document>,
    loading: Option<Task<Loaded>>,
    watching: Option<Task<Option<SystemTime>>>,
    last_watch: Instant,
    error: Option<String>,
    language: Option<&'static Language>,
    highlight: Option<Highlight>,
    find: Find,
    /// One-based line and column of the cursor.
    cursor: (usize, usize),
    /// A byte range to select on the next frame, scrolled into view.
    select: Option<Range<usize>>,
    /// Where the saved session left the cursor, applied after the first load.
    restore: Option<(i64, i64)>,
}

impl EditorTab {
    /// A tab for `path` (`None`: an untitled scratch buffer); `cursor` is the
    /// saved one-based line and column.
    pub fn new(path: Option<PathBuf>, cursor: (i64, i64)) -> Self {
        let language = path.as_ref().and_then(|p| highlight::language_for(&p.to_string_lossy()));
        let doc = match &path {
            Some(_) => None,
            None => Some(Document::new(PathBuf::new(), Loaded { text: String::new(), blocked: None, modified: None })),
        };
        Self {
            path,
            doc,
            loading: None,
            watching: None,
            last_watch: Instant::now(),
            error: None,
            language,
            highlight: None,
            find: Find::default(),
            cursor: (1, 1),
            select: None,
            restore: Some(cursor).filter(|c| *c != (1, 1)),
        }
    }

    /// Moves the cursor to one-based `line` and `column`, now or once loaded.
    pub fn jump(&mut self, line: i64, column: i64) {
        match &self.doc {
            Some(doc) => self.select = offset_of(&doc.text, line, column).map(|o| o..o),
            None => self.restore = Some((line, column)),
        }
    }

    /// The cursor to save: `None` until the saved cursor has been applied.
    pub fn saved_cursor(&self) -> Option<(usize, usize)> {
        (self.doc.is_some() && self.restore.is_none() && self.select.is_none()).then_some(self.cursor)
    }

    pub fn dirty(&self) -> bool {
        self.path.is_some() && self.doc.as_ref().is_some_and(Document::dirty)
    }

    pub fn save(&mut self) -> Result<(), String> {
        if self.path.is_none() {
            return Err("This editor tab has no file to save to.".into());
        }
        let Some(doc) = self.doc.as_mut() else { return Ok(()) };
        let result = doc.save();
        self.error = result.as_ref().err().cloned();
        result
    }

    /// Starts and collects the background load and the disk watch.
    fn poll(&mut self, ctx: &egui::Context) {
        let Some(path) = self.path.clone() else { return };
        if self.doc.is_none() && self.loading.is_none() {
            let path = path.clone();
            self.loading = Some(Task::spawn(Some(waker(ctx)), move || document::load(&path)));
        }
        if let Some(loaded) = self.loading.as_mut().and_then(Task::take) {
            self.loading = None;
            match self.doc.as_mut() {
                Some(doc) => {
                    doc.disk_changed(loaded);
                }
                None => {
                    let doc = Document::new(path.clone(), loaded);
                    if let Some((line, column)) = self.restore.take() {
                        self.select =
                            Some(offset_of(&doc.text, line, column).into_iter().map(|o| o..o).next().unwrap_or(0..0));
                    }
                    self.doc = Some(doc);
                }
            }
        }
        let Some(doc) = self.doc.as_ref() else { return };
        if let Some(stamp) = self.watching.as_mut().and_then(Task::take) {
            self.watching = None;
            if stamp.is_some() && stamp != doc.modified && self.loading.is_none() {
                let path = path.clone();
                self.loading = Some(Task::spawn(Some(waker(ctx)), move || document::load(&path)));
            }
        }
        if self.watching.is_none() && self.loading.is_none() && self.last_watch.elapsed() >= WATCH_INTERVAL {
            self.last_watch = Instant::now();
            self.watching = Some(Task::spawn(None, move || document::modified(&path)));
        }
        ctx.request_repaint_after(WATCH_INTERVAL);
    }

    pub fn show(&mut self, ui: &mut Ui, tab: Id, cx: &mut PluginContext) {
        self.poll(ui.ctx());
        let theme = cx.theme.clone();
        let text_id = ui.make_persistent_id(("boo-editor", tab.0));
        let focused = ui.memory(|m| m.has_focus(text_id));
        let hovered = ui.rect_contains_pointer(ui.max_rect());

        if focused && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            match self.save() {
                Ok(()) => cx.host.toast("Saved"),
                Err(error) => cx.host.toast(&error),
            }
        }
        if (focused || hovered || self.find.open) && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.find.open = true;
            self.find.focus_query = true;
        }

        self.header(ui, tab, &theme, cx);
        let Some(doc) = self.doc.as_ref() else {
            ui.add_space(Space::MD);
            kit::empty(ui, &theme, "Loading…");
            return;
        };
        if let Some(reason) = doc.blocked.clone() {
            ui.add_space(Space::MD);
            kit::empty(ui, &theme, &reason);
            if let Some(path) = &self.path {
                if ui.add(Button::secondary("Open with default app")).clicked() {
                    cx.host.open_external(&path.to_string_lossy());
                }
            }
            return;
        }
        if self.find.open {
            self.find_bar(ui, &theme, text_id);
        }

        let font = TextStyle::Monospace.resolve(ui.style());
        let row_height = ui.fonts_mut(|f| f.row_height(&font));
        self.editor(ui, &theme, text_id, font, row_height);
        self.status_line(ui, &theme);
    }

    /// Drops the buffer's edits and reads the file again.
    pub fn reload(&mut self) {
        if let (Some(path), Some(doc)) = (self.path.clone(), self.doc.as_mut()) {
            doc.revert(document::load(&path));
        }
    }

    fn header(&mut self, ui: &mut Ui, tab: Id, theme: &Theme, cx: &mut PluginContext) {
        let dirty = self.dirty();
        ui.horizontal(|ui| {
            let name = self.path.as_ref().map_or_else(|| "Untitled".to_string(), |p| p.display().to_string());
            let mark = if dirty { " \u{2022}" } else { "" };
            ui.label(Type::Body.rich(format!("{name}{mark}")).color(theme.muted));
            if let Some(error) = &self.error {
                ui.colored_label(theme.red, error);
            }
        });
        let conflict = self.doc.as_ref().is_some_and(|d| d.conflict);
        if conflict {
            ui.horizontal(|ui| {
                ui.colored_label(theme.yellow, "The file changed on disk.");
                if ui.add(Button::destructive("Reload").size(ButtonSize::Sm)).clicked() {
                    cx.host.confirm(
                        Confirm::new("Reload from disk?", "Reload", format!("{RELOAD_PREFIX}{tab}"))
                            .message("Your unsaved changes in this tab will be lost.")
                            .destructive(),
                    );
                }
                if ui.add(Button::secondary("Keep my changes").size(ButtonSize::Sm)).clicked() {
                    if let Some(doc) = self.doc.as_mut() {
                        doc.conflict = false;
                    }
                }
                if let Some(path) = &self.path {
                    if ui.add(Button::plain("Reveal").size(ButtonSize::Sm)).clicked() {
                        cx.host.reveal(&path.to_string_lossy());
                    }
                }
            });
        }
    }

    fn find_bar(&mut self, ui: &mut Ui, theme: &Theme, text_id: egui::Id) {
        let Some(doc) = self.doc.as_ref() else { return };
        let mut step: Option<bool> = None;
        let mut close = false;
        ui.horizontal(|ui| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.find.query).hint_text("Find").desired_width(FIND_FIELD_WIDTH),
            );
            if self.find.focus_query {
                response.request_focus();
                self.find.focus_query = false;
            }
            if response.changed() {
                self.find.matches = document::find_all(&doc.text, &self.find.query);
                self.find.current = None;
                step = Some(true);
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                step = Some(!ui.input(|i| i.modifiers.shift));
                response.request_focus();
            }
            if response.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                close = true;
            }
            let count = self.find.matches.len();
            let label = match self.find.current {
                Some(i) if count > 0 => format!("{} of {count}", i + 1),
                _ if self.find.query.is_empty() => String::new(),
                _ => format!("{count} found"),
            };
            ui.label(Type::Body.rich(label).color(if count == 0 && !self.find.query.is_empty() {
                theme.red
            } else {
                theme.muted
            }));
            if kit::tool_button(ui, Icon::ArrowUp, "Previous (Shift+Return)").clicked() {
                step = Some(false);
            }
            if kit::tool_button(ui, Icon::ArrowDown, "Next (Return)").clicked() {
                step = Some(true);
            }
            if kit::tool_button(ui, Icon::X, "Close (Escape)").clicked() {
                close = true;
            }
        });
        if let Some(forward) = step {
            // Matches go stale while typing in the text; refresh before stepping.
            self.find.matches = document::find_all(&doc.text, &self.find.query);
            let from = match (self.find.current, forward) {
                (Some(i), true) => self.find.matches.get(i).map_or(0, |m| m.start + 1),
                (Some(i), false) => self.find.matches.get(i).map_or(0, |m| m.start),
                (None, _) => document::byte_offset(&doc.text, cursor_char(ui.ctx(), text_id)),
            };
            self.find.current = document::next_match(&self.find.matches, from, forward);
            self.select = self.find.current.and_then(|i| self.find.matches.get(i).cloned());
        }
        if close {
            self.find.open = false;
            ui.memory_mut(|m| m.request_focus(text_id));
        }
    }

    fn editor(&mut self, ui: &mut Ui, theme: &Theme, text_id: egui::Id, font: FontId, row_height: f32) {
        let Some(doc) = self.doc.as_mut() else { return };
        let mut scroll_to: Option<f32> = None;
        if let Some(range) = self.select.take() {
            let start = document::char_index(&doc.text, range.start);
            let end = document::char_index(&doc.text, range.end);
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), text_id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(start), CCursor::new(end))));
            state.store(ui.ctx(), text_id);
            let line = document::line_column(&doc.text, range.start).0;
            scroll_to = Some(((line as f32 - 1.0) * row_height - ui.available_height() / 3.0).max(0.0));
            if !self.find.open {
                ui.memory_mut(|m| m.request_focus(text_id));
            }
        }

        let lines = doc.text.as_bytes().iter().filter(|b| **b == b'\n').count() + 1;
        let digits = lines.to_string().len().max(3);
        let colors = Colors::new(theme);
        let language = self.language.filter(|_| doc.text.len() <= MAX_HIGHLIGHT_BYTES);
        let cache = &mut self.highlight;

        let mut area = egui::ScrollArea::both().id_salt(text_id).auto_shrink([false, false]);
        if let Some(y) = scroll_to {
            area = area.vertical_scroll_offset(y);
        }
        let output = area.show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = Space::MD;
                let gutter: String = (1..=lines).map(|n| format!("{n:>digits$}\n")).collect();
                let mut job = LayoutJob::default();
                job.append(
                    &gutter,
                    0.0,
                    TextFormat {
                        font_id: font.clone(),
                        color: colors.gutter,
                        line_height: Some(row_height),
                        ..Default::default()
                    },
                );
                // Matches the text field's top margin so the numbers line up.
                ui.vertical(|ui| {
                    ui.add_space(Space::XXS);
                    ui.label(job);
                });
                let mut layouter = |ui: &Ui, buf: &dyn TextBuffer, _wrap: f32| {
                    let text = buf.as_str();
                    let fresh =
                        cache.as_ref().is_some_and(|h| h.source == text && h.font == font && h.dark == colors.dark);
                    if !fresh {
                        *cache = Some(Highlight {
                            source: text.to_string(),
                            font: font.clone(),
                            dark: colors.dark,
                            job: layout(text, language, &font, row_height, &colors),
                        });
                    }
                    let job = cache.as_ref().map(|h| h.job.clone()).unwrap_or_default();
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                egui::TextEdit::multiline(&mut doc.text)
                    .id(text_id)
                    .font(font.clone())
                    .code_editor()
                    .frame(Frame::NONE.inner_margin(Space::margin_xy(0.0, Space::XXS)))
                    .background_color(theme.background)
                    .desired_width(f32::INFINITY)
                    .min_size(ui.available_size())
                    .layouter(&mut layouter)
                    .show(ui)
            })
            .inner
        });
        let output = output.inner;
        if let Some(range) = output.cursor_range {
            let offset = document::byte_offset(&doc.text, range.primary.index.0);
            self.cursor = document::line_column(&doc.text, offset);
        }
        if output.response.changed() {
            self.error = None;
        }
    }

    fn status_line(&self, ui: &mut Ui, theme: &Theme) {
        ui.horizontal(|ui| {
            let (line, column) = self.cursor;
            let language = self.language.map_or("Plain Text", |l| l.name);
            ui.label(
                Type::Caption
                    .rich(format!("Ln {line}, Col {column}  \u{00b7}  {language}  \u{00b7}  UTF-8"))
                    .color(theme.muted),
            );
        });
    }
}

/// The char index of the cursor of text field `id`.
fn cursor_char(ctx: &egui::Context, id: egui::Id) -> usize {
    egui::text_edit::TextEditState::load(ctx, id).and_then(|s| s.cursor.char_range()).map_or(0, |r| r.primary.index.0)
}

/// Byte offset of one-based `line` and `column` in `text`, clamped.
fn offset_of(text: &str, line: i64, column: i64) -> Option<usize> {
    let line = usize::try_from(line.max(1)).ok()? - 1;
    let start = if line == 0 { 0 } else { text.match_indices('\n').nth(line - 1).map_or(text.len(), |(i, _)| i + 1) };
    let rest = &text[start..];
    let line_len = rest.find('\n').unwrap_or(rest.len());
    let column = usize::try_from(column.max(1)).ok()? - 1;
    Some(start + rest[..line_len].char_indices().nth(column).map_or(line_len, |(i, _)| i))
}

struct Colors {
    plain: Color32,
    comment: Color32,
    string: Color32,
    number: Color32,
    keyword: Color32,
    gutter: Color32,
    dark: bool,
}

impl Colors {
    fn new(theme: &Theme) -> Self {
        Self {
            plain: theme.foreground,
            comment: theme.muted,
            string: theme.green,
            number: theme.yellow,
            keyword: theme.ansi[5],
            gutter: theme.muted.gamma_multiply(0.8),
            dark: theme.dark,
        }
    }

    fn of(&self, token: Token) -> Color32 {
        match token {
            Token::Plain => self.plain,
            Token::Comment => self.comment,
            Token::String => self.string,
            Token::Number => self.number,
            Token::Keyword => self.keyword,
        }
    }
}

fn layout(text: &str, language: Option<&Language>, font: &FontId, row_height: f32, colors: &Colors) -> LayoutJob {
    let format =
        |color| TextFormat { font_id: font.clone(), color, line_height: Some(row_height), ..Default::default() };
    let mut job = LayoutJob { keep_trailing_whitespace: true, ..Default::default() };
    job.wrap.max_width = f32::INFINITY;
    match language {
        Some(language) => {
            for (range, token) in highlight::tokenize(text, language) {
                job.append(&text[range], 0.0, format(colors.of(token)));
            }
        }
        None => job.append(text, 0.0, format(colors.plain)),
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_cursor_maps_to_an_offset() {
        let text = "ab\ncdé\nf";
        assert_eq!(offset_of(text, 1, 1), Some(0));
        assert_eq!(offset_of(text, 2, 3), Some(5));
        assert_eq!(offset_of(text, 2, 99), Some(7));
        assert_eq!(offset_of(text, 9, 1), Some(text.len()));
    }

    #[test]
    fn layout_covers_the_text() {
        let colors = Colors::new(&Theme::default());
        let font = Type::MonoBody.font();
        let lang = highlight::language_for("a.rs");
        let job = layout("fn x() {}", lang, &font, 14.0, &colors);
        assert_eq!(job.text, "fn x() {}");
        assert_eq!(job.sections[0].format.color, colors.keyword);
        let plain = layout("fn", None, &font, 14.0, &colors);
        assert_eq!(plain.sections.len(), 1);
    }

    #[test]
    fn untitled_tabs_are_never_dirty_and_refuse_to_save() {
        let mut tab = EditorTab::new(None, (1, 1));
        tab.doc.as_mut().unwrap().text.push('x');
        assert!(!tab.dirty());
        assert!(tab.save().is_err());
    }

    #[test]
    fn jumps_wait_for_the_text_and_hide_the_cursor_until_applied() {
        let mut tab = EditorTab::new(None, (1, 1));
        tab.doc.as_mut().unwrap().text = "ab\ncdef".into();
        assert_eq!(tab.saved_cursor(), Some((1, 1)));
        tab.jump(2, 3);
        assert_eq!(tab.select, Some(5..5));
        assert_eq!(tab.saved_cursor(), None);

        let mut pending = EditorTab::new(Some(PathBuf::from("/nowhere")), (4, 2));
        assert_eq!(pending.saved_cursor(), None);
        pending.jump(7, 1);
        assert_eq!(pending.restore, Some((7, 1)));
    }
}
