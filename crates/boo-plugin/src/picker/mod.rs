//! The quick-open list every picker shares: the command palette, command
//! history, the workspace and file switcher.
//!
//! A [`Picker`] is a card near the top of the window: a large search field,
//! a list grouped into sections, and a footer with key hints. It filters
//! with [`crate::fuzzy`], highlights the matched characters, lists recent
//! items first, and draws only the rows in view.
//!
//! The owner keeps a `Picker`, hands it [`Item`]s with
//! [`Picker::set_items`], calls [`Picker::open`] when it opens and
//! [`Picker::show`] every frame while it is open, and acts on the
//! [`Event`] that comes back.
//!
//! Keys: Up/Down and Ctrl+P/N move (wrapping), Page Up/Down move a page,
//! Enter picks, Cmd+Enter (Ctrl+Enter off macOS) picks with the alternate
//! action, Tab asks for a preview, Esc closes. Hovering a row selects it once
//! the pointer moves; a click picks it.
//!
//! The filtering is pure ([`filter`], [`layout`]) and incremental: a query
//! that extends the last one only rescans the last one's hits.

mod draw;
mod matching;
pub mod walk;

#[cfg(test)]
mod tests;

use egui::emath::TSTransform;
use egui::epaint::text::LayoutJob;
use egui::{pos2, vec2, Align2, Color32, Id, Key, Modifiers, Rect, Sense, Stroke, Ui};

use crate::fuzzy::fuzzy_match;
use crate::style::{paint_icon, Icon, IconSize, Motion, Radius, Size, Space, Type};
use crate::theme::Theme;
use draw::{preview_box, separator};
use matching::is_blank;
pub use matching::{filter, narrows, score, Hit};

/// The card's width.
pub const WIDTH: f32 = 22.0 * Size::ROW;
/// The height of a list row.
pub const ROW_HEIGHT: f32 = Size::CONTROL_LG;
/// How opaque a greyed-out row draws.
const DISABLED_OPACITY: f32 = 0.4;
/// The height of a section header.
pub const HEADER_HEIGHT: f32 = Size::ROW;
/// Rows the list shows before it scrolls.
pub const VISIBLE_ROWS: f32 = 11.0;
/// The search field's height.
pub const SEARCH_HEIGHT: f32 = Size::TOOLBAR + Space::SM;
/// The footer's height.
pub const FOOTER_HEIGHT: f32 = Size::ROW + Space::XS;
/// The header of the recent items, which lead an empty query.
pub const RECENT: &str = "Recent";
/// How far below the top of the window the card sits.
pub const TOP: f32 = 2.0 * Size::TOOLBAR;
/// A title match beats an equal match that needed the subtitle.
const TITLE_BONUS: i32 = 12;
/// A keyword match ranks a little under an equal title match.
const KEYWORD_PENALTY: i32 = 6;
/// The scale the card opens from.
const OPEN_SCALE: f32 = 0.97;
/// The longest preview, in lines.
const PREVIEW_LINES: usize = 12;

/// One entry of a picker.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// A stable id the owner maps back to what it stands for.
    pub key: String,
    pub title: String,
    /// Dimmer text after the title (a folder, a menu, a cwd).
    pub subtitle: String,
    /// Right-aligned text before the keycaps (a time, a count).
    pub detail: String,
    pub icon: Option<Icon>,
    /// The icon's color; the secondary text color when `None`.
    pub tint: Option<Color32>,
    /// A color dot in the icon's place (a workspace color).
    pub dot: Option<Color32>,
    /// The detail's color, with a small dot before it (an agent state);
    /// the faint text color when `None`.
    pub detail_tint: Option<Color32>,
    /// Keycaps drawn at the right edge (`⌘`, `⇧`, `P`).
    pub keys: Vec<String>,
    /// The section it is listed under for an empty query.
    pub section: String,
    /// More text the query matches, never shown (a shortcut label, a path).
    pub keywords: String,
    /// The query may match the subtitle too (a file's folder).
    pub match_subtitle: bool,
    /// Its place among the recent items (0 = most recent): listed first
    /// under [`RECENT`] for an empty query, and ahead of equal matches.
    pub recent: Option<usize>,
    /// Added to its match score (an item from the current folder).
    pub boost: i32,
    /// Listed greyed out; Enter and clicks on it do nothing (a command that
    /// cannot run now).
    pub disabled: bool,
}

impl Item {
    pub fn new(key: impl Into<String>, title: impl Into<String>) -> Self {
        Self { key: key.into(), title: title.into(), ..Self::default() }
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn tint(mut self, tint: Color32) -> Self {
        self.tint = Some(tint);
        self
    }

    pub fn dot(mut self, color: Color32) -> Self {
        self.dot = Some(color);
        self
    }

    pub fn detail_tint(mut self, color: Color32) -> Self {
        self.detail_tint = Some(color);
        self
    }

    /// Keycaps from a shortcut label (`⇧⌘P` or `Ctrl+Shift+P`).
    pub fn shortcut(mut self, label: &str) -> Self {
        self.keys = keycaps(label);
        self
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = section.into();
        self
    }

    pub fn keywords(mut self, keywords: impl Into<String>) -> Self {
        self.keywords = keywords.into();
        self
    }

    pub fn match_subtitle(mut self) -> Self {
        self.match_subtitle = true;
        self
    }

    pub fn recent(mut self, rank: usize) -> Self {
        self.recent = Some(rank);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn boost(mut self, boost: i32) -> Self {
        self.boost = boost;
        self
    }
}

/// The keycaps of a shortcut label: one per glyph of a macOS label (`⇧⌘P`),
/// one per `+`-separated part otherwise (`Ctrl+Shift+P`).
pub fn keycaps(label: &str) -> Vec<String> {
    if label.is_empty() {
        return Vec::new();
    }
    if label.chars().count() > 1 && label.contains('+') && !label.ends_with("++") {
        return label.split('+').filter(|part| !part.is_empty()).map(str::to_string).collect();
    }
    if label.ends_with("++") {
        let mut caps: Vec<String> = label.trim_end_matches('+').split('+').map(str::to_string).collect();
        caps.push("+".into());
        return caps;
    }
    // macOS: modifier glyphs, then the key name (`F5`, `Tab`, `,`).
    let modifiers = ['\u{2303}', '\u{2325}', '\u{21E7}', '\u{2318}'];
    let mut caps: Vec<String> = Vec::new();
    let mut rest = label;
    while let Some(c) = rest.chars().next().filter(|c| modifiers.contains(c)) {
        caps.push(c.to_string());
        rest = &rest[c.len_utf8()..];
    }
    if !rest.is_empty() {
        caps.push(rest.to_string());
    }
    caps
}

/// The label of the alternate pick (`⌘↵`, `Ctrl+↵`).
pub fn alt_enter_label(mac: bool) -> String {
    if mac {
        "\u{2318}\u{21B5}".into()
    } else {
        "Ctrl+\u{21B5}".into()
    }
}

/// A line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Header(String),
    /// An index into the hits.
    Item(usize),
}

impl Row {
    pub fn height(&self) -> f32 {
        match self {
            Row::Header(_) => HEADER_HEIGHT,
            Row::Item(_) => ROW_HEIGHT,
        }
    }
}

/// The list's lines for `hits`: with `sections`, a header before each run
/// of hits from one section (recent items under [`RECENT`]); without, the
/// hits alone. Headers only show when there is more than one section.
pub fn layout(items: &[Item], hits: &[Hit], sections: bool) -> Vec<Row> {
    let name = |hit: &Hit| {
        let item = &items[hit.item];
        if item.recent.is_some() {
            RECENT
        } else {
            item.section.as_str()
        }
    };
    let mut rows = Vec::with_capacity(hits.len() + 4);
    let several = hits.first().is_some_and(|first| hits.iter().any(|hit| name(hit) != name(first)));
    let mut current: Option<&str> = None;
    for (i, hit) in hits.iter().enumerate() {
        let section = name(hit);
        if sections && current != Some(section) {
            if !section.is_empty() && (several || section == RECENT) {
                rows.push(Row::Header(section.to_string()));
            }
            current = Some(section);
        }
        rows.push(Row::Item(i));
    }
    rows
}

/// What happened in the picker this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Enter or a click on the item at this index of the items; `alt` with
    /// Cmd (Ctrl off macOS) held.
    Pick { item: usize, alt: bool },
    /// Tab on the item at this index: the owner may set a preview.
    Preview(usize),
    /// The selection moved to the item at this index.
    Select(usize),
    /// Esc, or a click outside the card.
    Close,
}

/// A key hint in the footer: its keycap and what it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    pub keys: String,
    pub label: String,
}

impl Hint {
    pub fn new(keys: impl Into<String>, label: impl Into<String>) -> Self {
        Self { keys: keys.into(), label: label.into() }
    }
}

/// A picker's state. See the module docs.
pub struct Picker {
    id: Id,
    items: Vec<Item>,
    query: String,
    /// The query `hits` were made for.
    filtered: Option<String>,
    hits: Vec<Hit>,
    rows: Vec<Row>,
    /// The top of each row, and the total height last.
    tops: Vec<f32>,
    /// An index into `hits`.
    selected: usize,
    /// Scroll the selection into view next frame.
    reveal: bool,
    focus: bool,
    /// When it opened (egui time), for the open animation.
    opened_at: Option<f64>,
    scroll: f32,
    /// The search field, to give its focus back on close.
    field: Option<Id>,
    /// The card's layer, to clear its open transform on close.
    layer: Option<egui::LayerId>,
    /// The search field shows (off for the Ctrl+Tab switcher).
    pub search: bool,
    pub placeholder: String,
    /// The text of an empty list (no items, or none match).
    pub empty: String,
    /// The list is still loading: the empty state says so.
    pub loading: bool,
    /// Left of the footer: a count, the folder searched.
    pub status: String,
    pub hints: Vec<Hint>,
    /// Text under the list (Tab's preview); `None` hides it.
    pub preview: Option<String>,
    pub width: f32,
}

impl Picker {
    /// A picker whose egui ids derive from `salt`.
    pub fn new(salt: &str) -> Self {
        Self {
            id: Id::unique(("boo.picker", salt)),
            items: Vec::new(),
            query: String::new(),
            filtered: None,
            hits: Vec::new(),
            rows: Vec::new(),
            tops: vec![0.0],
            selected: 0,
            reveal: true,
            focus: true,
            opened_at: None,
            scroll: 0.0,
            field: None,
            layer: None,
            search: true,
            placeholder: "Search\u{2026}".into(),
            empty: "No matches".into(),
            loading: false,
            status: String::new(),
            hints: Vec::new(),
            preview: None,
            width: WIDTH,
        }
    }

    /// Resets the query and selection and replays the open animation.
    pub fn open(&mut self) {
        self.query.clear();
        self.filtered = None;
        self.selected = 0;
        self.reveal = true;
        self.focus = true;
        self.opened_at = None;
        self.scroll = 0.0;
        self.preview = None;
    }

    /// Replaces the items, keeping the query and the selected item (by key)
    /// when it is still there.
    pub fn set_items(&mut self, items: Vec<Item>) {
        let key = self.selected_item().map(|item| item.key.clone());
        self.items = items;
        self.filtered = None;
        self.refilter();
        if let Some(key) = key {
            if let Some(at) = self.hits.iter().position(|hit| self.items[hit.item].key == key) {
                self.selected = at;
            }
        }
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.refilter();
    }

    /// The items listed now, in order, as indices into the items.
    pub fn listed(&self) -> Vec<usize> {
        self.hits.iter().map(|hit| hit.item).collect()
    }

    /// The selected place in the list.
    pub fn selection(&self) -> usize {
        self.selected
    }

    /// Selects the `index`th listed item (clamped).
    pub fn select(&mut self, index: usize) {
        self.selected = index.min(self.hits.len().saturating_sub(1));
        self.reveal = true;
    }

    /// The index into the items of the selected item.
    pub fn selected_index(&self) -> Option<usize> {
        self.hits.get(self.selected).map(|hit| hit.item)
    }

    pub fn selected_item(&self) -> Option<&Item> {
        self.selected_index().and_then(|i| self.items.get(i))
    }

    /// Moves the selection `delta` places; wraps at the ends with `wrap`,
    /// stops there without.
    pub fn move_by(&mut self, delta: isize, wrap: bool) {
        // No move: a reveal would pin the list where a wheel scrolled it.
        if delta == 0 {
            return;
        }
        let len = self.hits.len() as isize;
        if len == 0 {
            self.selected = 0;
            return;
        }
        let at = self.selected as isize + delta;
        self.selected = if wrap { at.rem_euclid(len) } else { at.clamp(0, len - 1) } as usize;
        self.reveal = true;
    }

    /// Filters again if the query changed since the last filter: only the
    /// last hits when the query narrows the last one.
    fn refilter(&mut self) {
        if self.filtered.as_deref() == Some(self.query.as_str()) {
            return;
        }
        let within: Option<Vec<usize>> = self
            .filtered
            .as_deref()
            .filter(|old| narrows(old, &self.query))
            .map(|_| self.hits.iter().map(|hit| hit.item).collect());
        self.hits = filter(&self.items, &self.query, within.as_deref());
        self.rows = layout(&self.items, &self.hits, is_blank(&self.query));
        self.tops = Vec::with_capacity(self.rows.len() + 1);
        let mut y = 0.0;
        for row in &self.rows {
            self.tops.push(y);
            y += row.height();
        }
        self.tops.push(y);
        self.filtered = Some(self.query.clone());
        self.selected = 0;
        self.reveal = true;
    }

    /// The row of the `hit`th hit.
    fn row_of(&self, hit: usize) -> Option<usize> {
        // Rows are hits in order with headers between: search from `hit`.
        (hit..self.rows.len()).find(|&r| self.rows[r] == Row::Item(hit))
    }

    /// The visible rows of the list, for a scroll offset and height.
    fn visible(&self, offset: f32, height: f32) -> std::ops::Range<usize> {
        let count = self.rows.len();
        let first = self.tops[..count].partition_point(|top| *top + ROW_HEIGHT <= offset).saturating_sub(1);
        let last = self.tops[..count].partition_point(|top| *top < offset + height);
        first.min(count)..last.min(count)
    }

    /// Reads the keys the picker owns (before the search field sees them).
    fn keys(&mut self, ui: &Ui) -> Option<Event> {
        let page = (VISIBLE_ROWS as isize - 1).max(1);
        let (down, up, page_down, page_up, alt, enter, tab, escape) = ui.input_mut(|i| {
            let down = i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown)
                + i.count_and_consume_key(Modifiers::CTRL, Key::N);
            let up = i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp)
                + i.count_and_consume_key(Modifiers::CTRL, Key::P);
            let page_down = i.count_and_consume_key(Modifiers::NONE, Key::PageDown);
            let page_up = i.count_and_consume_key(Modifiers::NONE, Key::PageUp);
            let alt = i.consume_key(Modifiers::COMMAND, Key::Enter)
                || i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Enter);
            let enter = i.consume_key(Modifiers::NONE, Key::Enter);
            let tab = i.consume_key(Modifiers::NONE, Key::Tab);
            let escape = i.consume_key(Modifiers::NONE, Key::Escape);
            (down, up, page_down, page_up, alt, enter, tab, escape)
        });
        let before = self.selected;
        self.move_by(down as isize - up as isize, true);
        self.move_by((page_down as isize - page_up as isize) * page, false);
        if escape {
            return Some(Event::Close);
        }
        let item = self.selected_index();
        match item {
            Some(item) if alt || enter => return Some(Event::Pick { item, alt }),
            Some(item) if tab => return Some(Event::Preview(item)),
            _ => {}
        }
        (self.selected != before).then_some(()).and(item).map(Event::Select)
    }

    /// Draws the picker over everything for one frame.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Event> {
        self.refilter();
        let theme = Theme::of(ctx);
        let now = ctx.input(|i| i.time);
        let start = *self.opened_at.get_or_insert(now);
        let slide = Motion::secs(ctx, Motion::SLIDE);
        let progress = if slide > 0.0 { (((now - start) as f32) / slide).clamp(0.0, 1.0) } else { 1.0 };
        if progress < 1.0 {
            ctx.request_repaint();
        }
        let eased = 1.0 - (1.0 - progress).powi(3);

        let frame = egui::Frame::new()
            .fill(theme.floating)
            .stroke(Stroke::new(1.0, theme.border))
            .corner_radius(Radius::corners(Radius::ISLAND))
            .shadow(egui::epaint::Shadow {
                offset: [0, Space::MD as i8],
                blur: (Space::XXL + Space::LG) as u8,
                spread: 0,
                color: Color32::from_black_alpha(if theme.dark { 110 } else { 45 }),
            });
        let scrim = {
            let bg = theme.background;
            Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), 64)
        };
        let area = egui::Modal::default_area(self.id).anchor(Align2::CENTER_TOP, [0.0, TOP]);
        // The palette sits at the top on its own frame, not a centered card.
        #[allow(clippy::disallowed_methods)]
        let response = egui::Modal::new(self.id).area(area).frame(frame).backdrop_color(scrim).show(ctx, |ui| {
            ui.set_width(self.width);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let mut event = self.keys(ui);
            if self.search {
                if let Some(e) = self.search_field(ui, &theme) {
                    event = event.or(Some(e));
                }
                separator(ui, &theme);
            }
            if let Some(e) = self.list(ui, &theme) {
                event = event.or(Some(e));
            }
            if let Some(preview) = &self.preview {
                separator(ui, &theme);
                preview_box(ui, &theme, preview);
            }
            if !self.hints.is_empty() || !self.status.is_empty() {
                separator(ui, &theme);
                self.footer(ui, &theme);
            }
            event
        });
        let mut event = response.inner;
        // Open: grow from a little smaller about the top center.
        let layer = response.response.layer_id;
        let scale = OPEN_SCALE + (1.0 - OPEN_SCALE) * eased;
        let anchor = response.response.rect.center_top().to_vec2();
        let transform = if progress < 1.0 {
            TSTransform::from_translation(anchor)
                * TSTransform::from_scaling(scale)
                * TSTransform::from_translation(-anchor)
        } else {
            TSTransform::IDENTITY
        };
        ctx.set_transform_layer(layer, transform);
        self.layer = Some(layer);
        if event.is_none() && response.backdrop_response.clicked() {
            event = Some(Event::Close);
        }
        // A greyed-out item cannot be picked: the picker stays open.
        if let Some(Event::Pick { item, .. }) = event {
            if self.items.get(item).is_some_and(|i| i.disabled) {
                event = None;
            }
        }
        if matches!(event, Some(Event::Close | Event::Pick { .. })) {
            self.closed(ctx);
        }
        event
    }

    /// Lets go of the keyboard so the terminal gets it back, and clears the
    /// open animation.
    pub fn closed(&mut self, ctx: &egui::Context) {
        if let Some(field) = self.field.take() {
            ctx.memory_mut(|m| m.surrender_focus(field));
        }
        if let Some(layer) = self.layer.take() {
            ctx.set_transform_layer(layer, TSTransform::IDENTITY);
        }
        self.opened_at = None;
    }
}
