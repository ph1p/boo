//! Markdown preview content viewer. Its Edit mode is the code editor, and
//! the preview follows the edits before they are saved.

mod find;
mod model;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use boo_plugin::egui::text::CCursor;
use boo_plugin::egui::text_selection::LabelSelectionState;
use boo_plugin::egui::{self, Align, ColorImage, Stroke, TextureHandle, TextureOptions, Ui, Vec2};
use boo_plugin::poll::{waker, Task};
use boo_plugin::style::{paint_icon, Button, ButtonSize, Icon, IconSize, Radius, Segmented, Space, Type, UiExt};
use boo_plugin::ui::Edge;
use boo_plugin::{ui as kit, ContentState, ContentType, ContentViewer, Id, PluginContext, Registry, Theme};
use boo_plugin_viewer_editor::{syntax_color, EditorTab, Span as Syntax};

use find::RunAt;
pub use model::{local_path, parse, plain, resolve_link, slug, Block, Cell, Link, Marker, Row, Span, Style};

const WATCH_INTERVAL: Duration = Duration::from_millis(1500);
/// Command prefix of a confirmed reload in Edit mode; the tab id follows.
const RELOAD_PREFIX: &str = "markdown.reload:";
/// Command prefix that opens the find bar of a tab, the one of the preview or
/// of Edit mode; the tab id follows. The app sends it for Find (Cmd+F): the
/// menu owns the key.
pub const FIND_PREFIX: &str = "markdown.find:";
const MAX_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_IMAGE_SIDE: u32 = 2048;
const SCROLL_SETTLE: Duration = Duration::from_millis(400);
/// The widest the preview text runs; wider panes center it.
const CONTENT_MAX_WIDTH: f32 = 820.0;
/// The box a list marker is drawn in.
const MARKER_SIZE: Vec2 = Vec2::new(20.0, 18.0);

/// The semibold role of the same size, for bold text.
fn strong(role: Type) -> Type {
    match role {
        Type::Caption => Type::CaptionStrong,
        Type::Body => Type::BodyStrong,
        Type::Control => Type::ControlStrong,
        other => other,
    }
}

/// Inline code: the mono role in body text, the heading's own size in
/// headings, so it does not shrink beside them.
fn code_font(role: Type) -> egui::FontId {
    if role.size() > Type::Control.size() {
        egui::FontId::new(role.size(), egui::FontFamily::Monospace)
    } else {
        Type::MonoBody.font()
    }
}

/// Adds this crate's contributions to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_viewer(MarkdownViewer::default());
}

#[derive(Default)]
pub struct MarkdownViewer {
    tabs: HashMap<Id, MarkdownTab>,
}

impl ContentViewer for MarkdownViewer {
    fn id(&self) -> &'static str {
        "markdown"
    }

    fn handles(&self, kind: ContentType) -> bool {
        kind == ContentType::MarkdownPreview
    }

    fn show(&mut self, ui: &mut Ui, tab: Id, state: &ContentState, cx: &mut PluginContext) {
        let ContentState::MarkdownPreview(md) = state else { return };
        let path = PathBuf::from(&md.file_path);
        let fresh = || MarkdownTab::new(path.clone(), md.shows_source, md.scroll_position as f32);
        let entry = self.tabs.entry(tab).or_insert_with(fresh);
        if entry.path != path {
            *entry = fresh();
        }
        entry.show(ui, tab, cx);
        let mut next = md.clone();
        next.shows_source = entry.shows_source;
        if let Some(scroll) = entry.settled_scroll(ui.ctx()) {
            if (f64::from(scroll) - md.scroll_position).abs() >= 1.0 {
                next.scroll_position = f64::from(scroll);
            }
        }
        if next != *md {
            cx.host.set_content(tab, ContentState::MarkdownPreview(next));
        }
    }

    fn is_dirty(&self, tab: Id) -> bool {
        self.tabs.get(&tab).and_then(|t| t.editor.as_ref()).is_some_and(EditorTab::dirty)
    }

    fn save(&mut self, tab: Id, _cx: &mut PluginContext) -> Result<(), String> {
        match self.tabs.get_mut(&tab).and_then(|t| t.editor.as_mut()) {
            Some(editor) => editor.save(),
            None => Ok(()),
        }
    }

    fn run_command(&mut self, id: &str, _cx: &mut PluginContext) -> bool {
        if let Some(tab) = id.strip_prefix(FIND_PREFIX).and_then(|t| t.parse::<Id>().ok()) {
            if let Some(entry) = self.tabs.get_mut(&tab) {
                match entry.editor.as_mut().filter(|_| entry.shows_source) {
                    Some(editor) => editor.open_find(false),
                    None => entry.find.open(),
                }
            }
            return true;
        }
        let Some(tab) = id.strip_prefix(RELOAD_PREFIX).and_then(|t| t.parse::<Id>().ok()) else {
            return false;
        };
        if let Some(editor) = self.tabs.get_mut(&tab).and_then(|t| t.editor.as_mut()) {
            editor.reload();
        }
        true
    }

    fn closed(&mut self, tab: Id) {
        self.tabs.remove(&tab);
    }
}

struct Loaded {
    blocks: Vec<Block>,
    modified: Option<SystemTime>,
}

fn load(path: &Path) -> Result<Loaded, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_SOURCE_BYTES {
        return Err(format!("This file is too large to preview ({}).", kit::human_bytes(meta.len())));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let blocks = parse(&String::from_utf8_lossy(&bytes));
    Ok(Loaded { blocks, modified: meta.modified().ok() })
}

fn decode_image(path: &Path) -> Result<ColorImage, String> {
    let image = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    let image = if image.width() > MAX_IMAGE_SIDE || image.height() > MAX_IMAGE_SIDE {
        image.thumbnail(MAX_IMAGE_SIDE, MAX_IMAGE_SIDE)
    } else {
        image
    };
    let rgba = image.into_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

enum Picture {
    Loading(Task<Result<ColorImage, String>>),
    Ready(TextureHandle),
    Failed(String),
}

struct MarkdownTab {
    path: PathBuf,
    doc: Option<Loaded>,
    loading: Option<Task<Result<Loaded, String>>>,
    watching: Option<Task<Option<SystemTime>>>,
    last_watch: Instant,
    error: Option<String>,
    shows_source: bool,
    pictures: HashMap<PathBuf, Picture>,
    /// Saved scroll offset, applied once after the first load.
    restore_scroll: Option<f32>,
    /// A heading to scroll to on the next frame.
    goto_anchor: Option<String>,
    /// The scroll offset shown, and when it last moved.
    scroll: f32,
    scrolled_at: Option<Instant>,
    /// The editor of Edit mode, made the first time it is shown.
    editor: Option<EditorTab>,
    /// The editor text version the preview was parsed from; `None` while the
    /// preview shows the file as read from disk.
    synced: Option<u64>,
    /// Find in the preview; Edit mode has the editor's own.
    find: find::Find,
}

/// What a click in the document asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// A link's target, as written.
    Link(String),
    /// A code block's text, from its copy button.
    Copy(String),
}

/// Draws short Markdown such as release notes in `ui`: smaller headings
/// without rules, and remote or relative images as links. The text is parsed
/// once and kept in egui's memory. Returns the clicks to act on.
pub fn show_notes(ui: &mut Ui, theme: &Theme, source: &str) -> Vec<Action> {
    let id = egui::Id::unique(("boo-markdown-notes", source));
    let blocks = ui.ctx().memory_mut(|m| m.data.get_temp::<Arc<Vec<Block>>>(id)).unwrap_or_else(|| {
        let blocks = Arc::new(parse(source));
        ui.ctx().memory_mut(|m| m.data.insert_temp(id, blocks.clone()));
        blocks
    });
    let (mut pictures, mut goto_anchor, mut actions) = (HashMap::new(), None, Vec::new());
    let mut view = View {
        theme,
        document: Path::new(""),
        pictures: &mut pictures,
        goto_anchor: &mut goto_anchor,
        actions: &mut actions,
        compact: true,
        find: None,
        found: None,
    };
    ui.push_id(id, |ui| {
        for (index, block) in blocks.iter().enumerate() {
            let joined = blocks.get(index + 1).is_some_and(Block::quoted);
            view.block(ui, index, block, joined);
        }
    });
    actions
}

impl MarkdownTab {
    fn new(path: PathBuf, shows_source: bool, scroll: f32) -> Self {
        Self {
            path,
            doc: None,
            loading: None,
            watching: None,
            last_watch: Instant::now(),
            error: None,
            shows_source,
            pictures: HashMap::new(),
            restore_scroll: (scroll > 0.0).then_some(scroll),
            goto_anchor: None,
            scroll,
            scrolled_at: None,
            editor: None,
            synced: None,
            find: find::Find::default(),
        }
    }

    fn start_load(&mut self, ctx: &egui::Context) {
        let path = self.path.clone();
        self.loading = Some(Task::spawn(Some(waker(ctx)), move || load(&path)));
    }

    /// Shows `doc`, parsed from the editor text version `synced` or from disk.
    fn set_doc(&mut self, doc: Loaded, synced: Option<u64>) {
        self.doc = Some(doc);
        self.synced = synced;
        self.find.invalidate();
        self.error = None;
        // Pictures may have changed with the text; decode them again.
        self.pictures.clear();
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if self.doc.is_none() && self.error.is_none() && self.loading.is_none() {
            self.start_load(ctx);
        }
        if let Some(result) = self.loading.as_mut().and_then(Task::take) {
            self.loading = None;
            match result {
                Ok(doc) => {
                    self.set_doc(doc, None);
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(stamp) = self.watching.as_mut().and_then(Task::take) {
            self.watching = None;
            let known = self.doc.as_ref().and_then(|d| d.modified);
            if stamp.is_some() && stamp != known && self.loading.is_none() {
                self.start_load(ctx);
            }
        }
        if self.watching.is_none() && self.loading.is_none() && self.last_watch.elapsed() >= WATCH_INTERVAL {
            self.last_watch = Instant::now();
            let path = self.path.clone();
            self.watching = Some(Task::spawn(None, move || std::fs::metadata(&path).and_then(|m| m.modified()).ok()));
        }
        ctx.request_repaint_after(WATCH_INTERVAL);
        for picture in self.pictures.values_mut() {
            if let Picture::Loading(task) = picture {
                if let Some(result) = task.take() {
                    *picture = match result {
                        Ok(image) => {
                            Picture::Ready(ctx.load_texture("boo-markdown-image", image, TextureOptions::LINEAR))
                        }
                        Err(error) => Picture::Failed(error),
                    };
                }
            }
        }
    }

    fn note_scroll(&mut self, offset: f32) {
        if (offset - self.scroll).abs() >= 1.0 {
            self.scroll = offset;
            self.scrolled_at = Some(Instant::now());
        }
    }

    /// The scroll offset to save: only once scrolling has rested a moment, so
    /// the session is not rewritten every frame of a scroll.
    fn settled_scroll(&self, ctx: &egui::Context) -> Option<f32> {
        match self.scrolled_at {
            Some(at) if at.elapsed() < SCROLL_SETTLE => {
                ctx.request_repaint_after(SCROLL_SETTLE - at.elapsed());
                None
            }
            _ => Some(self.scroll),
        }
    }

    fn show(&mut self, ui: &mut Ui, tab: Id, cx: &mut PluginContext) {
        self.poll(ui.ctx());
        let theme = cx.theme.clone();
        self.toolbar(ui, &theme, cx);
        if self.shows_source {
            let path = self.path.clone();
            let editor = self.editor.get_or_insert_with(|| EditorTab::new(Some(path), (1, 1)).embedded(RELOAD_PREFIX));
            editor.show(ui, tab, cx);
            return;
        }
        self.sync_from_editor();
        if let Some(error) = self.error.clone() {
            let path = self.path.to_string_lossy().to_string();
            kit::viewer_failed(ui, &theme, "Can't show this document", &error, |ui| {
                if ui.add(Button::secondary("Open in editor").size(ButtonSize::Sm)).clicked() {
                    cx.host.open_in_editor(&path);
                }
            });
            return;
        }
        let Some(doc) = self.doc.as_ref() else {
            kit::viewer_loading(ui, &theme, "Loading document…");
            return;
        };

        if self.find.open {
            self.find.bar(ui, &theme, &doc.blocks);
        }

        let mut area = egui::ScrollArea::vertical().id_salt(("boo-markdown", tab.0)).auto_shrink([false, false]);
        if let Some(y) = self.restore_scroll.take() {
            area = area.vertical_scroll_offset(y);
        }
        let mut actions = Vec::new();
        let offset = {
            let mut cx_view = View {
                theme: &theme,
                document: &self.path,
                pictures: &mut self.pictures,
                goto_anchor: &mut self.goto_anchor,
                actions: &mut actions,
                compact: false,
                find: self.find.open.then_some(&self.find),
                found: None,
            };
            let output = area.show(ui, |ui| {
                let width = ui.available_width().min(CONTENT_MAX_WIDTH);
                let margin = ((ui.available_width() - width) / 2.0).max(0.0);
                ui.horizontal(|ui| {
                    ui.add_space(margin.max(Space::LG));
                    ui.vertical(|ui| {
                        ui.set_max_width(width - 2.0 * Space::LG);
                        for (index, block) in doc.blocks.iter().enumerate() {
                            // A quote that goes on in the next block keeps its bar across the gap.
                            let joined = doc.blocks.get(index + 1).is_some_and(Block::quoted);
                            cx_view.block(ui, index, block, joined);
                        }
                        ui.add_space(Space::XXL);
                    });
                });
            });
            output.state.clamped_offset().y
        };
        self.find.reveal = false;
        self.note_scroll(offset);
        for action in actions {
            match action {
                Action::Copy(text) => {
                    cx.host.copy(&text);
                    cx.host.toast_kind("Copied", boo_plugin::ToastKind::Success);
                }
                Action::Link(href) => match resolve_link(&href, &self.path) {
                    Link::Anchor(anchor) => self.goto_anchor = Some(anchor),
                    Link::External(url) => cx.host.open_external(&url),
                    Link::File(path) if path.is_dir() => cx.host.reveal(&path.to_string_lossy()),
                    Link::File(path) => cx.host.open_file(&path.to_string_lossy()),
                },
            }
        }
    }

    /// Parses the editor's text into the preview when it holds edits the
    /// preview has not seen. A clean editor leaves the disk copy in place.
    fn sync_from_editor(&mut self) {
        let Some(editor) = self.editor.as_ref() else { return };
        let Some(version) = editor.version() else { return };
        if self.synced == Some(version) || (self.synced.is_none() && !editor.dirty()) {
            return;
        }
        let Some(source) = editor.text() else { return };
        let modified = self.doc.as_ref().and_then(|d| d.modified);
        self.set_doc(Loaded { blocks: parse(&source), modified }, Some(version));
    }

    fn toolbar(&mut self, ui: &mut Ui, theme: &Theme, cx: &mut PluginContext) {
        let path = self.path.to_string_lossy().to_string();
        kit::bar(ui, theme, Edge::Top, |ui| {
            ui.add(Segmented::new(&mut self.shows_source).option(false, "Preview").option(true, "Edit"));
            if self.editor.as_ref().is_some_and(EditorTab::dirty) {
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(Space::MD), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.0, theme.text_secondary);
            }
            kit::bar_divider(ui, theme);
            kit::file_actions(ui, cx.host, &path);
            if ui.icon_button(Icon::RefreshCw, "Reload").clicked() {
                self.error = None;
                self.start_load(ui.ctx());
            }
            kit::bar_end(ui, |ui| kit::bar_caption(ui, theme, &path));
        });
    }
}

/// Borrowed state for laying out one frame of the preview.
struct View<'a> {
    theme: &'a Theme,
    document: &'a Path,
    pictures: &'a mut HashMap<PathBuf, Picture>,
    goto_anchor: &'a mut Option<String>,
    actions: &'a mut Vec<Action>,
    /// Dialog-sized: smaller headings without rules, no local images.
    compact: bool,
    /// The open find, whose matches are marked.
    find: Option<&'a find::Find>,
    /// Where the match to scroll to was drawn.
    found: Option<egui::Rect>,
}

impl View<'_> {
    fn block(&mut self, ui: &mut Ui, index: usize, block: &Block, joined: bool) {
        let theme = self.theme;
        match block {
            Block::Heading { level, spans, anchor } => {
                let role = match (self.compact, level) {
                    (true, 1 | 2) => Type::Headline,
                    (true, _) => Type::BodyStrong,
                    (false, 1) => Type::Display,
                    (false, 2) => Type::Title,
                    (false, 3) => Type::ControlStrong,
                    (false, _) => Type::BodyStrong,
                };
                let above = match (self.compact, *level <= 2) {
                    (true, _) if index == 0 => 0.0,
                    (false, true) => Space::XL,
                    _ => Space::MD,
                };
                ui.add_space(above);
                let response = self.spans(ui, (index, 0), spans, role, theme.foreground);
                if *level <= 2 && !self.compact {
                    ui.add_space(Space::XXS);
                    ui.separator();
                }
                if self.goto_anchor.as_deref() == Some(anchor.as_str()) {
                    response.scroll_to_me(Some(Align::TOP));
                    *self.goto_anchor = None;
                }
                ui.add_space(Space::XS);
            }
            Block::Paragraph(spans) => {
                self.spans(ui, (index, 0), spans, Type::Control, theme.foreground);
                ui.add_space(Space::MD);
            }
            Block::Item { depth, marker, spans } => {
                ui.horizontal_top(|ui| {
                    ui.add_space(Space::XS + *depth as f32 * Space::XXL);
                    let (rect, _) = ui.allocate_exact_size(MARKER_SIZE, egui::Sense::hover());
                    let glyph = match marker {
                        Marker::Bullet => ["\u{2022}", "\u{25e6}", "\u{25aa}"][depth % 3].to_string(),
                        Marker::Number(n) => format!("{n}."),
                        Marker::Task(done) => {
                            let icon = if *done { Icon::SquareCheck } else { Icon::Square };
                            let size = IconSize::STANDARD;
                            let center = egui::pos2(rect.right() - Space::XS - size / 2.0, rect.center().y);
                            paint_icon(ui.painter(), center, icon, size, theme.muted);
                            String::new()
                        }
                        Marker::Continued => String::new(),
                    };
                    ui.painter().text(
                        rect.right_top() + Vec2::new(-Space::XS, 1.0),
                        egui::Align2::RIGHT_TOP,
                        glyph,
                        Type::Control.font(),
                        theme.text_secondary,
                    );
                    ui.vertical(|ui| {
                        let done = matches!(marker, Marker::Task(true));
                        self.spans(
                            ui,
                            (index, 0),
                            spans,
                            Type::Control,
                            if done { theme.text_secondary } else { theme.foreground },
                        );
                    });
                });
                ui.add_space(Space::XS);
            }
            Block::Quote(spans) => {
                let response = ui.horizontal_top(|ui| {
                    ui.add_space(Space::XL);
                    ui.vertical(|ui| self.spans(ui, (index, 0), spans, Type::Control, theme.text_secondary));
                });
                ui.add_space(Space::MD);
                quote_bar(ui, response.response.rect, joined, theme);
            }
            Block::Code { lang, text, syntax, depth, quote } => {
                // Inside a list the block lines up with its item's text; inside
                // a quote it keeps the quote's bar.
                let indent = match depth {
                    Some(depth) => Space::XS + *depth as f32 * Space::XXL + MARKER_SIZE.x,
                    None if *quote => Space::XL,
                    None => 0.0,
                };
                let response = ui.horizontal_top(|ui| {
                    ui.add_space(indent);
                    ui.vertical(|ui| self.code(ui, index, lang, text, syntax));
                });
                ui.add_space(Space::MD);
                if *quote {
                    quote_bar(ui, response.response.rect, joined, theme);
                }
            }
            Block::Image { src, alt } => {
                self.image(ui, src, alt);
                ui.add_space(Space::MD);
            }
            Block::Table { header, rows } => {
                egui::ScrollArea::horizontal().id_salt(("table", index)).show(ui, |ui| {
                    egui::Grid::new(("table-grid", index)).striped(true).spacing([Space::XL, Space::SM]).show(
                        ui,
                        |ui| {
                            for (part, cell) in header.iter().enumerate() {
                                self.cell(ui, (index, part), cell, Type::ControlStrong, theme.foreground);
                            }
                            ui.end_row();
                            let mut part = header.len();
                            for row in rows {
                                for cell in row {
                                    self.cell(ui, (index, part), cell, Type::Control, theme.foreground);
                                    part += 1;
                                }
                                ui.end_row();
                            }
                        },
                    );
                    reveal_x(ui, self.found);
                });
                ui.add_space(Space::MD);
            }
            Block::Rule => {
                ui.add_space(Space::XS);
                ui.separator();
                ui.add_space(Space::XS);
            }
        }
        reveal_y(ui, self.found.take());
    }

    /// A code block: its language and a copy button over the highlighted text.
    fn code(&mut self, ui: &mut Ui, index: usize, lang: &str, text: &str, syntax: &[Syntax]) {
        let theme = self.theme;
        egui::Frame::new()
            .fill(theme.surface)
            .stroke(Stroke::new(1.0, theme.border))
            .corner_radius(Radius::CONTROL)
            .inner_margin(Space::LG)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let copy = |ui: &mut Ui, actions: &mut Vec<Action>| {
                    let response = kit::tool_button(ui, Icon::Copy, "Copy code");
                    if response.clicked() {
                        actions.push(Action::Copy(text.to_string()));
                    }
                    response
                };
                let mut job = code_job(text, syntax, theme);
                let target = self.find.and_then(|f| f.mark(&mut job, (index, 0), 0, theme));
                let code = |ui: &mut Ui| {
                    egui::ScrollArea::horizontal().id_salt(("code", index)).show(ui, |ui| {
                        self.found = label(ui, egui::Label::new(job).selectable(true).extend(), target);
                        reveal_x(ui, self.found);
                    });
                };
                if lang.is_empty() {
                    // No language to caption: the button sits beside the code
                    // instead of on a row of its own.
                    ui.horizontal_top(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(Align::Min), |ui| {
                            // The first line sits level with the button.
                            let button = copy(ui, self.actions).rect.height();
                            let row = ui.fonts_mut(|f| f.row_height(&Type::MonoBody.font()));
                            ui.with_layout(egui::Layout::left_to_right(Align::Min), |ui| {
                                ui.vertical(|ui| {
                                    ui.add_space(((button - row) / 2.0).max(0.0));
                                    code(ui);
                                });
                            });
                        });
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(Type::Caption.rich(lang).color(theme.text_secondary));
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            copy(ui, self.actions);
                        });
                    });
                    code(ui);
                }
            });
    }

    /// Lays out a run of styled text in `role`; links report clicks as
    /// actions. Bold spans take the role's semibold weight.
    fn spans(&mut self, ui: &mut Ui, at: RunAt, spans: &[Span], role: Type, color: egui::Color32) -> egui::Response {
        ui.horizontal_wrapped(|ui| self.span_widgets(ui, at, spans, role, color)).response
    }

    /// A table cell: one unwrapped line. A grid lays a cell out at its last
    /// measured column width, which starts near zero, so wrapped text would
    /// break after every word and keep the column that narrow.
    fn cell(&mut self, ui: &mut Ui, at: RunAt, spans: &[Span], role: Type, color: egui::Color32) {
        ui.scope(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            ui.horizontal(|ui| self.span_widgets(ui, at, spans, role, color));
        });
    }

    /// The widgets for `spans`, side by side in `ui`.
    fn span_widgets(&mut self, ui: &mut Ui, at: RunAt, spans: &[Span], role: Type, color: egui::Color32) {
        let theme = self.theme;
        let find = self.find.filter(|f| f.hits(at));
        let mut base = 0;
        ui.spacing_mut().item_spacing.x = 0.0;
        for span in spans {
            let role = if span.style.bold { strong(role) } else { role };
            let mut text = role.rich(&span.text).color(color);
            if span.style.italic {
                text = text.italics();
            }
            if span.style.strike {
                text = text.strikethrough();
            }
            if span.style.code {
                text = text.code().font(code_font(role));
            }
            if span.link.is_some() {
                text = text.color(theme.accent);
            }
            let mut text = egui::WidgetText::from(text);
            let mut target = None;
            if let Some(find) = find {
                let job = text.into_layout_job(ui.style(), egui::FontSelection::Default, ui.text_valign());
                let mut job = Arc::unwrap_or_clone(job);
                target = find.mark(&mut job, at, base, theme);
                text = job.into();
            }
            base += span.text.len();
            match &span.link {
                Some(href) => {
                    let response = ui.add(egui::Link::new(text));
                    if target.is_some() {
                        self.found = Some(response.rect);
                    }
                    if response.clicked() {
                        self.actions.push(Action::Link(href.clone()));
                    }
                    response.on_hover_text(href);
                }
                None => {
                    let found = label(ui, egui::Label::new(text).selectable(true), target);
                    self.found = self.found.or(found);
                }
            }
        }
    }

    fn image(&mut self, ui: &mut Ui, src: &str, alt: &str) {
        let theme = self.theme;
        let local = if self.compact { None } else { local_path(src, self.document) };
        let Some(path) = local else {
            let label = if alt.is_empty() { src } else { alt };
            if ui
                .link(Type::Control.rich(format!("{} {label}", Icon::Image.char())).color(theme.accent))
                .on_hover_text(src)
                .clicked()
            {
                self.actions.push(Action::Link(src.to_string()));
            }
            return;
        };
        let ctx = ui.ctx().clone();
        let picture = self
            .pictures
            .entry(path.clone())
            .or_insert_with(|| Picture::Loading(Task::spawn(Some(waker(&ctx)), move || decode_image(&path))));
        match picture {
            Picture::Loading(_) => {
                ui.label(Type::Control.rich(format!("Loading {alt}…")).color(theme.text_secondary));
            }
            Picture::Failed(error) => {
                ui.label(Type::Control.rich(format!("{} {alt}", Icon::Image.char())).color(theme.text_secondary))
                    .on_hover_text(error.as_str());
            }
            Picture::Ready(texture) => {
                let size = texture.resolution_vec2();
                let width = size.x.min(ui.available_width());
                let shown = size * (width / size.x.max(1.0));
                ui.add(egui::Image::from_texture((texture.id(), shown))).on_hover_text(alt);
            }
        }
    }
}

/// Adds a selectable `label`. Returns where its char `target` was drawn.
fn label(ui: &mut Ui, label: egui::Label, target: Option<usize>) -> Option<egui::Rect> {
    let Some(target) = target else {
        ui.add(label);
        return None;
    };
    // Laid out here instead of by `ui.add`, for the place of the char.
    let (pos, galley, response) = label.layout_in_ui(ui);
    let found = galley.pos_from_cursor(CCursor::new(target)).translate(pos.to_vec2());
    let color = ui.visuals().text_color();
    LabelSelectionState::label_text_selection(ui, &response, pos, galley, color, Stroke::NONE);
    Some(found)
}

/// Scrolls the horizontal area `ui` is in to `found`, unless it is in view.
/// A scroll area drops the target of the axis it does not scroll, so the
/// preview scrolls to it on its own, see [`reveal_y`].
fn reveal_x(ui: &Ui, found: Option<egui::Rect>) {
    if let Some(rect) = found.filter(|r| r.left() < ui.clip_rect().left() || r.right() > ui.clip_rect().right()) {
        ui.scroll_to_rect(rect, Some(Align::Center));
    }
}

/// Scrolls the preview to `found`, unless it is in view.
fn reveal_y(ui: &Ui, found: Option<egui::Rect>) {
    if let Some(rect) = found.filter(|r| r.top() < ui.clip_rect().top() || r.bottom() > ui.clip_rect().bottom()) {
        ui.scroll_to_rect(rect, Some(Align::Center));
    }
}

/// `text` in the mono font, coloured by its `syntax` ranges the way the editor
/// colours them.
fn code_job(text: &str, syntax: &[Syntax], theme: &Theme) -> egui::text::LayoutJob {
    let font = Type::MonoBody.font();
    let mut job = egui::text::LayoutJob::default();
    let mut push = |part: &str, color| {
        if !part.is_empty() {
            job.append(part, 0.0, egui::TextFormat::simple(font.clone(), color));
        }
    };
    let mut at = 0;
    for span in syntax {
        let (Some(before), Some(part)) = (text.get(at..span.range.start), text.get(span.range.clone())) else {
            continue;
        };
        push(before, theme.foreground);
        push(part, syntax_color(theme, span.kind));
        at = span.range.end;
    }
    push(text.get(at..).unwrap_or(""), theme.foreground);
    job
}

/// The bar beside quoted text, drawn after the gap below it. A quote that
/// goes on in the next block draws it across that gap, down to where the next
/// block starts.
fn quote_bar(ui: &Ui, rect: egui::Rect, joined: bool, theme: &Theme) {
    let bottom = if joined { ui.cursor().top() } else { rect.bottom() };
    ui.painter().vline(rect.left() + 3.0, rect.top()..=bottom, Stroke::new(3.0, theme.border));
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{RecordingHost, TerminalContext};

    /// Draws one frame of `tab` in a small window, after `events`.
    fn frame(ctx: &egui::Context, tab: &mut MarkdownTab, id: Id, events: Vec<egui::Event>) {
        let (terminal, theme, mut host) = (TerminalContext::default(), Theme::default(), RecordingHost::new());
        let mut cx = PluginContext::new("markdown", &terminal, &theme, &mut host);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(600.0, 400.0));
        let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        // The textures are not painted here.
        ctx.run_ui(input, |ui| tab.show(ui, id, &mut cx)).textures_delta.clear();
    }

    fn press(key: egui::Key) -> Vec<egui::Event> {
        let modifiers = egui::Modifiers::NONE;
        vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]
    }

    #[test]
    fn find_scrolls_the_preview_to_the_match_and_closes_on_escape() {
        let filler = "text\n\n".repeat(80);
        let code = "line\n".repeat(80);
        let source = format!("{filler}a [needle](x) b\n\n{filler}```\n{code}needle\n{code}```\n\n{filler}| a |\n|---|\n| needle |\n\n{filler}");
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        boo_plugin::style::install_fonts(&mut fonts);
        ctx.set_fonts(fonts);
        let id = Id::new();
        let mut tab = MarkdownTab::new(PathBuf::from("/nonexistent/a.md"), false, 0.0);
        tab.doc = Some(Loaded { blocks: parse(&source), modified: None });
        frame(&ctx, &mut tab, id, Vec::new());
        tab.find.open();
        frame(&ctx, &mut tab, id, Vec::new());
        frame(&ctx, &mut tab, id, vec![egui::Event::Text("needle".into())]);
        let settle = |tab: &mut MarkdownTab| (0..60).for_each(|_| frame(&ctx, tab, id, Vec::new()));
        settle(&mut tab);
        let link = tab.scroll;
        assert!(link > 400.0, "scrolled to the link: {link}");
        frame(&ctx, &mut tab, id, press(egui::Key::Enter));
        settle(&mut tab);
        // Past the filler and the code lines above the match, not at the top
        // of the code block.
        assert!(tab.scroll > link * 2.0 + 400.0, "scrolled into the code: {} after {link}", tab.scroll);
        let in_code = tab.scroll;
        frame(&ctx, &mut tab, id, press(egui::Key::Enter));
        settle(&mut tab);
        assert!(tab.scroll > in_code + 1000.0, "scrolled to the table: {} after {in_code}", tab.scroll);
        frame(&ctx, &mut tab, id, press(egui::Key::Escape));
        assert!(!tab.find.open);
    }
}
