//! Find in the preview: the matches in the shown text, their marks, and the
//! find bar.

use std::ops::Range;

use boo_plugin::egui::text::{ByteIndex, LayoutJob, LayoutSection};
use boo_plugin::egui::{self, Align, Color32, Key, Layout, Ui, UiBuilder};
use boo_plugin::style::{field_box, select_all, Button, ButtonSize, Icon, Size, Space, Type};
use boo_plugin::ui::{self as kit, Edge};
use boo_plugin::Theme;
use boo_plugin_viewer_editor::find_all;

use crate::model::{runs, Block};

/// The widest the field gets; narrower panes fill the bar with it.
const FIELD_WIDTH: f32 = 420.0;
/// The room the match count has inside the field, on its right.
const COUNT_WIDTH: f32 = 84.0;

/// Where a text run is: its block, and its index in that block's [`runs`].
pub type RunAt = (usize, usize);

/// A match: the text run it is in and its bytes there.
#[derive(Debug, PartialEq)]
struct Match {
    at: RunAt,
    range: Range<usize>,
}

#[derive(Default)]
pub struct Find {
    pub open: bool,
    /// Put the keyboard in the field on the next frame.
    focus: bool,
    query: String,
    /// In document order.
    matches: Vec<Match>,
    current: usize,
    /// The query or the text changed since `matches` were found.
    stale: bool,
    /// Scroll to the current match on this frame.
    pub reveal: bool,
}

impl Find {
    pub fn open(&mut self) {
        self.open = true;
        self.focus = true;
    }

    /// The document changed: look for the matches again.
    pub fn invalidate(&mut self) {
        self.stale = true;
    }

    /// Finds the matches again when the query or the text changed. The current
    /// match stays put, or moves on to the next one after it.
    fn refresh(&mut self, blocks: &[Block]) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        let was = self.matches.get(self.current).map(|m| (m.at, m.range.start));
        self.matches.clear();
        for (index, block) in blocks.iter().enumerate() {
            for (part, text) in runs(block).iter().enumerate() {
                let found = find_all(text, &self.query).into_iter();
                self.matches.extend(found.map(|range| Match { at: (index, part), range }));
            }
        }
        let next = was.map_or(0, |was| self.matches.partition_point(|m| (m.at, m.range.start) < was));
        self.current = if next < self.matches.len() { next } else { 0 };
    }

    /// Goes to the next or previous match, wrapping around.
    fn step(&mut self, forward: bool) {
        let count = self.matches.len();
        if count > 0 {
            self.current = (self.current + if forward { 1 } else { count - 1 }) % count;
            self.reveal = true;
        }
    }

    /// The text run at `at` has a match.
    pub fn hits(&self, at: RunAt) -> bool {
        self.matches.get(self.matches.partition_point(|m| m.at < at)).is_some_and(|m| m.at == at)
    }

    /// Marks the matches of the text run at `at` in `job`, which holds that
    /// run's text from byte `base` on. Returns the char to scroll to, when the
    /// current match starts in `job` and is to be revealed.
    pub fn mark(&self, job: &mut LayoutJob, at: RunAt, base: usize, theme: &Theme) -> Option<usize> {
        let end = base + job.text.len();
        let first = self.matches.partition_point(|m| (m.at, m.range.end) <= (at, base));
        let mut target = None;
        let mut marks = Vec::new();
        let inside = |m: &Match| m.at == at && m.range.start < end;
        for (index, found) in self.matches.iter().enumerate().skip(first).take_while(|(_, m)| inside(m)) {
            let range = found.range.start.max(base) - base..found.range.end.min(end) - base;
            let current = index == self.current;
            if current && self.reveal && found.range.start >= base {
                target = Some(job.text[..range.start].chars().count());
            }
            marks.push((range, theme.yellow.gamma_multiply(if current { 0.55 } else { 0.22 })));
        }
        if !marks.is_empty() {
            fill(job, &marks);
        }
        target
    }

    /// The bar over the preview: the field with the match count in it, and
    /// the buttons right beside it.
    pub fn bar(&mut self, ui: &mut Ui, theme: &Theme, blocks: &[Block]) {
        let mut step = None;
        let mut close = false;
        kit::bar(ui, theme, Edge::Top, |ui| {
            let id = ui.make_persistent_id("boo-markdown-find");
            let miss = !self.query.is_empty() && self.matches.is_empty();
            let edit = egui::TextEdit::singleline(&mut self.query)
                .id(id)
                .hint_text(Type::Control.rich("Find").color(theme.text_tertiary))
                .text_color_opt(miss.then_some(theme.red));
            let buttons = 3.0 * (Size::CONTROL_SM + ui.spacing().item_spacing.x) + Space::XS;
            let width = (ui.available_width() - buttons).clamp(0.0, FIELD_WIDTH);
            let (field, strip) = field_box(ui, width, Some(Icon::Search), COUNT_WIDTH, edit);
            if std::mem::take(&mut self.focus) {
                field.request_focus();
                // Typing replaces the last query.
                select_all(ui.ctx(), id, &self.query);
            }
            if field.changed() {
                self.stale = true;
                self.reveal = true;
            }
            self.refresh(blocks);
            let (enter, shift, escape) =
                ui.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift, i.key_pressed(Key::Escape)));
            if field.lost_focus() && enter {
                step = Some(!shift);
                field.request_focus();
            }
            close = escape && (field.has_focus() || field.lost_focus());

            let count = self.matches.len();
            if !self.query.is_empty() {
                let (label, color) = match count {
                    0 => ("No results".into(), theme.red),
                    _ => (format!("{} of {count}", self.current + 1), theme.text_secondary),
                };
                let layout = Layout::right_to_left(Align::Center);
                // A child of its own: the buttons keep their place.
                let mut ui = ui.new_child(UiBuilder::new().max_rect(strip).layout(layout));
                ui.add_space(Space::XS);
                ui.add(egui::Label::new(Type::Caption.rich(label).color(color)).selectable(false).truncate());
            }

            ui.add_space(Space::XS);
            let button = |ui: &mut Ui, icon, enabled, tip| {
                ui.add(Button::icon_only(icon).size(ButtonSize::Sm).enabled(enabled).tooltip(tip)).clicked()
            };
            if button(ui, Icon::ArrowUp, count > 0, "Previous match (Shift+Return)") {
                step = Some(false);
            }
            if button(ui, Icon::ArrowDown, count > 0, "Next match (Return)") {
                step = Some(true);
            }
            close |= button(ui, Icon::X, true, "Close (Escape)");
        });
        if let Some(forward) = step {
            self.step(forward);
        }
        if close {
            self.open = false;
        }
    }
}

/// Puts the colors of `marks` behind their bytes of `job`, splitting its
/// sections there. Both are in text order, so one pass does it: a long code
/// block has thousands of sections, and may have as many matches.
fn fill(job: &mut LayoutJob, marks: &[(Range<usize>, Color32)]) {
    let mut sections = Vec::with_capacity(job.sections.len() + 2 * marks.len());
    let mut marks = marks.iter().peekable();
    for section in job.sections.drain(..) {
        let (start, end) = (section.byte_range.start.0, section.byte_range.end.0);
        let mut push = |part: Range<usize>, color: Option<Color32>| {
            if part.is_empty() {
                return;
            }
            let mut piece = LayoutSection {
                byte_range: ByteIndex(part.start)..ByteIndex(part.end),
                leading_space: if part.start == start { section.leading_space } else { 0.0 },
                ..section.clone()
            };
            if let Some(color) = color {
                piece.format.background = color;
            }
            sections.push(piece);
        };
        let mut at = start;
        while let Some((range, color)) = marks.peek().filter(|(range, _)| range.start < end) {
            let (from, to) = (range.start.max(at), range.end.min(end));
            push(at..from, None);
            push(from..to, Some(*color));
            at = to;
            if range.end > end {
                // It goes on in the next section.
                break;
            }
            marks.next();
        }
        push(at..end, None);
    }
    job.sections = sections;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse;

    fn find(query: &str, blocks: &[Block]) -> Find {
        let mut find = Find { query: query.into(), stale: true, reveal: true, ..Find::default() };
        find.refresh(blocks);
        find
    }

    fn at(find: &Find) -> Vec<(RunAt, Range<usize>)> {
        find.matches.iter().map(|m| (m.at, m.range.clone())).collect()
    }

    #[test]
    fn finds_shown_text_across_styles_tables_and_code() {
        let blocks = parse(
            "# Foo\n\na f**o**o [b](foo)\n\n---\n\n| foo | x |\n|---|---|\n| y | Foo |\n\n```rust\nlet foo = 1;\n```\n",
        );
        // The link target is not shown, so it is not a match.
        assert_eq!(
            at(&find("foo", &blocks)),
            [((0, 0), 0..3), ((1, 0), 2..5), ((3, 0), 0..3), ((3, 3), 0..3), ((4, 0), 4..7)]
        );
        assert!(find("", &blocks).matches.is_empty());
    }

    #[test]
    fn steps_wrap_and_a_changed_text_keeps_the_place() {
        let mut f = find("a", &parse("a\n\na\n\na\n"));
        f.step(false);
        assert_eq!((f.current, f.reveal), (2, true));
        f.step(true);
        f.step(true);
        assert_eq!(f.current, 1);
        f.invalidate();
        f.refresh(&parse("b\n\nb\n\na\n"));
        assert_eq!((f.current, f.matches.len()), (0, 1));
        f.invalidate();
        f.refresh(&parse("b\n"));
        f.step(true);
        assert_eq!((f.current, f.matches.len()), (0, 0));
    }

    #[test]
    fn marks_split_sections_and_report_the_current_match() {
        let f = find("foo", &parse("é f**oo** foo\n"));
        let theme = Theme::default();
        let marked = |text: &str, base: usize| {
            let mut job = LayoutJob::simple_singleline(text.into(), egui::FontId::default(), theme.foreground);
            let target = f.mark(&mut job, (0, 0), base, &theme);
            let parts: Vec<(usize, usize, bool)> = job
                .sections
                .iter()
                .map(|s| (s.byte_range.start.0, s.byte_range.end.0, s.format.background != egui::Color32::TRANSPARENT))
                .collect();
            (target, parts)
        };
        assert_eq!(marked("é f", 0), (Some(2), vec![(0, 3, false), (3, 4, true)]));
        assert_eq!(marked("oo", 4), (None, vec![(0, 2, true)]));
        assert_eq!(marked(" foo", 6), (None, vec![(0, 1, false), (1, 4, true)]));
        assert_eq!(marked("é foo foo", 0).1.len(), 4);
    }
}
