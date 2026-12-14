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
use crate::highlight::{self, Kind, Language, Span};
use crate::search::{self, Query};
use crate::selection::Sel;

mod find;
mod input;
mod render;

use input::*;
pub use render::syntax_color;
use render::*;

/// Above this size the editor shows plain text.
const MAX_HIGHLIGHT_BYTES: usize = 2 * 1024 * 1024;
/// Up to this size a highlight runs on the UI thread, in the frame of the edit.
const SYNC_HIGHLIGHT_BYTES: usize = 128 * 1024;
/// Command prefix of a confirmed reload; the tab id follows.
pub const RELOAD_PREFIX: &str = "editor.reload:";
const WATCH_INTERVAL: Duration = Duration::from_millis(1500);
/// The width of the find field.
const FIND_FIELD_WIDTH: f32 = 220.0;
/// How wide a tab stop is, in columns.
const TAB_WIDTH: usize = 4;
/// Longer lines are drawn cut off here, to keep layout cheap.
const LINE_CLIP: usize = 4000;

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
    /// The text version and query the matches were found for.
    computed: Option<(u64, Query)>,
    focus_query: bool,
}

impl Find {
    fn refresh(&mut self, doc: &Document) {
        let key = (doc.version(), self.query.clone());
        if self.computed.as_ref() != Some(&key) {
            self.matches = search::find(doc, &self.query);
            self.computed = Some(key);
        }
    }

    /// The index of the match the primary selection sits on.
    fn current(&self, doc: &Document) -> Option<usize> {
        let range = doc.primary().range();
        self.matches.binary_search_by_key(&range.start, |m| m.start).ok().filter(|i| self.matches[*i] == range)
    }
}

/// Highlight results for one text version.
#[derive(Default)]
struct Highlights {
    spans: Vec<Span>,
    /// The text version the spans belong to.
    version: Option<u64>,
    pending: Option<(u64, Task<Vec<Span>>)>,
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
        let (main, status) = full.split_top_bottom_at_y(full.bottom() - kit::BAR_HEIGHT);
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
        if requests.find || requests.replace {
            self.open_find(requests.replace);
        }
        if requests.escape && self.find.open {
            self.find.open = false;
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(status), |ui| self.status_line(ui, &theme));
        ui.advance_cursor_after_rect(full);
    }

    /// Drops the buffer's edits and reads the file again.
    pub fn reload(&mut self) {
        if let (Some(path), Some(doc)) = (self.path.clone(), self.doc.as_mut()) {
            doc.revert(document::load(&path));
        }
    }

    /// Opens the find bar (with replace when asked) and puts the keyboard in it.
    pub fn open_find(&mut self, replace: bool) {
        self.find.open = true;
        self.find.replace |= replace;
        self.find.focus_query = true;
        // Seed the query with a one-line selection.
        if let Some(doc) = self.doc.as_ref() {
            let sel = doc.primary();
            if !sel.is_empty() && sel.range().len() < 200 {
                let text = doc.slice(sel.range());
                if !text.contains('\n') {
                    self.find.query.text = text;
                }
            }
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
        let (row_height, char_width) = ui.fonts_mut(|f| (f.row_height(&font), f.glyph_width(&font, 'M')));
        let colors = Colors::new(theme);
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
            }
        }

        if self.widest.0 != doc.version() {
            let widest = doc.rope().lines().map(|l| l.len_chars()).max().unwrap_or(0).min(LINE_CLIP);
            self.widest = (doc.version(), widest);
        }
        let lines = doc.line_count();
        let digits = lines.to_string().len().max(3);
        let gutter_width = (digits as f32 + 2.0) * char_width;
        let content_width = gutter_width + (self.widest.1 + 4) as f32 * char_width;
        let spans = &self.highlights.spans;
        let matches: &[Range<usize>] = if self.find.open { &self.find.matches } else { &[] };
        let reveal = std::mem::take(&mut self.reveal);
        let drag = &mut self.drag;
        let language_on = self.language.is_some();
        let bracket = doc.matching_bracket();

        let output =
            egui::ScrollArea::both().id_salt(text_id).auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
                let size = Vec2::new(
                    content_width.max(viewport.width()),
                    (lines as f32 + 1.0) * row_height + (viewport.height() - row_height).max(0.0) * 0.5,
                );
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let response = ui.interact(rect, text_id, Sense::click_and_drag());
                let response = response.on_hover_cursor(CursorIcon::Text);
                let origin = rect.min;
                let text_x = origin.x + gutter_width;
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 0.0, theme.background);

                let first = ((viewport.min.y / row_height).floor().max(0.0) as usize).min(lines - 1);
                let last = (((viewport.max.y / row_height).ceil() as usize) + 1).min(lines);
                let layouts: Vec<LineLayout> = (first..last)
                    .map(|line| {
                        layout_line(ui, doc, if language_on { spans } else { &[] }, line, &font, row_height, &colors)
                    })
                    .collect();
                let line_y = |line: usize| origin.y + line as f32 * row_height;

                // Mouse.
                let pointer = ui.input(|i| i.pointer.interact_pos());
                let pos_at = |doc: &Document, p: Pos2| -> usize {
                    let line = (((p.y - origin.y) / row_height).floor().max(0.0) as usize).min(lines - 1);
                    let layout = if (first..last).contains(&line) {
                        None
                    } else {
                        Some(layout_line(ui, doc, &[], line, &font, row_height, &colors))
                    };
                    let layout = layout.as_ref().unwrap_or(&layouts[line - first]);
                    doc.line_start(line) + layout.char_at(p.x - text_x)
                };
                let mods = ui.input(|i| i.modifiers);
                if response.hovered() && ui.input(|i| i.pointer.primary_pressed()) {
                    if let Some(p) = pointer {
                        response.request_focus();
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
                    }
                }
                if !ui.input(|i| i.pointer.primary_down()) {
                    *drag = None;
                }

                // Current line.
                let primary = doc.primary();
                let cursor_line = doc.line_of(primary.head);
                if primary.is_empty() && (first..last).contains(&cursor_line) {
                    let band = Rect::from_min_size(
                        Pos2::new(origin.x, line_y(cursor_line)),
                        Vec2::new(rect.width(), row_height),
                    );
                    painter.rect_filled(band, 0.0, colors.current_line);
                }

                let visible = doc.line_start(first)..doc.line_end(last - 1) + 1;
                // Find matches.
                let from = matches.partition_point(|m| m.end <= visible.start);
                let to = matches.partition_point(|m| m.start < visible.end);
                let current = doc.primary().range();
                for m in &matches[from..to.max(from)] {
                    let fill = if *m == current { colors.match_current } else { colors.match_other };
                    paint_range(
                        &painter,
                        doc,
                        &layouts,
                        first,
                        m.clone(),
                        text_x,
                        line_y,
                        row_height,
                        char_width,
                        fill,
                    );
                }
                // Selections.
                for sel in
                    doc.sels().iter().filter(|s| !s.is_empty() && s.start() < visible.end && s.end() > visible.start)
                {
                    paint_range(
                        &painter,
                        doc,
                        &layouts,
                        first,
                        sel.range(),
                        text_x,
                        line_y,
                        row_height,
                        char_width,
                        colors.selection,
                    );
                }
                // Text.
                for (i, layout) in layouts.iter().enumerate() {
                    painter.galley(Pos2::new(text_x, line_y(first + i)), layout.galley.clone(), colors.plain);
                }
                // Bracket pair.
                if let Some((a, b)) = bracket {
                    for at in [a, b] {
                        let line = doc.line_of(at);
                        if (first..last).contains(&line) {
                            let layout = &layouts[line - first];
                            let x = text_x + layout.x(doc.column_of(at));
                            let r = Rect::from_min_size(Pos2::new(x, line_y(line)), Vec2::new(char_width, row_height));
                            painter.rect_stroke(r, 2.0, Stroke::new(1.0, colors.bracket), egui::StrokeKind::Inside);
                        }
                    }
                }
                // Cursors.
                for sel in doc.sels() {
                    let line = doc.line_of(sel.head);
                    if (first..last).contains(&line) {
                        let x = text_x + layouts[line - first].x(doc.column_of(sel.head));
                        let top = Pos2::new(x, line_y(line) + 1.0);
                        painter.line_segment(
                            [top, Pos2::new(x, top.y + row_height - 2.0)],
                            Stroke::new(1.5, theme.cursor),
                        );
                    }
                }

                // Gutter: pinned to the left edge of the view.
                let gutter_left = origin.x + viewport.min.x;
                let gutter = Rect::from_min_size(
                    Pos2::new(gutter_left, viewport.min.y + origin.y),
                    Vec2::new(gutter_width, viewport.height()),
                );
                painter.rect_filled(gutter, 0.0, theme.background);
                for line in first..last {
                    let color = if line == cursor_line { colors.gutter_current } else { colors.gutter };
                    painter.text(
                        Pos2::new(gutter_left + gutter_width - char_width * 1.5, line_y(line)),
                        egui::Align2::RIGHT_TOP,
                        line + 1,
                        font.clone(),
                        color,
                    );
                }

                if reveal != Reveal::None {
                    let (line, column) = (doc.line_of(primary.head), doc.column_of(primary.head));
                    let x = text_x + column as f32 * char_width;
                    let target = Rect::from_min_max(
                        Pos2::new(x - gutter_width - char_width, line_y(line) - row_height),
                        Pos2::new(x + char_width * 3.0, line_y(line) + row_height * 2.0),
                    );
                    ui.scroll_to_rect(target, (reveal == Reveal::Center).then_some(Align::Center));
                }
                response
            });
        if output.inner.has_focus() {
            ui.ctx().request_repaint();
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

#[cfg(test)]
mod tests;
