//! The egui side of an editor tab: a custom text widget that lays out and
//! paints only the visible lines, so a huge file opens and scrolls without lag.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use boo_plugin::egui::text::{CCursor, LayoutJob, TextFormat};
use boo_plugin::egui::{
    self, Align, Color32, CursorIcon, Event, EventFilter, FontId, Galley, Key, Modifiers, Pos2, Rect, Sense, Stroke,
    TextStyle, Ui, Vec2,
};
use boo_plugin::poll::{waker, Task};
use boo_plugin::style::{Button, ButtonSize, Icon, IconSize, Space, Type};
use boo_plugin::ui::Edge;
use boo_plugin::{ui as kit, Confirm, Id, PluginContext, Theme};

use crate::commands::Move;
use crate::document::{self, Document, Loaded};
use crate::grammars::{self, State as GrammarState};
use crate::highlight::{self, Kind, Language, Span};
use crate::search::{self, Query};
use crate::selection::Sel;

mod find;
mod input;
mod prefs;
mod render;

use input::*;
use prefs::*;
pub use render::syntax_color;
use render::*;

/// Above this size the editor shows plain text and does not wrap.
const MAX_HIGHLIGHT_BYTES: usize = 2 * 1024 * 1024;
/// Up to this size a highlight runs on the UI thread, in the frame of the edit.
const SYNC_HIGHLIGHT_BYTES: usize = 128 * 1024;
/// Command prefix of a confirmed reload; the tab id follows.
pub const RELOAD_PREFIX: &str = "editor.reload:";
const WATCH_INTERVAL: Duration = Duration::from_millis(1500);
/// The narrowest the find field gets.
const FIND_FIELD_WIDTH: f32 = 300.0;
/// How wide a tab stop is, in columns, unless the settings say otherwise.
const TAB_WIDTH: usize = 4;
/// Longer lines are drawn cut off here, to keep layout cheap.
const LINE_CLIP: usize = 4000;
/// How long the cursor stays on, and then off, while it blinks.
const BLINK: Duration = Duration::from_millis(530);
/// How long after the last edit an `afterDelay` autosave runs.
const AUTOSAVE_DELAY: Duration = Duration::from_millis(1000);
/// The width of the match marks on the scrollbar.
const TICK_WIDTH: f32 = 6.0;

/// How the next frame scrolls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Reveal {
    #[default]
    None,
    /// Just far enough to see the cursor.
    Cursor,
    /// The cursor in the middle of the view.
    Center,
}

#[derive(Default)]
struct Find {
    open: bool,
    replace: bool,
    query: Query,
    replacement: String,
    matches: Vec<Range<usize>>,
    /// What is wrong with a regex query.
    error: Option<String>,
    /// The text version and query the matches were found for.
    computed: Option<(u64, Query)>,
    focus_query: bool,
    /// Where Up and Down in the field are in the recent queries, and what
    /// was typed before the walk started.
    history: Option<usize>,
    draft: String,
}

impl Find {
    fn refresh(&mut self, doc: &Document) {
        if let Some(scope) = self.query.scope.as_mut() {
            let len = doc.len_chars();
            *scope = scope.start.min(len)..scope.end.min(len);
        }
        let key = (doc.version(), self.query.clone());
        if self.computed.as_ref() != Some(&key) {
            match search::find(doc, &self.query) {
                Ok(matches) => {
                    self.matches = matches;
                    self.error = None;
                }
                Err(error) => {
                    self.matches.clear();
                    self.error = Some(error);
                }
            }
            self.computed = Some(key);
        }
    }

    /// The index of the match the primary selection sits on.
    fn current(&self, doc: &Document) -> Option<usize> {
        let range = doc.primary().range();
        self.matches.binary_search_by_key(&range.start, |m| m.start).ok().filter(|i| self.matches[*i] == range)
    }

    /// Keeps the scope around the same text after replacing `removed` chars
    /// inside it with `inserted` ones.
    fn shift_scope(&mut self, removed: usize, inserted: usize) {
        if let Some(scope) = self.query.scope.as_mut() {
            scope.end = (scope.end + inserted).saturating_sub(removed).max(scope.start);
        }
    }

    /// Puts the next older (`up`) or newer recent query in the field.
    /// Returns whether the text changed.
    fn walk_history(&mut self, up: bool) -> bool {
        let recent = search::history();
        let next = match (self.history, up) {
            (None, false) => return false,
            (None, true) => {
                self.draft = self.query.text.clone();
                // The newest entry is often what the field already holds.
                recent.iter().position(|q| *q != self.query.text)
            }
            (Some(i), true) => Some((i + 1).min(recent.len().saturating_sub(1))),
            (Some(0), false) => {
                self.history = None;
                self.query.text = std::mem::take(&mut self.draft);
                return true;
            }
            (Some(i), false) => Some(i - 1),
        };
        let Some(i) = next.filter(|i| *i < recent.len()) else { return false };
        self.history = Some(i);
        self.query.text = recent[i].clone();
        true
    }
}
/// Highlight results for one text version.
#[derive(Default)]
struct Highlights {
    spans: Vec<Span>,
    /// The text version the spans belong to.
    version: Option<u64>,
    pending: Option<(u64, Task<Vec<Span>>)>,
    /// The grammar generation the spans were made with: a newly installed
    /// grammar highlights the text again.
    generation: u64,
}

/// What a batch of key events asks of the tab beyond editing.
#[derive(Default, Debug, PartialEq, Eq)]
struct Requests {
    save: bool,
    find: bool,
    replace: bool,
    escape: bool,
    /// Toggle line comments, which needs the language.
    comment: bool,
}

pub struct EditorTab {
    pub path: Option<PathBuf>,
    doc: Option<Document>,
    loading: Option<Task<Loaded>>,
    watching: Option<Task<Option<SystemTime>>>,
    last_watch: Instant,
    error: Option<String>,
    language: Option<&'static Language>,
    highlights: Highlights,
    find: Find,
    /// One-based line and column of the primary cursor.
    cursor: (usize, usize),
    /// A char range to select on the next frame, scrolled into view.
    select: Option<Range<usize>>,
    /// Where the saved session left the cursor, applied after the first load.
    restore: Option<(i64, i64)>,
    reveal: Reveal,
    /// The anchor of a mouse drag in progress.
    drag: Option<usize>,
    /// The longest line, in chars, for the text version it was counted for.
    widest: (u64, usize),
    /// Drawn inside another viewer, which shows the file name itself.
    embedded: bool,
    /// Command prefix of a confirmed reload, routed to the viewer that owns the tab.
    reload_prefix: &'static str,
    /// The settings, as of this frame.
    prefs: Prefs,
    /// Where each line's rows start when lines wrap.
    rows: RowMap,
    /// The last typing or click, which restarts the cursor blink.
    last_input: Instant,
    /// When the buffer last changed and has not been saved since.
    edited: Option<Instant>,
    /// The text version `edited` was last checked against.
    seen_version: u64,
    /// Whether the text had the keyboard last frame.
    had_focus: bool,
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
            highlights: Highlights::default(),
            find: Find::default(),
            cursor: (1, 1),
            select: None,
            restore: Some(cursor).filter(|c| *c != (1, 1)),
            reveal: Reveal::None,
            drag: None,
            widest: (u64::MAX, 0),
            embedded: false,
            reload_prefix: RELOAD_PREFIX,
            prefs: Prefs::default(),
            rows: RowMap::default(),
            last_input: Instant::now(),
            edited: None,
            seen_version: 0,
            had_focus: false,
        }
    }

    /// An editor inside another viewer: no file name bar, and a confirmed
    /// reload comes back as `reload_prefix` plus the tab id.
    pub fn embedded(mut self, reload_prefix: &'static str) -> Self {
        self.embedded = true;
        self.reload_prefix = reload_prefix;
        self
    }

    /// The version of the loaded text; it changes with every edit.
    pub fn version(&self) -> Option<u64> {
        self.doc.as_ref().map(Document::version)
    }

    /// The text of the buffer, edits included, once loaded.
    pub fn text(&self) -> Option<String> {
        self.doc.as_ref().map(Document::text)
    }

    /// Moves the cursor to one-based `line` and `column`, now or once loaded.
    pub fn jump(&mut self, line: i64, column: i64) {
        match &self.doc {
            Some(doc) => {
                let at = doc.offset_of(line, column);
                self.select = Some(at..at);
            }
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
        self.save_keeping(&[])
    }

    /// Tidies the text as the settings ask, sparing the lines in `keep`,
    /// and writes it.
    fn save_keeping(&mut self, keep: &[usize]) -> Result<(), String> {
        if self.path.is_none() {
            return Err("This editor tab has no file to save to.".into());
        }
        let Some(doc) = self.doc.as_mut() else { return Ok(()) };
        // Two trailing spaces are a line break in markdown.
        let markdown = self.language.is_some_and(|l| l.name == "Markdown");
        doc.tidy(self.prefs.trim_trailing && !markdown, self.prefs.final_newline, keep, Instant::now());
        let result = doc.save();
        self.error = result.as_ref().err().cloned();
        if result.is_ok() {
            self.edited = None;
        }
        result
    }

    /// Saves as the autosave setting asks: quietly, never over a conflict,
    /// and leaving the whitespace on the cursor lines alone.
    fn autosave(&mut self, ctx: &egui::Context, lost_focus: bool) {
        let Some(doc) = self.doc.as_ref() else { return };
        if doc.version() != self.seen_version {
            self.seen_version = doc.version();
            self.edited = doc.dirty().then(Instant::now);
        }
        if self.path.is_none() || !doc.dirty() || doc.conflict || doc.blocked.is_some() {
            return;
        }
        let due = match self.prefs.autosave {
            Autosave::Off => false,
            Autosave::OnFocusChange => lost_focus,
            Autosave::AfterDelay => {
                let since = self.edited.map_or(AUTOSAVE_DELAY, |at| at.elapsed());
                if since < AUTOSAVE_DELAY {
                    ctx.request_repaint_after(AUTOSAVE_DELAY - since);
                }
                since >= AUTOSAVE_DELAY
            }
        };
        if due {
            let keep: Vec<usize> = doc.sels().iter().map(|s| doc.line_of(s.head)).collect();
            let _ = self.save_keeping(&keep);
        }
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
                    doc.disk_changed(loaded, self.prefs.reload_external);
                }
                None => {
                    let mut doc = Document::new(path.clone(), loaded);
                    if let Some((line, column)) = self.restore.take() {
                        let at = doc.offset_of(line, column);
                        doc.set_selection(Sel::cursor(at));
                        self.select = Some(at..at);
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

    /// Keeps the syntax spans current: small texts re-highlight at once, big
    /// ones in the background (the old spans stay until the new ones land).
    fn refresh_highlights(&mut self, ctx: &egui::Context) {
        let (Some(doc), Some(language)) = (self.doc.as_ref(), self.language) else { return };
        let hl = &mut self.highlights;
        if let Some((version, task)) = hl.pending.as_mut() {
            if let Some(spans) = task.take() {
                hl.spans = spans;
                hl.version = Some(*version);
                hl.pending = None;
            }
        }
        let generation = grammars::generation();
        if hl.generation != generation && hl.pending.is_none() {
            hl.generation = generation;
            hl.version = None;
        }
        let version = doc.version();
        if hl.version == Some(version) || hl.pending.is_some() {
            return;
        }
        let bytes = doc.rope().len_bytes();
        if bytes > MAX_HIGHLIGHT_BYTES {
            hl.spans.clear();
            hl.version = Some(version);
        } else if bytes <= SYNC_HIGHLIGHT_BYTES {
            hl.spans = highlight::highlight(language, &doc.text());
            hl.version = Some(version);
        } else {
            let text = doc.text();
            let task = Task::spawn(Some(waker(ctx)), move || highlight::highlight(language, &text));
            hl.pending = Some((version, task));
        }
    }

    pub fn show(&mut self, ui: &mut Ui, tab: Id, cx: &mut PluginContext) {
        self.prefs = Prefs::read(cx);
        if let Some(doc) = self.doc.as_mut() {
            doc.indent = self.prefs.indent(doc);
        }
        self.poll(ui.ctx());
        self.refresh_highlights(ui.ctx());
        let theme = cx.theme.clone();
        let text_id = ui.make_persistent_id(("boo-editor", tab.0));
        let focused = ui.memory(|m| m.has_focus(text_id));
        let hovered = ui.rect_contains_pointer(ui.max_rect());

        if (focused || hovered || self.find.open) && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.open_find(false);
        }
        if (focused || hovered || self.find.open)
            && (ui.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::F))
                || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::H)))
        {
            self.open_find(true);
        }

        self.header(ui, tab, &theme, cx);
        let Some(doc) = self.doc.as_ref() else {
            kit::viewer_loading(ui, &theme, "Opening file…");
            return;
        };
        if let Some(reason) = doc.blocked.clone() {
            let path = self.path.as_ref().map(|p| p.to_string_lossy().into_owned());
            kit::viewer_failed(ui, &theme, "Can't edit this file here", &reason, |ui| {
                if let Some(path) = path {
                    if ui.add(Button::secondary("Open with default app").size(ButtonSize::Sm)).clicked() {
                        cx.host.open_external(&path);
                    }
                }
            });
            return;
        }
        // The status bar keeps its place at the bottom; the editor fills the rest.
        let full = ui.available_rect_before_wrap();
        let (main, status) = if self.prefs.status_strip {
            let (main, status) = full.split_top_bottom_at_y(full.bottom() - kit::BAR_HEIGHT);
            (main, Some(status))
        } else {
            (full, None)
        };
        let font = boo_plugin::style::UserFont::editor(ui.ctx(), TextStyle::Monospace.resolve(ui.style()));
        let requests = ui
            .scope_builder(egui::UiBuilder::new().max_rect(main), |ui| {
                if self.find.open {
                    self.find_bar(ui, &theme, text_id);
                }
                self.editor(ui, &theme, text_id, font)
            })
            .inner;
        if requests.save {
            match self.save() {
                Ok(()) => cx.host.toast_kind("Saved", boo_plugin::ToastKind::Success),
                Err(error) => cx.host.toast_kind(&error, boo_plugin::ToastKind::Error),
            }
        }
        let focused = ui.memory(|m| m.has_focus(text_id));
        let lost_focus = std::mem::replace(&mut self.had_focus, focused) && !focused;
        self.autosave(ui.ctx(), lost_focus);
        if requests.find || requests.replace {
            self.open_find(requests.replace);
        }
        if requests.escape && self.find.open {
            self.find.open = false;
            search::remember(&self.find.query.text);
        }
        if let Some(status) = status {
            ui.scope_builder(egui::UiBuilder::new().max_rect(status), |ui| self.status_line(ui, &theme));
        }
        ui.advance_cursor_after_rect(full);
    }

    /// Drops the buffer's edits and reads the file again.
    pub fn reload(&mut self) {
        if let (Some(path), Some(doc)) = (self.path.clone(), self.doc.as_mut()) {
            doc.revert(document::load(&path));
        }
    }

    /// Opens the find bar (with replace when asked) and puts the keyboard in
    /// it, seeded with the selection or the word at the cursor. A selection
    /// over several lines becomes the scope instead.
    pub fn open_find(&mut self, replace: bool) {
        let reopen = std::mem::replace(&mut self.find.open, true);
        self.find.replace |= replace;
        self.find.focus_query = true;
        self.find.history = None;
        let Some(doc) = self.doc.as_ref() else { return };
        let sel = doc.primary();
        if sel.is_empty() && !reopen {
            let word = doc.word_at(sel.head);
            if !word.is_empty() {
                self.find.query.text = doc.slice(word);
            }
            return;
        }
        if sel.is_empty() {
            return;
        }
        let text = doc.slice(sel.range());
        if text.contains('\n') {
            self.find.query.scope = Some(sel.range());
        } else if sel.range().len() < 200 {
            self.find.query.text = text;
            self.find.query.scope = None;
        }
    }

    fn header(&mut self, ui: &mut Ui, tab: Id, theme: &Theme, cx: &mut PluginContext) {
        let dirty = self.dirty();
        if !self.embedded {
            kit::bar(ui, theme, Edge::Top, |ui| {
                ui.add_space(Space::XS);
                let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
                ui.label(Type::BodyStrong.rich(name.as_deref().unwrap_or("Untitled")).color(theme.text));
                if dirty {
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(Space::MD), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 3.0, theme.text_secondary);
                }
                if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()) {
                    ui.add_space(Space::XS);
                    let dir = dir.display().to_string();
                    ui.add(egui::Label::new(Type::Caption.rich(dir).color(theme.text_tertiary)).truncate());
                }
                if let Some(error) = &self.error {
                    kit::bar_end(ui, |ui| {
                        ui.add(egui::Label::new(Type::Caption.rich(error).color(theme.red)).truncate());
                    });
                }
            });
        }
        if let Some(language) = self.language {
            grammar_offer(ui, theme, language);
        }
        let conflict = self.doc.as_ref().is_some_and(|d| d.conflict);
        if conflict {
            kit::bar(ui, theme, Edge::Top, |ui| {
                ui.add_space(Space::XS);
                ui.label(
                    egui::RichText::new(Icon::TriangleAlert.char().to_string())
                        .font(Icon::font(IconSize::INLINE))
                        .color(theme.yellow),
                );
                ui.add_space(Space::XS);
                ui.label(Type::Caption.rich("The file changed on disk.").color(theme.text));
                kit::bar_end(ui, |ui| {
                    if let Some(path) = &self.path {
                        if ui.add(Button::plain("Reveal").size(ButtonSize::Sm)).clicked() {
                            cx.host.reveal(&path.to_string_lossy());
                        }
                    }
                    if ui.add(Button::secondary("Keep my changes").size(ButtonSize::Sm)).clicked() {
                        if let Some(doc) = self.doc.as_mut() {
                            doc.conflict = false;
                        }
                    }
                    if ui.add(Button::destructive("Reload").size(ButtonSize::Sm)).clicked() {
                        cx.host.confirm(
                            Confirm::new("Reload from disk?", "Reload", format!("{}{tab}", self.reload_prefix))
                                .message("Your unsaved changes in this tab will be lost.")
                                .destructive(),
                        );
                    }
                });
            });
        }
    }

    fn editor(&mut self, ui: &mut Ui, theme: &Theme, text_id: egui::Id, font: FontId) -> Requests {
        let Some(doc) = self.doc.as_mut() else { return Requests::default() };
        let prefs = &self.prefs;
        let (row_height, char_width) = ui.fonts_mut(|f| (f.row_height(&font), f.glyph_width(&font, 'M')));
        let colors = Colors::new(theme).bracket_pairs(prefs.bracket_colors);
        let mut requests = Requests::default();

        if let Some(range) = self.select.take() {
            doc.set_selection(Sel::new(range.start, range.end));
            self.reveal = Reveal::Center;
            if !self.find.open {
                ui.memory_mut(|m| m.request_focus(text_id));
            }
        }

        let focused = ui.memory(|m| m.has_focus(text_id));
        if focused {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    text_id,
                    EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true },
                )
            });
            let before = (doc.version(), doc.sels().to_vec());
            let events = ui.input(|i| i.events.clone());
            let page = ((ui.available_height() / row_height) as usize).max(2) - 1;
            requests = handle_events(doc, &events, page, Instant::now());
            if std::mem::take(&mut requests.comment) {
                doc.toggle_comment(self.language.map_or("", |l| l.comment), Instant::now());
            }
            if let Some(text) = copied(doc, &events) {
                ui.ctx().copy_text(text);
            }
            if before != (doc.version(), doc.sels().to_vec()) {
                self.reveal = Reveal::Cursor;
                self.error = None;
                self.last_input = Instant::now();
            }
        }

        let lines = doc.line_count();
        let gutter_width = if prefs.line_numbers {
            let digits = lines.to_string().len().max(3);
            (digits as f32 + 2.0) * char_width
        } else {
            char_width
        };
        // Wrapping lines fill the view's width; without wrap the view scrolls
        // sideways to the longest line.
        let wrap = prefs.word_wrap && doc.rope().len_bytes() <= MAX_HIGHLIGHT_BYTES;
        let wrap_cols = if wrap {
            let scrollbar = ui.spacing().scroll.bar_width + ui.spacing().scroll.bar_outer_margin;
            Some((((ui.available_width() - gutter_width - scrollbar) / char_width).floor() as usize).max(20))
        } else {
            None
        };
        let shape = Shape { tab: prefs.tab_size, wrap: wrap_cols };
        self.rows.update(doc, shape);
        let rows = &self.rows;
        if !wrap && self.widest.0 != doc.version() {
            let widest = doc.rope().lines().map(|l| l.len_chars()).max().unwrap_or(0).min(LINE_CLIP);
            self.widest = (doc.version(), widest);
        }
        let content_width = if wrap { 0.0 } else { gutter_width + (self.widest.1 + 4) as f32 * char_width };
        let spans: &[Span] = if self.language.is_some() { &self.highlights.spans } else { &[] };
        let find_open = self.find.open;
        let matches: &[Range<usize>] = if find_open { &self.find.matches } else { &[] };
        let scope = self.find.query.scope.clone().filter(|_| find_open);
        let reveal = std::mem::take(&mut self.reveal);
        let drag = &mut self.drag;
        let last_input = &mut self.last_input;
        let bracket = doc.matching_bracket();
        let total_rows = rows.total(lines);

        let scroll = if wrap { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
        let output = scroll.id_salt(text_id).auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
            let size = Vec2::new(
                content_width.max(viewport.width()),
                (total_rows as f32 + 1.0) * row_height + (viewport.height() - row_height).max(0.0) * 0.5,
            );
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let response = ui.interact(rect, text_id, Sense::click_and_drag());
            let response = response.on_hover_cursor(CursorIcon::Text);
            let origin = rect.min;
            let text_x = origin.x + gutter_width;
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, theme.background);

            let row_at = |y: f32| (y / row_height).floor().max(0.0) as usize;
            let first = rows.line_at(row_at(viewport.min.y), lines);
            let last = (rows.line_at(row_at(viewport.max.y), lines) + 2).min(lines);
            let layout =
                |doc: &Document, line: usize| layout_line(ui, doc, spans, line, &font, row_height, &colors, shape);
            let layouts: Vec<LineLayout> = (first..last).map(|line| layout(doc, line)).collect();
            let line_top = |line: usize| origin.y + rows.start(line) as f32 * row_height;

            // Mouse.
            let pointer = ui.input(|i| i.pointer.interact_pos());
            let pos_at = |doc: &Document, p: Pos2| -> usize {
                let line = rows.line_at(row_at(p.y - origin.y), lines);
                let other;
                let layout = if (first..last).contains(&line) {
                    &layouts[line - first]
                } else {
                    other = layout_line(ui, doc, &[], line, &font, row_height, &colors, shape);
                    &other
                };
                doc.line_start(line) + layout.char_at(Vec2::new(p.x - text_x, p.y - line_top(line)))
            };
            let mods = ui.input(|i| i.modifiers);
            if response.hovered() && ui.input(|i| i.pointer.primary_pressed()) {
                if let Some(p) = pointer {
                    response.request_focus();
                    *last_input = Instant::now();
                    let at = pos_at(doc, p);
                    if mods.command {
                        doc.add_cursor(at);
                        *drag = Some(at);
                    } else if mods.shift {
                        let anchor = doc.primary().anchor;
                        doc.set_selection(Sel::new(anchor, at));
                        *drag = Some(anchor);
                    } else {
                        doc.set_selection(Sel::cursor(at));
                        *drag = Some(at);
                    }
                }
            }
            if let Some(p) = pointer {
                if response.triple_clicked() {
                    doc.select_line_at(pos_at(doc, p));
                    *drag = None;
                } else if response.double_clicked() {
                    doc.select_word_at(pos_at(doc, p));
                    *drag = None;
                }
            }
            if response.dragged() {
                if let (Some(anchor), Some(p)) = (*drag, pointer) {
                    // Past the top or bottom edge the view scrolls along,
                    // faster the further out the pointer is.
                    let shown = viewport.translate(origin.to_vec2());
                    let beyond = if p.y < shown.top() {
                        shown.top() - p.y
                    } else if p.y > shown.bottom() {
                        shown.bottom() - p.y
                    } else {
                        0.0
                    };
                    if beyond != 0.0 {
                        ui.scroll_with_delta(Vec2::new(0.0, beyond.clamp(-row_height * 3.0, row_height * 3.0)));
                        ui.ctx().request_repaint();
                    }
                    let mut sels = doc.sels().to_vec();
                    let index = doc.primary_index();
                    sels[index] = Sel::new(anchor, pos_at(doc, p));
                    doc.set_sels(sels, index);
                    *last_input = Instant::now();
                }
            }
            if !ui.input(|i| i.pointer.primary_down()) {
                *drag = None;
            }

            let range_painter = |range: Range<usize>, fill: Color32| {
                paint_range(&painter, doc, &layouts, first, range, text_x, line_top, row_height, char_width, fill);
            };

            // Current line, over all its rows.
            let primary = doc.primary();
            let cursor_line = doc.line_of(primary.head);
            if primary.is_empty() && (first..last).contains(&cursor_line) {
                let band = Rect::from_min_size(
                    Pos2::new(origin.x, line_top(cursor_line)),
                    Vec2::new(rect.width(), rows.rows(cursor_line) as f32 * row_height),
                );
                painter.rect_filled(band, 0.0, colors.current_line);
            }

            let visible = doc.line_start(first)..doc.line_end(last - 1) + 1;
            // The find scope, then the matches.
            if let Some(scope) = scope.clone().filter(|s| s.start < visible.end && s.end > visible.start) {
                range_painter(scope, colors.scope);
            }
            let from = matches.partition_point(|m| m.end <= visible.start);
            let to = matches.partition_point(|m| m.start < visible.end);
            let current = primary.range();
            for m in &matches[from..to.max(from)] {
                range_painter(m.clone(), if *m == current { colors.match_current } else { colors.match_other });
            }
            // Selections.
            for sel in doc.sels().iter().filter(|s| !s.is_empty() && s.start() < visible.end && s.end() > visible.start)
            {
                range_painter(sel.range(), colors.selection);
            }
            // The ruler.
            if prefs.ruler > 0 && wrap_cols.is_none_or(|w| prefs.ruler < w) {
                let x = text_x + prefs.ruler as f32 * char_width;
                let shown = viewport.translate(origin.to_vec2());
                painter.vline(x, shown.y_range(), Stroke::new(1.0, colors.ruler));
            }
            // Text.
            for (i, layout) in layouts.iter().enumerate() {
                painter.galley(Pos2::new(text_x, line_top(first + i)), layout.galley.clone(), colors.plain);
            }
            // Blanks.
            for (i, layout) in layouts.iter().enumerate() {
                let line = first + i;
                let start = doc.line_start(line);
                let text = doc.slice(start..doc.line_end(line));
                let selected = |c: usize| doc.sels().iter().any(|s| s.range().contains(&(start + c)));
                for c in shown_blanks(&text, prefs.whitespace, selected) {
                    let (a, b) = (layout.pos(c), layout.pos(c + 1));
                    let top = Pos2::new(text_x, line_top(line)) + a.to_vec2();
                    let mid_y = top.y + row_height * 0.5;
                    if text[text.char_indices().nth(c).map_or(0, |(b, _)| b)..].starts_with('\t') {
                        let width = if b.y == a.y { b.x - a.x } else { char_width };
                        let (x0, x1) = (top.x + char_width * 0.2, top.x + width - char_width * 0.2);
                        let stroke = Stroke::new(1.0, colors.whitespace);
                        painter.line_segment([Pos2::new(x0, mid_y), Pos2::new(x1, mid_y)], stroke);
                        let head = char_width * 0.25;
                        painter.line_segment([Pos2::new(x1 - head, mid_y - head), Pos2::new(x1, mid_y)], stroke);
                        painter.line_segment([Pos2::new(x1 - head, mid_y + head), Pos2::new(x1, mid_y)], stroke);
                    } else {
                        painter.circle_filled(Pos2::new(top.x + char_width * 0.5, mid_y), 1.0, colors.whitespace);
                    }
                }
            }
            // Bracket pair.
            if let Some((a, b)) = bracket {
                for at in [a, b] {
                    let line = doc.line_of(at);
                    if (first..last).contains(&line) {
                        let p = layouts[line - first].pos(doc.column_of(at));
                        let r = Rect::from_min_size(
                            Pos2::new(text_x + p.x, line_top(line) + p.y),
                            Vec2::new(char_width, row_height),
                        );
                        painter.rect_filled(r, 2.0, colors.bracket.gamma_multiply(0.18));
                        painter.rect_stroke(r, 2.0, Stroke::new(1.0, colors.bracket), egui::StrokeKind::Inside);
                    }
                }
            }
            // Cursors: they blink while the text has the keyboard, and stay
            // on for a moment after each keystroke.
            let has_focus = response.has_focus();
            let since = last_input.elapsed();
            let on = !has_focus || !prefs.blink || (since.as_millis() / BLINK.as_millis()).is_multiple_of(2);
            if has_focus && prefs.blink {
                let left = BLINK.as_millis() - since.as_millis() % BLINK.as_millis();
                ui.ctx().request_repaint_after(Duration::from_millis(left as u64));
            }
            let cursor_color = if has_focus { theme.cursor } else { theme.cursor.gamma_multiply(0.5) };
            for sel in doc.sels().iter().filter(|_| on) {
                let line = doc.line_of(sel.head);
                if !(first..last).contains(&line) {
                    continue;
                }
                let p = layouts[line - first].pos(doc.column_of(sel.head));
                let cell = Rect::from_min_size(
                    Pos2::new(text_x + p.x, line_top(line) + p.y),
                    Vec2::new(char_width, row_height),
                );
                match prefs.cursor {
                    CursorStyle::Line => {
                        let top = cell.left_top() + Vec2::new(0.0, 1.0);
                        painter.line_segment(
                            [top, Pos2::new(top.x, top.y + row_height - 2.0)],
                            Stroke::new(1.5, cursor_color),
                        );
                    }
                    CursorStyle::Underline => {
                        let y = cell.bottom() - 1.0;
                        painter.line_segment(
                            [Pos2::new(cell.left(), y), Pos2::new(cell.right(), y)],
                            Stroke::new(2.0, cursor_color),
                        );
                    }
                    CursorStyle::Block if !has_focus => {
                        painter.rect_stroke(cell, 0.0, Stroke::new(1.0, cursor_color), egui::StrokeKind::Inside);
                    }
                    CursorStyle::Block => {
                        painter.rect_filled(cell, 0.0, cursor_color);
                        if let Some(ch) = doc.char_at(sel.head).filter(|c| !c.is_whitespace()) {
                            painter.text(cell.left_top(), egui::Align2::LEFT_TOP, ch, font.clone(), theme.background);
                        }
                    }
                }
            }

            // Gutter: pinned to the left edge of the view.
            let gutter_left = origin.x + viewport.min.x;
            let gutter = Rect::from_min_size(
                Pos2::new(gutter_left, viewport.min.y + origin.y),
                Vec2::new(gutter_width, viewport.height()),
            );
            painter.rect_filled(gutter, 0.0, theme.background);
            if prefs.line_numbers {
                for line in first..last {
                    let color = if line == cursor_line { colors.gutter_current } else { colors.gutter };
                    painter.text(
                        Pos2::new(gutter_left + gutter_width - char_width * 1.5, line_top(line)),
                        egui::Align2::RIGHT_TOP,
                        line + 1,
                        font.clone(),
                        color,
                    );
                }
            }

            if reveal != Reveal::None {
                let line = doc.line_of(primary.head);
                let other;
                let head_layout = if (first..last).contains(&line) {
                    &layouts[line - first]
                } else {
                    other = layout(doc, line);
                    &other
                };
                let p = head_layout.pos(doc.column_of(primary.head));
                let (x, y) = (text_x + p.x, line_top(line) + p.y);
                let target = Rect::from_min_max(
                    Pos2::new(x - gutter_width - char_width, y - row_height),
                    Pos2::new(x + char_width * 3.0, y + row_height * 2.0),
                );
                ui.scroll_to_rect(target, (reveal == Reveal::Center).then_some(Align::Center));
            }
            response
        });

        // Match marks on the scrollbar, and the cursor's.
        if !matches.is_empty() && total_rows > 0 {
            let track = output.inner_rect;
            let painter = ui.painter_at(track);
            let x = track.right() - TICK_WIDTH;
            let y_of = |pos: usize| {
                let row = rows.start(doc.line_of(pos));
                track.top() + row as f32 / total_rows as f32 * (track.height() - 2.0)
            };
            let mut last_y = f32::NEG_INFINITY;
            for m in matches {
                let y = y_of(m.start).floor();
                if y > last_y {
                    painter.rect_filled(
                        Rect::from_min_size(Pos2::new(x, y), Vec2::new(TICK_WIDTH, 2.0)),
                        0.0,
                        theme.yellow.gamma_multiply(0.8),
                    );
                    last_y = y;
                }
            }
            let y = y_of(doc.primary().head);
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(x, y), Vec2::new(TICK_WIDTH, 2.0)),
                0.0,
                theme.foreground,
            );
        }
        self.cursor = doc.cursor_line_column();
        requests
    }

    fn status_line(&self, ui: &mut Ui, theme: &Theme) {
        kit::bar(ui, theme, Edge::Bottom, |ui| {
            let (line, column) = self.cursor;
            let cursors = self.doc.as_ref().map_or(1, |d| d.sels().len());
            let extra = if cursors > 1 { format!("  \u{00b7}  {cursors} cursors") } else { String::new() };
            ui.add_space(Space::XS);
            ui.label(Type::MonoCaption.rich(format!("Ln {line}, Col {column}{extra}")).color(theme.text_secondary));
            kit::bar_end(ui, |ui| {
                ui.add_space(Space::XS);
                let language = self.language.map_or("Plain Text", |l| l.name);
                ui.label(Type::Caption.rich(format!("{language}  \u{00b7}  UTF-8")).color(theme.text_tertiary));
            });
        });
    }
}

/// The bar that offers a grammar this build leaves out, as a code editor
/// offers an extension: Install downloads it, Not now hides it this session.
fn grammar_offer(ui: &mut Ui, theme: &Theme, language: &'static Language) {
    let Some((package, state)) = grammars::offer(language.grammar) else { return };
    kit::bar(ui, theme, Edge::Top, |ui| {
        ui.add_space(Space::XS);
        let (icon, color) = match state {
            GrammarState::Failed(_) => (Icon::TriangleAlert, theme.yellow),
            _ => (Icon::Download, theme.text_secondary),
        };
        ui.label(egui::RichText::new(icon.char().to_string()).font(Icon::font(IconSize::INLINE)).color(color));
        ui.add_space(Space::XS);
        let label = package.label;
        let text = match &state {
            GrammarState::Installing => format!("Installing {label} syntax highlighting…"),
            GrammarState::Failed(error) => format!("Could not install {label} syntax highlighting: {error}"),
            _ => format!("{label} syntax highlighting is not installed."),
        };
        ui.add(egui::Label::new(Type::Caption.rich(text).color(theme.text)).truncate());
        kit::bar_end(ui, |ui| {
            if state == GrammarState::Installing {
                ui.add(egui::Spinner::new().size(IconSize::INLINE));
                return;
            }
            if ui.add(Button::plain("Not now").size(ButtonSize::Sm)).clicked() {
                grammars::decline(package);
            }
            let install = if matches!(state, GrammarState::Failed(_)) { "Retry" } else { "Install" };
            let install = format!("{install} ({:.0} MB)", package.size_mb.max(1.0));
            if ui.add(Button::primary(install).size(ButtonSize::Sm)).clicked() {
                grammars::install(package, Some(waker(ui.ctx())));
            }
        });
    });
}

#[cfg(test)]
mod tests;
