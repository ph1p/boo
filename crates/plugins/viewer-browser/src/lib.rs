//! Browser content viewer: an embedded web view on macOS and Windows, with
//! back, forward, reload and an address bar. Elsewhere (and in detached
//! windows) the tab keeps the address and opens pages in the system browser.

mod embed;
mod page;
mod url;

use std::collections::HashMap;

use boo_plugin::egui::{self, Key, Ui};
use boo_plugin::poll::{waker, Task};
use boo_plugin::style::{paint_icon, Button, Icon, IconSize, Radius, Size, Space, Type};
use boo_plugin::{
    ui as kit, Command, ContentState, ContentType, ContentViewer, Id, Manifest, NativeWindowEvent, Plugin,
    PluginContext, Registry, Theme,
};

pub use url::{file_path, file_url, html_title, resolve_input, search_url};

/// Focuses the address bar of the focused browser tab.
pub const OPEN_LOCATION: &str = "browser.open_location";
pub const RELOAD: &str = "browser.reload";
pub const BACK: &str = "browser.back";
pub const FORWARD: &str = "browser.forward";
/// Opens the find in page bar of the focused browser tab. The app sends it
/// for Find (Cmd+F) while a browser tab has focus: the menu owns the key.
pub const FIND: &str = "browser.find";

/// Adds this crate's contributions to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_viewer(BrowserViewer::default());
    registry.add_plugin(BrowserCommands);
    registry.on_native_window(native_window);
}

/// Embedded pages are child views of the window their tab is drawn in: the
/// main window (sent each frame; a no-op on Linux), or another viewport's
/// (a second main window, a detached pane), whose handle stays valid until
/// it closes. A page whose tab moves to another window moves with it; the
/// pages of a closed viewport hide until their tab is drawn elsewhere.
fn native_window(event: &NativeWindowEvent) {
    match *event {
        NativeWindowEvent::Main(window) => embed::set_parent(&window),
        NativeWindowEvent::Viewport(viewport, window) => embed::set_parent_for(viewport, &window),
        NativeWindowEvent::ViewportClosed(viewport) => embed::forget_parent(viewport),
    }
}

/// Whether `viewport` has a window registered for pages.
pub fn has_viewport_window(viewport: boo_plugin::egui::ViewportId) -> bool {
    embed::has_parent(viewport)
}

/// Lists the browser commands for the palette and the menu bar. It runs
/// none: the viewer, which holds the pages, takes them.
struct BrowserCommands;

impl Plugin for BrowserCommands {
    fn manifest(&self) -> Manifest {
        Manifest::new("browser", "Browser", "globe").description("Browser tab commands").no_sidebar()
    }

    fn commands(&self) -> Vec<Command> {
        [
            (OPEN_LOCATION, "Open Location\u{2026}"),
            (RELOAD, "Reload Page"),
            (BACK, "Back"),
            (FORWARD, "Forward"),
            (FIND, "Find in Page\u{2026}"),
        ]
        .into_iter()
        .map(|(id, title)| Command::new(id, title).menu("View"))
        .collect()
    }
}

#[derive(Default)]
pub struct BrowserViewer {
    tabs: HashMap<Id, BrowserTab>,
    /// Page icons by address, shared by every tab; `None` for one that
    /// failed, so it is not fetched again.
    icons: HashMap<String, Option<egui::TextureHandle>>,
}

impl ContentViewer for BrowserViewer {
    fn id(&self) -> &'static str {
        "browser"
    }

    fn handles(&self, kind: ContentType) -> bool {
        kind == ContentType::Browser
    }

    fn show(&mut self, ui: &mut Ui, tab: Id, state: &ContentState, cx: &mut PluginContext) {
        let ContentState::Browser(browser) = state else { return };
        let entry = self.tabs.entry(tab).or_insert_with(|| BrowserTab::new(&browser.url));
        // The host navigated this tab (for example a link opened from a pane).
        if entry.origin != browser.url {
            *entry = BrowserTab::new(&browser.url);
            if !entry.url.is_empty() {
                embed::load(tab, &entry.url);
            }
        }
        entry.show(ui, tab, cx);
        self.update_icon(ui.ctx(), tab);
        let Some(entry) = self.tabs.get_mut(&tab) else { return };
        let mut next = browser.clone();
        if !entry.url.is_empty() {
            next.url.clone_from(&entry.url);
        }
        if let Some(title) = entry.title.as_ref().filter(|t| !t.is_empty()) {
            next.title.clone_from(title);
        } else if next.url != browser.url && entry.reading.is_none() {
            next.title = url_label(&next.url);
        }
        if next != *browser {
            // Our own navigation, not the host's: keep the tab.
            entry.origin.clone_from(&next.url);
            cx.host.set_content(tab, ContentState::Browser(next));
        }
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        if ![OPEN_LOCATION, RELOAD, BACK, FORWARD, FIND].contains(&id) {
            return false;
        }
        // Only the focused tab, and only when it is a browser tab.
        let Some((tab, entry)) = cx.terminal.tab.and_then(|tab| Some((tab, self.tabs.get_mut(&tab)?))) else {
            return false;
        };
        match id {
            OPEN_LOCATION => entry.focus_bar = true,
            RELOAD => embed::reload(tab),
            BACK => embed::back(tab),
            FIND => entry.open_find(),
            _ => embed::forward(tab),
        }
        cx.host.request_repaint();
        true
    }

    fn closed(&mut self, tab: Id) {
        self.tabs.remove(&tab);
        boo_plugin::favicon::set(tab, None);
        embed::close(tab);
    }
}

impl BrowserViewer {
    /// Hands tab `tab`'s page icon to the tab bar, decoding it once per
    /// address. A page on another site drops it until that site's arrives.
    fn update_icon(&mut self, ctx: &egui::Context, tab: Id) {
        let Some(entry) = self.tabs.get_mut(&tab) else { return };
        let site = page::site(&entry.url);
        if let Some((href, bytes)) = entry.icon.take() {
            let icon = self
                .icons
                .entry(href)
                .or_insert_with_key(|href| {
                    let image = page::decode_icon(bytes.as_deref()?)?;
                    Some(ctx.load_texture(format!("favicon:{href}"), image, egui::TextureOptions::LINEAR))
                })
                .clone();
            entry.icon_site = site.to_string();
            boo_plugin::favicon::set(tab, icon);
        } else if entry.icon_site != site {
            entry.icon_site = site.to_string();
            boo_plugin::favicon::set(tab, None);
        }
    }
}

/// The find in page bar's state.
struct Find {
    open: bool,
    query: String,
    /// Give the field the keys next frame.
    focus: bool,
    /// The page's last report, see [`page::find_label`].
    selected: i32,
    total: i32,
}

impl Default for Find {
    fn default() -> Self {
        Self { open: false, query: String::new(), focus: false, selected: -1, total: -1 }
    }
}

struct BrowserTab {
    /// The URL the host gave this tab.
    origin: String,
    /// The URL shown, after any input in the bar.
    url: String,
    input: String,
    /// The page title: the embedded page's, or a local HTML file's read off
    /// the UI thread.
    title: Option<String>,
    reading: Option<Task<Option<String>>>,
    loading: bool,
    /// Give the address bar the keys next frame.
    focus_bar: bool,
    /// The web view could not be made: show the fallback.
    failed: bool,
    find: Find,
    /// The site of the page whose icon the tab shows.
    icon_site: String,
    /// The icon the page reported, for the viewer to decode.
    icon: Option<(String, Option<Vec<u8>>)>,
}

impl BrowserTab {
    fn new(url: &str) -> Self {
        let shown = page_address(url);
        let mut tab = Self {
            origin: url.to_string(),
            focus_bar: shown.is_empty(),
            url: shown.clone(),
            input: shown,
            title: None,
            reading: None,
            loading: false,
            failed: false,
            find: Find::default(),
            icon_site: String::new(),
            icon: None,
        };
        tab.read_title(None);
        tab
    }

    fn read_title(&mut self, ctx: Option<&egui::Context>) {
        self.title = None;
        self.reading = file_path(&self.url).map(|path| {
            Task::spawn(ctx.map(waker), move || {
                let bytes = std::fs::read(&path).ok()?;
                let head = &bytes[..bytes.len().min(64 * 1024)];
                html_title(&String::from_utf8_lossy(head))
            })
        });
    }

    /// Whether this tab shows its page in place.
    fn embedded(&self, ctx: &egui::Context) -> bool {
        !self.failed && embed::ready(ctx)
    }

    fn navigate(&mut self, ui: &Ui, tab: Id, cx: &mut PluginContext) {
        let Some(url) = resolve_input(&self.input, &[]) else { return };
        self.input = url.clone();
        self.url = url;
        // A new address gets a new try at making the view.
        self.failed = false;
        if self.embedded(ui.ctx()) {
            // A tab without a view yet makes one on this URL when drawn.
            self.title = None;
            embed::load(tab, &self.url);
        } else {
            self.read_title(Some(ui.ctx()));
            cx.host.open_external(&self.url);
        }
    }

    /// Takes what the page reported: its address, title, loading state, and
    /// the pages it asked to open, which open as browser tabs.
    fn sync(&mut self, tab: Id, editing: bool, cx: &mut PluginContext) {
        let Some(events) = embed::take(tab) else { return };
        if let Some(url) = events.url.filter(|u| !u.is_empty() && u != "about:blank") {
            if !editing {
                self.input.clone_from(&url);
            }
            self.url = url;
        }
        if let Some(title) = events.title {
            self.reading = None;
            self.title = Some(title).filter(|t| !t.is_empty());
        }
        if let Some(loading) = events.loading {
            self.loading = loading;
        }
        for url in events.opened {
            cx.host.open_tab(ContentType::Browser, &url);
        }
        // Cmd+L or Cmd+R pressed while the page had the keyboard.
        if events.location {
            embed::unfocus(tab);
            self.focus_bar = true;
        }
        if events.reload {
            embed::reload(tab);
        }
        if events.find {
            embed::unfocus(tab);
            self.open_find();
        }
        if let Some((selected, total)) = events.matches {
            (self.find.selected, self.find.total) = (selected, total);
        }
        if events.icon.is_some() {
            self.icon = events.icon;
        }
        // A new page forgot the search: run it again.
        if events.loading == Some(false) && self.find.open && !self.find.query.is_empty() {
            embed::eval(tab, &page::search_script(&self.find.query));
        }
    }

    fn open_find(&mut self) {
        self.find.open = true;
        self.find.focus = true;
    }

    /// "Find in page", its count, previous, next and close.
    fn find_bar(&mut self, ui: &mut Ui, tab: Id, theme: &Theme) {
        let mut step = None;
        let mut close = false;
        bar_row(ui, |ui| {
            let response = ui.add(bar_field(&mut self.find.query, "Find in page").desired_width(FIND_FIELD_WIDTH));
            boo_plugin::style::focus_ring(ui, &response);
            if std::mem::take(&mut self.find.focus) {
                response.request_focus();
            }
            if response.changed() {
                embed::eval(tab, &page::search_script(&self.find.query));
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                step = Some(!ui.input(|i| i.modifiers.shift));
                response.request_focus();
            }
            if (response.has_focus() || response.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) {
                close = true;
            }
            let color = if self.find.total == 0 { theme.red } else { theme.text_secondary };
            ui.label(Type::Body.rich(page::find_label(self.find.selected, self.find.total)).color(color));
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
            embed::eval(tab, &page::step_script(forward));
        }
        if close {
            embed::eval(tab, page::END_SCRIPT);
            self.find = Find::default();
        }
    }

    fn show(&mut self, ui: &mut Ui, tab: Id, cx: &mut PluginContext) {
        if let Some(title) = self.reading.as_mut().and_then(Task::take) {
            self.reading = None;
            self.title = title;
        }
        let theme = cx.theme.clone();
        let bar_id = ui.make_persistent_id(("boo-browser-url", tab.0));
        let editing = ui.memory(|m| m.has_focus(bar_id));
        self.sync(tab, editing, cx);
        let embedded = self.embedded(ui.ctx());
        // Open Location, Reload and Find while egui has the keyboard: Cmd+L,
        // Cmd+R and Cmd+F (Ctrl off macOS), only in the focused tab. The menu items carry
        // no accelerator, so terminal tabs keep the keys.
        if cx.terminal.tab == Some(tab) {
            let (location, reload, find) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::COMMAND, Key::L),
                    i.consume_key(egui::Modifiers::COMMAND, Key::R),
                    embedded && i.consume_key(egui::Modifiers::COMMAND, Key::F),
                )
            });
            self.focus_bar |= location;
            if reload {
                embed::reload(tab);
            }
            if find {
                self.open_find();
            }
        }
        bar_row(ui, |ui| {
            if embedded {
                self.history_buttons(ui, tab);
            }
            // The buttons at the right are added first, right to left, so the
            // field takes exactly the room between the two groups.
            let response = ui
                .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = Space::BAR_GAP;
                    if kit::tool_button(ui, Icon::Copy, "Copy URL").clicked() && !self.url.is_empty() {
                        cx.host.copy(&self.url);
                        cx.host.toast_kind("Copied", boo_plugin::ToastKind::Success);
                    }
                    if embedded {
                        if kit::tool_button(ui, Icon::ExternalLink, "Open in system browser").clicked()
                            && !self.url.is_empty()
                        {
                            cx.host.open_external(&self.url);
                        }
                    } else if ui
                        .add(Button::secondary("Open in browser").enabled(!self.input.trim().is_empty()))
                        .clicked()
                    {
                        self.navigate(ui, tab, cx);
                    }
                    let width = ui.available_width().max(URL_BAR_MIN_WIDTH);
                    self.address_field(ui, bar_id, width, &theme)
                })
                .inner;
            // Cmd+L, or a click into the resting bar, selects the whole
            // address, so typing replaces it.
            if std::mem::take(&mut self.focus_bar) {
                response.request_focus();
                select_all(ui.ctx(), bar_id, &self.input);
            } else if response.gained_focus() {
                select_all(ui.ctx(), bar_id, &self.input);
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                self.navigate(ui, tab, cx);
            }
            if ui.input(|i| i.key_pressed(Key::Escape)) && (response.has_focus() || response.lost_focus()) {
                self.input = self.url.clone();
                response.surrender_focus();
            }
        });
        if embedded && self.find.open {
            ui.add_space(Space::SM);
            self.find_bar(ui, tab, &theme);
        }
        if embedded && !self.url.is_empty() {
            ui.add_space(Space::SM);
            let rect = ui.available_rect_before_wrap();
            ui.allocate_rect(rect, egui::Sense::hover());
            if embed::show(ui, tab, rect, &self.url) {
                return;
            }
            self.failed = true;
        }
        self.body(ui, &theme, cx);
    }

    fn history_buttons(&mut self, ui: &mut Ui, tab: Id) {
        let (back, forward) = embed::history(tab);
        if ui.add_enabled_ui(back, |ui| kit::tool_button(ui, Icon::ArrowLeft, "Back")).inner.clicked() {
            embed::back(tab);
        }
        if ui.add_enabled_ui(forward, |ui| kit::tool_button(ui, Icon::ArrowRight, "Forward")).inner.clicked() {
            embed::forward(tab);
        }
        let tip = if self.loading { "Loading\u{2026}" } else { "Reload" };
        if kit::tool_button(ui, Icon::RefreshCw, tip).clicked() {
            embed::reload(tab);
        }
    }

    /// The address bar: an icon for the kind of page, the address with its
    /// host picked out while the bar rests, and a loading line along the bottom.
    fn address_field(&mut self, ui: &mut Ui, id: egui::Id, width: f32, theme: &Theme) -> egui::Response {
        let focused = ui.memory(|m| m.has_focus(id));
        let rect = ui.allocate_exact_size(egui::vec2(width, Size::CONTROL), egui::Sense::hover()).0;
        let painter = ui.painter_at(rect);
        let (fill, border) =
            if focused { (theme.background, theme.focus_border) } else { (theme.control_fill, theme.border) };
        let radius = Radius::corners(Radius::CONTROL);
        painter.rect(rect, radius, fill, egui::Stroke::new(1.0, border), egui::StrokeKind::Inside);

        let icon_x = rect.left() + Space::MD + IconSize::INLINE / 2.0;
        let icon = if focused { Icon::Search } else { address_icon(&self.url) };
        paint_icon(&painter, egui::pos2(icon_x, rect.center().y), icon, IconSize::INLINE, theme.text_tertiary);
        if self.loading {
            loading_line(ui, &painter, rect, theme.accent);
        }

        let text_rect = egui::Rect::from_min_max(
            egui::pos2(icon_x + IconSize::INLINE / 2.0 + Space::SM, rect.top()),
            egui::pos2(rect.right() - Space::MD, rect.bottom()),
        );
        // At rest the bar shows the address dressed up; the first click hands
        // it the raw text to edit.
        let resting = !focused && !self.url.is_empty() && self.input == self.url;
        let parts = if resting { address_parts(&self.url) } else { Vec::new() };
        let mut shown: String = parts.iter().map(|(text, _)| text.as_str()).collect();
        let text = if resting { &mut shown } else { &mut self.input };
        let font = Type::Body.font();
        let colors = [theme.text, theme.text_tertiary];
        let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, wrap: f32| {
            let mut job = egui::text::LayoutJob::default();
            if resting {
                for (part, strong) in &parts {
                    let color = colors[usize::from(!*strong)];
                    job.append(part, 0.0, egui::TextFormat::simple(font.clone(), color));
                }
            } else {
                job.append(text.as_str(), 0.0, egui::TextFormat::simple(font.clone(), theme.text));
            }
            job.wrap.max_width = wrap;
            job.wrap.max_rows = 1;
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let edit = egui::TextEdit::singleline(text)
            .id(id)
            .frame(egui::Frame::NONE)
            .hint_text(Type::Body.rich("Search or enter address").color(theme.text_tertiary))
            .align(egui::Align2::LEFT_CENTER)
            .margin(egui::Margin::ZERO)
            .desired_width(text_rect.width())
            .min_size(text_rect.size())
            .layouter(&mut layouter);
        let response = ui.put(text_rect, edit);
        boo_plugin::style::focus_ring_at(ui, &response, rect, radius);
        response
    }

    /// What the body says when no page is drawn here.
    fn note(&self, ctx: &egui::Context) -> &'static str {
        if self.failed {
            "Boo could not create the web view, so it shows pages in your system browser. This tab keeps the address."
        } else if embed::ready(ctx) {
            "Type an address or a search above and press Return."
        } else {
            "This window cannot embed web pages, so Boo shows them in your system browser. This tab keeps the address."
        }
    }

    /// The page summary in place of a web view: the shared empty state with
    /// the page's title, why it is not drawn here and the way out.
    fn body(&mut self, ui: &mut Ui, theme: &Theme, cx: &mut PluginContext) {
        let title = match &self.title {
            Some(title) => title.clone(),
            None if self.url.is_empty() => "New tab".to_string(),
            None => "Web page".to_string(),
        };
        let note = self.note(ui.ctx());
        let url = self.url.clone();
        let source = file_path(&url);
        let mut state = kit::EmptyState::new(Icon::Globe, &title).body(note);
        if !url.is_empty() {
            state = state.action_icon("Open in system browser", Icon::ExternalLink);
        }
        if source.is_some() {
            state = state.secondary("Edit source");
        }
        let (response, reveal) = state.show_with(ui, theme, |ui| {
            let mut reveal = false;
            if source.is_some() {
                ui.add_space(Space::XS);
                reveal = ui.add(Button::plain("Reveal")).clicked();
            }
            if !url.is_empty() {
                ui.add_space(Space::MD);
                ui.add(egui::Label::new(Type::MonoCaption.rich(&url).color(theme.text_tertiary)).wrap());
            }
            reveal
        });
        if response.action {
            cx.host.open_external(&url);
        }
        if let Some(path) = source {
            if response.secondary {
                cx.host.open_in_editor(&path);
            }
            if reveal {
                cx.host.reveal(&path);
            }
        }
    }
}

/// The narrowest the URL field gets.
const URL_BAR_MIN_WIDTH: f32 = 120.0;
/// The find in page field.
const FIND_FIELD_WIDTH: f32 = 220.0;

/// The address a tab shows for the URL the host gave it: blank for a new tab,
/// else a full URL. A web view refuses a bare host such as `example.com`, which
/// would leave the tab on the fallback, so it goes through the address bar's
/// rules.
fn page_address(url: &str) -> String {
    let url = url.trim();
    if url.is_empty() || url == "about:blank" {
        return String::new();
    }
    resolve_input(url, &[]).unwrap_or_else(|| url.to_string())
}

/// A toolbar row: [`Size::CONTROL`] tall, its controls on one centre line and
/// [`Space::BAR_GAP`] apart, like the buttons beside the URL field.
fn bar_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let size = egui::vec2(ui.available_width(), Size::CONTROL);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(size);
        ui.spacing_mut().item_spacing.x = Space::BAR_GAP;
        add(ui)
    })
    .inner
}

/// A single line field as tall as the buttons beside it (its text sits centred).
fn bar_field<'a>(text: &'a mut String, hint: &str) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .hint_text(hint)
        .margin(egui::Margin::symmetric(Space::MD as i8, 0))
        .min_size(egui::vec2(0.0, Size::CONTROL))
}

/// A short tab title for a page without one: its host, or the file name.
fn url_label(url: &str) -> String {
    if let Some(path) = file_path(url) {
        return std::path::Path::new(&path)
            .file_name()
            .map_or_else(|| url.to_string(), |n| n.to_string_lossy().into_owned());
    }
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().filter(|h| !h.is_empty()).unwrap_or(url).to_string()
}

/// Selects all of `text` in the text field `id`.
fn select_all(ctx: &egui::Context, id: egui::Id, text: &str) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        let all =
            egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()));
        state.cursor.set_char_range(Some(all));
        state.store(ctx, id);
    }
}

/// The icon in front of an address: a lock for https, a page for a file.
fn address_icon(url: &str) -> Icon {
    if url.is_empty() {
        Icon::Search
    } else if url.starts_with("https://") {
        Icon::Lock
    } else if url.starts_with("file:") {
        Icon::FileText
    } else {
        Icon::Globe
    }
}

/// An address as the resting bar shows it, in parts that are strong (the
/// host, a file's name) or quiet. https and a bare trailing slash drop out;
/// a file shows its path, from `~` when it lies in the home folder.
fn address_parts(url: &str) -> Vec<(String, bool)> {
    if let Some(path) = file_path(url) {
        let home = std::env::var("HOME").unwrap_or_default();
        let path = match path.strip_prefix(home.as_str()) {
            Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => format!("~{rest}"),
            _ => path,
        };
        let (dir, name) = path.rsplit_once('/').map_or(("", path.as_str()), |(d, n)| (d, n));
        let mut parts = Vec::new();
        if !dir.is_empty() || path.starts_with('/') {
            parts.push((format!("{dir}/"), false));
        }
        parts.push((name.to_string(), true));
        return parts;
    }
    let Some((scheme, rest)) = url.split_once("://") else { return vec![(url.to_string(), true)] };
    let split = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, tail) = rest.split_at(split);
    let mut parts = Vec::new();
    if scheme != "https" {
        parts.push((format!("{scheme}://"), false));
    }
    parts.push((host.to_string(), true));
    if !tail.is_empty() && tail != "/" {
        parts.push((tail.to_string(), false));
    }
    parts
}

/// A short accent bar that sweeps along the bottom of `rect` while a page loads.
fn loading_line(ui: &Ui, painter: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    let t = (ui.input(|i| i.time) * 0.8).fract() as f32;
    let inner = rect.shrink2(egui::vec2(Radius::CONTROL, 0.0));
    let span = inner.width() * 0.3;
    let left = (inner.left() - span + t * (inner.width() + span)).max(inner.left());
    let right = (left + span).min(inner.right());
    let y = rect.bottom() - 1.0;
    if right > left {
        painter.line_segment([egui::pos2(left, y), egui::pos2(right, y)], egui::Stroke::new(2.0, color));
    }
    ui.ctx().request_repaint();
}

#[cfg(test)]
mod label_tests {
    use super::{address_parts, page_address, url_label};

    fn owned(parts: &[(&str, bool)]) -> Vec<(String, bool)> {
        parts.iter().map(|(t, s)| ((*t).to_string(), *s)).collect()
    }

    #[test]
    fn resting_addresses_pick_out_the_host() {
        assert_eq!(address_parts("https://example.com/"), owned(&[("example.com", true)]));
        assert_eq!(address_parts("https://example.com/a?b"), owned(&[("example.com", true), ("/a?b", false)]));
        assert_eq!(address_parts("http://localhost:3000"), owned(&[("http://", false), ("localhost:3000", true)]));
        assert_eq!(address_parts("about:blank"), owned(&[("about:blank", true)]));
        assert_eq!(address_parts("file:///tmp/a%20b.html"), owned(&[("/tmp/", false), ("a b.html", true)]));
    }

    #[test]
    fn blank_and_bare_addresses_become_urls() {
        assert_eq!(page_address("about:blank"), "");
        assert_eq!(page_address("  "), "");
        assert_eq!(page_address("https://example.com/a"), "https://example.com/a");
        assert_eq!(page_address("example.com"), "https://example.com");
        assert_eq!(page_address("localhost:3000"), "http://localhost:3000");
    }

    #[test]
    fn labels_name_the_host() {
        assert_eq!(url_label("https://example.com/a?b"), "example.com");
        assert_eq!(url_label("http://localhost:3000"), "localhost:3000");
        assert_eq!(url_label("about:blank"), "about:blank");
    }
}
