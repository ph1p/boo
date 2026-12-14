use super::*;

/// Paints `fill` behind the chars of `range` on the visible lines.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_range(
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
pub(super) struct LineLayout {
    pub(super) galley: Arc<Galley>,
    /// The display column of each char, plus one past the end.
    pub(super) columns: Vec<usize>,
}

impl LineLayout {
    /// The x of the start of char `col`.
    pub(super) fn x(&self, col: usize) -> f32 {
        let display = self.columns[col.min(self.columns.len() - 1)];
        self.galley.pos_from_cursor(CCursor::new(display)).min.x
    }

    /// The char column nearest to `x` (relative to the text start).
    pub(super) fn char_at(&self, x: f32) -> usize {
        let display: usize = self.galley.cursor_from_pos(Vec2::new(x.max(0.0), 0.0)).index.into();
        let index = self.columns.partition_point(|c| *c < display);
        match self.columns.get(index) {
            Some(c) if *c == display => index,
            _ => index.min(self.columns.len() - 1),
        }
    }
}

pub(super) fn layout_line(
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
pub(super) fn line_runs(text: &str, base: usize, spans: &[Span]) -> (Vec<(String, Kind)>, Vec<usize>) {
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

pub(super) struct Colors {
    pub(super) plain: Color32,
    pub(super) comment: Color32,
    pub(super) string: Color32,
    pub(super) escape: Color32,
    pub(super) number: Color32,
    pub(super) constant: Color32,
    pub(super) keyword: Color32,
    pub(super) function: Color32,
    pub(super) type_: Color32,
    pub(super) property: Color32,
    pub(super) attribute: Color32,
    pub(super) tag: Color32,
    pub(super) operator: Color32,
    pub(super) punctuation: Color32,
    pub(super) heading: Color32,
    pub(super) link: Color32,
    pub(super) raw: Color32,
    pub(super) gutter: Color32,
    pub(super) gutter_current: Color32,
    pub(super) current_line: Color32,
    pub(super) selection: Color32,
    pub(super) match_other: Color32,
    pub(super) match_current: Color32,
    pub(super) bracket: Color32,
}

/// The colour the editor paints `kind` in under `theme`.
pub fn syntax_color(theme: &Theme, kind: Kind) -> Color32 {
    Colors::new(theme).of(kind)
}

impl Colors {
    pub(super) fn new(theme: &Theme) -> Self {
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

    pub(super) fn of(&self, kind: Kind) -> Color32 {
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
