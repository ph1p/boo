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
use boo_plugin::style::{Button, ButtonSize, Icon, Space, Type};
use boo_plugin::{ui as kit, Confirm, Id, PluginContext, Theme};

use crate::commands::Move;
use crate::document::{self, Document, Loaded};
use crate::highlight::{self, Kind, Language, Span};
use crate::search::{self, Query};
use crate::selection::Sel;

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
        }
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

        let font = boo_plugin::style::UserFont::editor(ui.ctx(), TextStyle::Monospace.resolve(ui.style()));
        let requests = self.editor(ui, &theme, text_id, font);
        if requests.save {
            match self.save() {
                Ok(()) => cx.host.toast("Saved"),
                Err(error) => cx.host.toast(&error),
            }
        }
        if requests.find || requests.replace {
            self.open_find(requests.replace);
        }
        if requests.escape && self.find.open {
            self.find.open = false;
        }
        self.status_line(ui, &theme);
    }

    /// Drops the buffer's edits and reads the file again.
    pub fn reload(&mut self) {
        if let (Some(path), Some(doc)) = (self.path.clone(), self.doc.as_mut()) {
            doc.revert(document::load(&path));
        }
    }

    fn open_find(&mut self, replace: bool) {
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
        ui.horizontal(|ui| {
            let name = self.path.as_ref().map_or_else(|| "Untitled".to_string(), |p| p.display().to_string());
            let mark = if dirty { " \u{2022}" } else { "" };
            ui.label(Type::Body.rich(format!("{name}{mark}")).color(theme.text_secondary));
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

    /// Selects match `index` and scrolls to it.
    fn go_to_match(&mut self, index: usize) {
        if let (Some(doc), Some(range)) = (self.doc.as_mut(), self.find.matches.get(index).cloned()) {
            doc.select_range(range);
            self.reveal = Reveal::Center;
        }
    }

    /// Goes to the next or previous match from the primary selection.
    fn step(&mut self, forward: bool, from_start: bool) {
        let Some(doc) = self.doc.as_ref() else { return };
        self.find.refresh(doc);
        let sel = doc.primary();
        let from = if forward && !from_start { sel.end() } else { sel.start() };
        if let Some(i) = search::next_match(&self.find.matches, from, forward) {
            self.go_to_match(i);
        }
    }

    fn replace_current(&mut self) {
        let Some(doc) = self.doc.as_mut() else { return };
        self.find.refresh(doc);
        let range = doc.primary().range();
        if self.find.matches.contains(&range) {
            doc.replace_matches(&[range], &self.find.replacement, Instant::now());
        }
        self.step(true, false);
    }

    fn replace_all(&mut self) {
        let Some(doc) = self.doc.as_mut() else { return };
        self.find.refresh(doc);
        let matches = std::mem::take(&mut self.find.matches);
        doc.replace_matches(&matches, &self.find.replacement, Instant::now());
        self.find.computed = None;
    }

    fn find_bar(&mut self, ui: &mut Ui, theme: &Theme, text_id: egui::Id) {
        let mut step: Option<(bool, bool)> = None;
        let mut close = false;
        let mut replace_one = false;
        let mut replace_all = false;
        if let Some(doc) = self.doc.as_ref() {
            self.find.refresh(doc);
        }
        let current = self.doc.as_ref().and_then(|d| self.find.current(d));
        ui.horizontal(|ui| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.find.query.text).hint_text("Find").desired_width(FIND_FIELD_WIDTH),
            );
            if self.find.focus_query {
                response.request_focus();
                self.find.focus_query = false;
            }
            if response.changed() {
                step = Some((true, true));
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                step = Some((!ui.input(|i| i.modifiers.shift), false));
                response.request_focus();
            }
            if response.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                close = true;
            }
            let case = ui.selectable_label(self.find.query.case_sensitive, "Aa").on_hover_text("Match case");
            let word = ui.selectable_label(self.find.query.whole_word, "W").on_hover_text("Whole word");
            if case.clicked() {
                self.find.query.case_sensitive ^= true;
                step = Some((true, true));
            }
            if word.clicked() {
                self.find.query.whole_word ^= true;
                step = Some((true, true));
            }
            let count = self.find.matches.len();
            let label = match current {
                Some(i) if count > 0 => format!("{} of {count}", i + 1),
                _ if self.find.query.text.is_empty() => String::new(),
                _ => format!("{count} found"),
            };
            ui.label(Type::Body.rich(label).color(if count == 0 && !self.find.query.text.is_empty() {
                theme.red
            } else {
                theme.text_secondary
            }));
            if kit::tool_button(ui, Icon::ArrowUp, "Previous (Shift+Return)").clicked() {
                step = Some((false, false));
            }
            if kit::tool_button(ui, Icon::ArrowDown, "Next (Return)").clicked() {
                step = Some((true, false));
            }
            if kit::tool_button(ui, Icon::X, "Close (Escape)").clicked() {
                close = true;
            }
        });
        if self.find.replace {
            ui.horizontal(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.find.replacement)
                        .hint_text("Replace")
                        .desired_width(FIND_FIELD_WIDTH),
                );
                if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    replace_one = true;
                    response.request_focus();
                }
                if response.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                    close = true;
                }
                if ui.add(Button::secondary("Replace").size(ButtonSize::Sm)).clicked() {
                    replace_one = true;
                }
                if ui.add(Button::secondary("All").size(ButtonSize::Sm)).clicked() {
                    replace_all = true;
                }
            });
        }
        if let Some((forward, from_start)) = step {
            self.step(forward, from_start);
        }
        if replace_one {
            self.replace_current();
        }
        if replace_all {
            self.replace_all();
        }
        if close {
            self.find.open = false;
            ui.memory_mut(|m| m.request_focus(text_id));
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
        ui.horizontal(|ui| {
            let (line, column) = self.cursor;
            let language = self.language.map_or("Plain Text", |l| l.name);
            let cursors = self.doc.as_ref().map_or(1, |d| d.sels().len());
            let extra = if cursors > 1 { format!("  \u{00b7}  {cursors} cursors") } else { String::new() };
            ui.label(
                Type::Caption
                    .rich(format!("Ln {line}, Col {column}{extra}  \u{00b7}  {language}  \u{00b7}  UTF-8"))
                    .color(theme.text_secondary),
            );
        });
    }
}

/// Paints `fill` behind the chars of `range` on the visible lines.
#[allow(clippy::too_many_arguments)]
fn paint_range(
    painter: &egui::Painter,
    doc: &Document,
    layouts: &[LineLayout],
    first: usize,
    range: Range<usize>,
    text_x: f32,
    line_y: impl Fn(usize) -> f32,
    row_height: f32,
    char_width: f32,
    fill: Color32,
) {
    let last = first + layouts.len();
    let from = doc.line_of(range.start).max(first);
    let to = doc.line_of(range.end).min(last.saturating_sub(1));
    for line in from..=to.max(from) {
        if line >= last {
            break;
        }
        let layout = &layouts[line - first];
        let start = doc.line_start(line);
        let end = doc.line_end(line);
        let a = range.start.max(start) - start;
        let b = range.end.min(end).saturating_sub(start);
        let mut x0 = layout.x(a);
        let mut x1 = layout.x(b.max(a));
        if range.end > end && range.start <= end {
            x1 += char_width;
        }
        if x1 <= x0 {
            x0 = x1.min(x0);
            if range.end <= end {
                continue;
            }
        }
        let rect =
            Rect::from_min_max(Pos2::new(text_x + x0, line_y(line)), Pos2::new(text_x + x1, line_y(line) + row_height));
        painter.rect_filled(rect, 0.0, fill);
    }
}

/// A laid-out line and how its chars map to columns (tabs are expanded).
struct LineLayout {
    galley: Arc<Galley>,
    /// The display column of each char, plus one past the end.
    columns: Vec<usize>,
}

impl LineLayout {
    /// The x of the start of char `col`.
    fn x(&self, col: usize) -> f32 {
        let display = self.columns[col.min(self.columns.len() - 1)];
        self.galley.pos_from_cursor(CCursor::new(display)).min.x
    }

    /// The char column nearest to `x` (relative to the text start).
    fn char_at(&self, x: f32) -> usize {
        let display: usize = self.galley.cursor_from_pos(Vec2::new(x.max(0.0), 0.0)).index.into();
        let index = self.columns.partition_point(|c| *c < display);
        match self.columns.get(index) {
            Some(c) if *c == display => index,
            _ => index.min(self.columns.len() - 1),
        }
    }
}

fn layout_line(
    ui: &Ui,
    doc: &Document,
    spans: &[Span],
    line: usize,
    font: &FontId,
    row_height: f32,
    colors: &Colors,
) -> LineLayout {
    let start = doc.line_start(line);
    let text = doc.slice(start..doc.line_end(line));
    let base = doc.rope().char_to_byte(start);
    let (runs, columns) = line_runs(&text, base, spans);
    let mut job = LayoutJob { keep_trailing_whitespace: true, ..Default::default() };
    job.wrap.max_width = f32::INFINITY;
    for (run, kind) in runs {
        job.append(
            &run,
            0.0,
            TextFormat {
                font_id: font.clone(),
                color: colors.of(kind),
                line_height: Some(row_height),
                ..Default::default()
            },
        );
    }
    if job.sections.is_empty() {
        job.append("", 0.0, TextFormat { font_id: font.clone(), line_height: Some(row_height), ..Default::default() });
    }
    LineLayout { galley: ui.fonts_mut(|f| f.layout_job(job)), columns }
}

/// Splits a line into same-coloured runs with tabs expanded to spaces, and
/// maps each char to its display column. `base` is the line's byte offset in
/// the text the spans were computed for.
fn line_runs(text: &str, base: usize, spans: &[Span]) -> (Vec<(String, Kind)>, Vec<usize>) {
    let line_spans = highlight::spans_in(spans, base..base + text.len());
    let mut runs: Vec<(String, Kind)> = Vec::new();
    let mut columns = Vec::with_capacity(text.len() + 1);
    let mut column = 0;
    let mut next = 0;
    for (i, (byte, ch)) in text.char_indices().enumerate() {
        if i >= LINE_CLIP {
            break;
        }
        let at = base + byte;
        while next < line_spans.len() && line_spans[next].range.end <= at {
            next += 1;
        }
        let kind = line_spans.get(next).filter(|s| s.range.start <= at).map_or(Kind::Plain, |s| s.kind);
        columns.push(column);
        let shown = if ch == '\t' {
            let width = TAB_WIDTH - column % TAB_WIDTH;
            " ".repeat(width)
        } else {
            ch.to_string()
        };
        column += shown.chars().count();
        match runs.last_mut() {
            Some((run, k)) if *k == kind => run.push_str(&shown),
            _ => runs.push((shown, kind)),
        }
    }
    columns.push(column);
    (runs, columns)
}

/// The text a Copy or Cut event puts on the clipboard.
fn copied(doc: &Document, events: &[Event]) -> Option<String> {
    events.iter().any(|e| matches!(e, Event::Copy)).then(|| doc.copy_text())
}

/// Applies a batch of input events to `doc`. Returns what else they asked.
fn handle_events(doc: &mut Document, events: &[Event], page: usize, now: Instant) -> Requests {
    let mut requests = Requests::default();
    for event in events {
        match event {
            Event::Text(text) if !text.chars().all(char::is_control) => doc.type_text(text, now),
            Event::Ime(egui::ImeEvent::Commit(text)) => doc.type_text(text, now),
            Event::Paste(text) => doc.paste(text, now),
            Event::Cut => {
                let _ = doc.cut(now);
            }
            Event::Key { key, pressed: true, modifiers, .. } => {
                handle_key(doc, *key, *modifiers, page, now, &mut requests)
            }
            _ => {}
        }
    }
    requests
}

fn handle_key(doc: &mut Document, key: Key, m: Modifiers, page: usize, now: Instant, requests: &mut Requests) {
    let mac = cfg!(target_os = "macos");
    // Alt on mac, Ctrl elsewhere.
    let word = if mac { m.alt && !m.mac_cmd } else { m.ctrl };
    let line = if mac { m.mac_cmd } else { false };
    let command = m.command;
    match key {
        Key::ArrowLeft | Key::ArrowRight => {
            let right = key == Key::ArrowRight;
            let movement = match (line, word, right) {
                (true, _, false) => Move::LineStart,
                (true, _, true) => Move::LineEnd,
                (_, true, false) => Move::WordLeft,
                (_, true, true) => Move::WordRight,
                (_, _, false) => Move::Left,
                (_, _, true) => Move::Right,
            };
            doc.move_cursors(movement, m.shift);
        }
        Key::ArrowUp | Key::ArrowDown => {
            let down = key == Key::ArrowDown;
            if command && m.alt {
                doc.add_cursor_vertical(down);
            } else if line {
                doc.move_cursors(if down { Move::DocEnd } else { Move::DocStart }, m.shift);
            } else {
                doc.move_cursors(Move::Lines(if down { 1 } else { -1 }), m.shift);
            }
        }
        Key::Home => doc.move_cursors(if command { Move::DocStart } else { Move::LineStart }, m.shift),
        Key::End => doc.move_cursors(if command { Move::DocEnd } else { Move::LineEnd }, m.shift),
        Key::PageUp => doc.move_cursors(Move::Lines(-(page as isize)), m.shift),
        Key::PageDown => doc.move_cursors(Move::Lines(page as isize), m.shift),
        Key::Backspace => {
            if line {
                doc.delete_to_line_start(now);
            } else if word {
                doc.delete_word(true, now);
            } else {
                doc.backspace(now);
            }
        }
        Key::Delete => {
            if word {
                doc.delete_word(false, now);
            } else {
                doc.delete_forward(now);
            }
        }
        Key::Enter => doc.newline(now),
        Key::Tab => {
            if m.shift {
                doc.outdent(now);
            } else {
                doc.indent(now);
            }
        }
        Key::Escape => {
            if doc.sels().len() > 1 {
                doc.collapse();
            } else {
                requests.escape = true;
            }
        }
        Key::A if command => doc.select_all(),
        Key::D if command => doc.select_next_occurrence(),
        Key::L if command && m.shift => doc.select_all_occurrences(),
        Key::Z if command && m.shift => {
            doc.redo();
        }
        Key::Z if command => {
            doc.undo();
        }
        Key::Y if command && !mac => {
            doc.redo();
        }
        Key::S if command => requests.save = true,
        Key::F if command && m.alt => requests.replace = true,
        Key::F if command => requests.find = true,
        Key::H if command => requests.replace = true,
        _ => {}
    }
}

struct Colors {
    plain: Color32,
    comment: Color32,
    string: Color32,
    escape: Color32,
    number: Color32,
    constant: Color32,
    keyword: Color32,
    function: Color32,
    type_: Color32,
    property: Color32,
    attribute: Color32,
    tag: Color32,
    operator: Color32,
    punctuation: Color32,
    heading: Color32,
    link: Color32,
    raw: Color32,
    gutter: Color32,
    gutter_current: Color32,
    current_line: Color32,
    selection: Color32,
    match_other: Color32,
    match_current: Color32,
    bracket: Color32,
}

impl Colors {
    fn new(theme: &Theme) -> Self {
        Self {
            plain: theme.foreground,
            comment: theme.muted,
            string: theme.green,
            escape: theme.accent,
            number: theme.yellow,
            constant: theme.ansi[3],
            keyword: theme.ansi[5],
            function: theme.blue,
            type_: theme.ansi[6],
            property: theme.ansi[4],
            attribute: theme.ansi[11],
            tag: theme.red,
            operator: theme.foreground.gamma_multiply(0.75),
            punctuation: theme.foreground.gamma_multiply(0.6),
            heading: theme.yellow,
            link: theme.accent,
            raw: theme.green,
            gutter: theme.muted.gamma_multiply(0.7),
            gutter_current: theme.foreground,
            current_line: theme.highlight.gamma_multiply(0.45),
            selection: theme.selection,
            match_other: theme.yellow.gamma_multiply(0.25),
            match_current: theme.yellow.gamma_multiply(0.55),
            bracket: theme.accent,
        }
    }

    fn of(&self, kind: Kind) -> Color32 {
        match kind {
            Kind::Plain => self.plain,
            Kind::Comment => self.comment,
            Kind::String => self.string,
            Kind::Escape => self.escape,
            Kind::Number => self.number,
            Kind::Constant => self.constant,
            Kind::Keyword => self.keyword,
            Kind::Function => self.function,
            Kind::Type => self.type_,
            Kind::Property => self.property,
            Kind::Attribute => self.attribute,
            Kind::Tag => self.tag,
            Kind::Operator => self.operator,
            Kind::Punctuation => self.punctuation,
            Kind::Heading => self.heading,
            Kind::Link => self.link,
            Kind::Raw => self.raw,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn doc(text: &str) -> Document {
        Document::new(PathBuf::new(), Loaded { text: text.into(), blocked: None, modified: None })
    }

    #[test]
    fn untitled_tabs_are_never_dirty_and_refuse_to_save() {
        let mut tab = EditorTab::new(None, (1, 1));
        tab.doc.as_mut().unwrap().type_text("x", Instant::now());
        assert!(!tab.dirty());
        assert!(tab.save().is_err());
    }

    #[test]
    fn jumps_wait_for_the_text_and_hide_the_cursor_until_applied() {
        let mut tab = EditorTab::new(None, (1, 1));
        tab.doc = Some(doc("ab\ncdef"));
        assert_eq!(tab.saved_cursor(), Some((1, 1)));
        tab.jump(2, 3);
        assert_eq!(tab.select, Some(5..5));
        assert_eq!(tab.saved_cursor(), None);

        let mut pending = EditorTab::new(Some(PathBuf::from("/nowhere")), (4, 2));
        assert_eq!(pending.saved_cursor(), None);
        pending.jump(7, 1);
        assert_eq!(pending.restore, Some((7, 1)));
    }

    #[test]
    fn saved_cursor_maps_to_a_char_offset() {
        let d = doc("ab\ncdé\nf");
        assert_eq!(d.offset_of(1, 1), 0);
        assert_eq!(d.offset_of(2, 3), 5);
        assert_eq!(d.offset_of(2, 99), 6);
        assert_eq!(d.offset_of(9, 1), 7);
    }

    #[test]
    fn runs_expand_tabs_and_follow_the_spans() {
        let text = "\tfn x";
        let spans = highlight::highlight(highlight::language_for("a.rs").unwrap(), text);
        let (runs, columns) = line_runs(text, 0, &spans);
        assert_eq!(runs.iter().map(|(t, _)| t.as_str()).collect::<String>(), "    fn x");
        assert_eq!(columns, vec![0, 4, 5, 6, 7, 8]);
        assert!(runs.iter().any(|(t, k)| t == "fn" && *k == Kind::Keyword));
    }

    #[test]
    fn runs_use_the_lines_byte_base() {
        let text = "let a = 1;\nlet b = 2;";
        let spans = highlight::highlight(highlight::language_for("a.rs").unwrap(), text);
        let (runs, _) = line_runs("let b = 2;", 11, &spans);
        assert!(runs.iter().any(|(t, k)| t == "let" && *k == Kind::Keyword));
        assert!(runs.iter().any(|(t, k)| t == "2" && *k == Kind::Constant));
    }

    #[test]
    fn every_kind_has_a_color_and_plain_is_the_foreground() {
        let theme = Theme::default();
        let colors = Colors::new(&theme);
        assert_eq!(colors.of(Kind::Plain), theme.foreground);
        assert_eq!(colors.of(Kind::Keyword), colors.keyword);
        assert_ne!(colors.of(Kind::Comment), colors.of(Kind::Plain));
    }

    #[test]
    fn typing_and_editing_keys_edit_every_cursor() {
        let mut d = doc("a\nb");
        d.set_sels(vec![Sel::cursor(1), Sel::cursor(3)], 0);
        let now = Instant::now();
        handle_events(&mut d, &[Event::Text("x".into())], 10, now);
        assert_eq!(d.text(), "ax\nbx");
        handle_events(&mut d, &[key(Key::Backspace, Modifiers::NONE)], 10, now);
        assert_eq!(d.text(), "a\nb");
        handle_events(&mut d, &[key(Key::Z, Modifiers::COMMAND)], 10, now);
        assert_eq!(d.text(), "ax\nbx");
        handle_events(&mut d, &[key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT)], 10, now);
        assert_eq!(d.text(), "a\nb");
    }

    #[test]
    fn command_d_adds_the_next_occurrence_and_escape_drops_extra_cursors() {
        let mut d = doc("foo foo foo");
        let now = Instant::now();
        d.set_selection(Sel::cursor(1));
        handle_events(&mut d, &[key(Key::D, Modifiers::COMMAND)], 10, now);
        handle_events(&mut d, &[key(Key::D, Modifiers::COMMAND)], 10, now);
        assert_eq!(d.sels().len(), 2);
        let requests = handle_events(&mut d, &[key(Key::Escape, Modifiers::NONE)], 10, now);
        assert_eq!(d.sels().len(), 1);
        assert!(!requests.escape);
        let requests = handle_events(&mut d, &[key(Key::Escape, Modifiers::NONE)], 10, now);
        assert!(requests.escape);
    }

    #[test]
    fn shortcuts_report_what_the_tab_must_do() {
        let mut d = doc("x");
        let now = Instant::now();
        let r = handle_events(&mut d, &[key(Key::S, Modifiers::COMMAND)], 10, now);
        assert!(r.save);
        let r = handle_events(&mut d, &[key(Key::F, Modifiers::COMMAND)], 10, now);
        assert!(r.find && !r.replace);
        let r = handle_events(&mut d, &[key(Key::F, Modifiers::COMMAND | Modifiers::ALT)], 10, now);
        assert!(r.replace);
        let r = handle_events(&mut d, &[key(Key::H, Modifiers::COMMAND)], 10, now);
        assert!(r.replace);
        // No [ ] shortcuts: they are not on the German layout.
        let r = handle_events(&mut d, &[key(Key::OpenBracket, Modifiers::COMMAND)], 10, now);
        assert_eq!(r, Requests::default());
    }

    #[test]
    fn find_steps_through_matches_and_replaces() {
        let mut tab = EditorTab::new(None, (1, 1));
        tab.doc = Some(doc("foo bar foo"));
        tab.find.query.text = "foo".into();
        tab.step(true, true);
        assert_eq!(tab.doc.as_ref().unwrap().primary().range(), 0..3);
        tab.step(true, false);
        assert_eq!(tab.doc.as_ref().unwrap().primary().range(), 8..11);
        tab.step(true, false);
        assert_eq!(tab.doc.as_ref().unwrap().primary().range(), 0..3);
        tab.step(false, false);
        assert_eq!(tab.doc.as_ref().unwrap().primary().range(), 8..11);

        tab.find.replacement = "quux".into();
        tab.replace_current();
        assert_eq!(tab.doc.as_ref().unwrap().text(), "foo bar quux");
        assert_eq!(tab.doc.as_ref().unwrap().primary().range(), 0..3);
        tab.replace_all();
        assert_eq!(tab.doc.as_ref().unwrap().text(), "quux bar quux");
    }
}
