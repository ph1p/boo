use super::*;

/// Paints `fill` behind the chars of `range` on the visible lines, row by row
/// when a line wraps.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_range(
    painter: &egui::Painter,
    doc: &Document,
    layouts: &[LineLayout],
    first: usize,
    range: Range<usize>,
    text_x: f32,
    line_top: impl Fn(usize) -> f32,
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
        if range.end < start || range.start > end {
            continue;
        }
        let a = range.start.max(start) - start;
        let b = range.end.min(end).saturating_sub(start).max(a);
        // A range that runs on past the line end covers its newline too.
        let past_end = range.end > end;
        if a == b && !past_end {
            continue;
        }
        let (pa, pb) = (layout.pos(a), layout.pos(b));
        let right = layout.galley.rect.width().max(pb.x);
        let top = line_top(line);
        let row = |y: f32, x0: f32, x1: f32| {
            let rect =
                Rect::from_min_max(Pos2::new(text_x + x0, top + y), Pos2::new(text_x + x1, top + y + row_height));
            painter.rect_filled(rect, 0.0, fill);
        };
        let end_x = pb.x + if past_end { char_width } else { 0.0 };
        if pa.y == pb.y {
            row(pa.y, pa.x, end_x);
            continue;
        }
        row(pa.y, pa.x, right);
        let mut y = pa.y + row_height;
        while y < pb.y - 0.5 {
            row(y, 0.0, right);
            y += row_height;
        }
        row(pb.y, 0.0, end_x);
    }
}

/// A laid-out line and how its chars map to galley chars (tabs are expanded,
/// wrap points add a newline).
pub(super) struct LineLayout {
    pub(super) galley: Arc<Galley>,
    /// The galley char index of each char, plus one past the end.
    pub(super) columns: Vec<usize>,
}

impl LineLayout {
    /// The top left of char `col`, relative to the line's top left.
    pub(super) fn pos(&self, col: usize) -> Pos2 {
        let display = self.columns[col.min(self.columns.len() - 1)];
        self.galley.pos_from_cursor(CCursor::new(display)).min
    }

    /// The char nearest to `p` (relative to the line's top left).
    pub(super) fn char_at(&self, p: Vec2) -> usize {
        let display: usize = self.galley.cursor_from_pos(Vec2::new(p.x.max(0.0), p.y.max(0.0))).index.into();
        let index = self.columns.partition_point(|c| *c < display);
        index.min(self.columns.len() - 1)
    }
}

/// How a line is laid out: tab width and the wrap column (`None`: no wrap).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shape {
    pub(super) tab: usize,
    pub(super) wrap: Option<usize>,
}

impl Default for Shape {
    fn default() -> Self {
        Self { tab: TAB_WIDTH, wrap: None }
    }
}

impl Shape {
    /// The cells char `ch` takes at row column `column`.
    fn width(self, ch: char, column: usize) -> usize {
        if ch == '\t' {
            self.tab - column % self.tab
        } else {
            1
        }
    }

    /// Whether a char of `width` cells starting at `column` goes on a new row.
    fn breaks(self, column: usize, width: usize) -> bool {
        self.wrap.is_some_and(|wrap| column > 0 && column + width > wrap)
    }

    /// How many rows a line takes; matches the newlines [`line_runs`] inserts.
    pub(super) fn rows(self, chars: impl Iterator<Item = char>) -> usize {
        if self.wrap.is_none() {
            return 1;
        }
        let mut rows = 1;
        let mut column = 0;
        for ch in chars.take(LINE_CLIP).filter(|c| *c != '\n' && *c != '\r') {
            let width = self.width(ch, column);
            if self.breaks(column, width) {
                rows += 1;
                column = 0;
            }
            column += self.width(ch, column);
        }
        rows
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout_line(
    ui: &Ui,
    doc: &Document,
    spans: &[Span],
    line: usize,
    font: &FontId,
    row_height: f32,
    colors: &Colors,
    shape: Shape,
) -> LineLayout {
    let start = doc.line_start(line);
    let text = doc.slice(start..doc.line_end(line));
    let base = doc.rope().char_to_byte(start);
    let (runs, columns) = line_runs(&text, base, spans, shape);
    let mut job = LayoutJob { keep_trailing_whitespace: true, ..Default::default() };
    job.wrap.max_width = f32::INFINITY;
    for (run, kind) in runs {
        job.append(
            &run,
            0.0,
            TextFormat {
                font_id: font.clone(),
                color: colors.of(kind),
                italics: colors.italic(kind),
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

/// Splits a line into same-coloured runs with tabs expanded to spaces and a
/// newline at each wrap point, and maps each char to its galley char index.
/// `base` is the line's byte offset in the text the spans were computed for.
pub(super) fn line_runs(text: &str, base: usize, spans: &[Span], shape: Shape) -> (Vec<(String, Kind)>, Vec<usize>) {
    let line_spans = highlight::spans_in(spans, base..base + text.len());
    let mut runs: Vec<(String, Kind)> = Vec::new();
    let mut columns = Vec::with_capacity(text.len() + 1);
    let mut display = 0;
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
        let width = shape.width(ch, column);
        let mut shown = String::new();
        if shape.breaks(column, width) {
            shown.push('\n');
            display += 1;
            column = 0;
        }
        let width = shape.width(ch, column);
        columns.push(display);
        if ch == '\t' {
            shown.extend(std::iter::repeat_n(' ', width));
        } else {
            shown.push(ch);
        }
        display += width;
        column += width;
        match runs.last_mut() {
            Some((run, k)) if *k == kind => run.push_str(&shown),
            _ => runs.push((shown, kind)),
        }
    }
    columns.push(display);
    (runs, columns)
}

/// Row starts of every line when lines wrap, for one text version and shape.
#[derive(Default)]
pub(super) struct RowMap {
    key: Option<(u64, Shape)>,
    /// The first row of each line, plus the total; empty without wrap.
    starts: Vec<usize>,
}

impl RowMap {
    pub(super) fn update(&mut self, doc: &Document, shape: Shape) {
        let key = Some((doc.version(), shape));
        if self.key == key {
            return;
        }
        self.key = key;
        self.starts.clear();
        if shape.wrap.is_some() {
            let mut row = 0;
            for line in doc.rope().lines() {
                self.starts.push(row);
                row += shape.rows(line.chars());
            }
            self.starts.push(row);
        }
    }

    /// The first row of `line`.
    pub(super) fn start(&self, line: usize) -> usize {
        self.starts.get(line).copied().unwrap_or(line)
    }

    /// How many rows `line` takes.
    pub(super) fn rows(&self, line: usize) -> usize {
        self.start(line + 1) - self.start(line)
    }

    pub(super) fn total(&self, lines: usize) -> usize {
        self.starts.last().copied().unwrap_or(lines)
    }

    /// The line that `row` belongs to.
    pub(super) fn line_at(&self, row: usize, lines: usize) -> usize {
        if self.starts.is_empty() {
            return row.min(lines - 1);
        }
        self.starts.partition_point(|s| *s <= row).saturating_sub(1).min(lines - 1)
    }
}

pub(super) struct Colors {
    pub(super) plain: Color32,
    pub(super) comment: Color32,
    pub(super) string: Color32,
    pub(super) escape: Color32,
    pub(super) number: Color32,
    pub(super) keyword: Color32,
    pub(super) function: Color32,
    pub(super) macro_: Color32,
    pub(super) type_: Color32,
    pub(super) builtin: Color32,
    pub(super) property: Color32,
    pub(super) label: Color32,
    pub(super) attribute: Color32,
    pub(super) tag: Color32,
    pub(super) operator: Color32,
    pub(super) punctuation: Color32,
    pub(super) heading: Color32,
    pub(super) link: Color32,
    pub(super) brackets: Option<[Color32; highlight::BRACKET_DEPTHS as usize]>,
    pub(super) gutter: Color32,
    pub(super) gutter_current: Color32,
    pub(super) current_line: Color32,
    pub(super) selection: Color32,
    pub(super) match_other: Color32,
    pub(super) match_current: Color32,
    pub(super) bracket: Color32,
    pub(super) scope: Color32,
    pub(super) whitespace: Color32,
    pub(super) ruler: Color32,
}

/// The colour the editor paints `kind` in under `theme`.
pub fn syntax_color(theme: &Theme, kind: Kind) -> Color32 {
    Colors::new(theme).of(kind)
}

/// A mix of two colours, `t` of the way from `a` to `b`.
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()))
}

impl Colors {
    pub(super) fn new(theme: &Theme) -> Self {
        Self {
            plain: theme.foreground,
            comment: theme.muted,
            string: theme.green,
            escape: theme.ansi[14],
            number: mix(theme.red, theme.yellow, 0.5),
            keyword: theme.ansi[5],
            function: theme.blue,
            macro_: theme.ansi[14],
            type_: theme.ansi[3],
            builtin: theme.ansi[6],
            property: mix(theme.red, theme.foreground, 0.35),
            label: theme.ansi[13],
            attribute: theme.ansi[11],
            tag: theme.red,
            operator: theme.foreground.gamma_multiply(0.75),
            punctuation: theme.foreground.gamma_multiply(0.6),
            heading: theme.yellow,
            link: theme.accent,
            brackets: Some([theme.yellow, theme.ansi[5], theme.blue]),
            gutter: theme.muted.gamma_multiply(0.7),
            gutter_current: theme.foreground,
            current_line: theme.highlight.gamma_multiply(0.7),
            selection: theme.selection,
            match_other: theme.yellow.gamma_multiply(0.22),
            match_current: theme.yellow.gamma_multiply(0.55),
            bracket: theme.accent,
            scope: theme.accent.gamma_multiply(0.08),
            whitespace: theme.muted.gamma_multiply(0.55),
            ruler: theme.separator,
        }
    }

    /// Brackets coloured by depth, or as plain punctuation.
    pub(super) fn bracket_pairs(mut self, on: bool) -> Self {
        if !on {
            self.brackets = None;
        }
        self
    }

    pub(super) fn of(&self, kind: Kind) -> Color32 {
        match kind {
            Kind::Plain | Kind::Parameter => self.plain,
            Kind::Comment => self.comment,
            Kind::String | Kind::Raw => self.string,
            Kind::Escape => self.escape,
            Kind::Number | Kind::Constant => self.number,
            Kind::Keyword => self.keyword,
            Kind::Function => self.function,
            Kind::Macro => self.macro_,
            Kind::Type => self.type_,
            Kind::Builtin => self.builtin,
            Kind::Property => self.property,
            Kind::Label => self.label,
            Kind::Attribute => self.attribute,
            Kind::Tag => self.tag,
            Kind::Operator => self.operator,
            Kind::Punctuation => self.punctuation,
            Kind::Heading => self.heading,
            Kind::Link => self.link,
            Kind::Bracket(depth) => self.brackets.map_or(self.punctuation, |b| b[depth as usize % b.len()]),
        }
    }

    pub(super) fn italic(&self, kind: Kind) -> bool {
        matches!(kind, Kind::Comment | Kind::Parameter)
    }
}
