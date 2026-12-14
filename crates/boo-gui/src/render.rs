//! Turns a row of terminal cells into draw runs: background spans, text runs and
//! underline/strikeout lines. Pure, so the painter only maps runs to shapes.

use boo_term::{CellView, Flags, Rgb};

use crate::palette::{cell_colors, Palette};

pub mod powerline;

/// A cell with its colors resolved and its attributes reduced to what is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyledCell {
    pub col: usize,
    pub c: char,
    /// Combining characters drawn over `c`.
    pub zerowidth: Vec<char>,
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Occupies two columns.
    pub wide: bool,
    /// Draws no glyph: the spacer after a wide character, or hidden text.
    pub blank: bool,
}

/// Resolves colors and flags; a selected cell swaps foreground and background.
pub fn style_cell(cell: &CellView, palette: &Palette) -> StyledCell {
    let (mut fg, mut bg) = cell_colors(cell.fg, cell.bg, cell.flags, palette);
    if cell.selected {
        std::mem::swap(&mut fg, &mut bg);
    }
    let flags = cell.flags;
    StyledCell {
        col: cell.col,
        c: cell.c,
        zerowidth: cell.zerowidth.clone(),
        fg,
        bg,
        bold: flags.contains(Flags::BOLD),
        italic: flags.contains(Flags::ITALIC),
        underline: flags.intersects(Flags::ALL_UNDERLINES),
        strike: flags.contains(Flags::STRIKEOUT),
        wide: flags.contains(Flags::WIDE_CHAR),
        blank: flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN),
    }
}

/// `width` columns starting at `col` share one color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub col: usize,
    pub width: usize,
    pub color: Rgb,
}

/// Background spans that differ from `default_bg`, adjacent equal colors merged.
pub fn background_spans(cells: &[StyledCell], default_bg: Rgb) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for cell in cells.iter().filter(|cell| cell.bg != default_bg) {
        match spans.last_mut() {
            Some(span) if span.color == cell.bg && span.col + span.width == cell.col => span.width += 1,
            _ => spans.push(Span { col: cell.col, width: 1, color: cell.bg }),
        }
    }
    spans
}

/// Lines under (or through) runs of cells, adjacent cells of one color merged.
pub fn line_spans(cells: &[StyledCell], pick: impl Fn(&StyledCell) -> bool) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for cell in cells.iter().filter(|cell| pick(cell)) {
        let width = if cell.wide { 2 } else { 1 };
        match spans.last_mut() {
            Some(span) if span.color == cell.fg && span.col + span.width == cell.col => span.width += width,
            _ => spans.push(Span { col: cell.col, width, color: cell.fg }),
        }
    }
    spans
}

/// Text drawn as one piece starting at column `col`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextRun {
    pub col: usize,
    pub text: String,
    pub fg: Rgb,
    pub bold: bool,
    pub italic: bool,
}

/// Printable ASCII has the monospace advance in every font, so it is safe to lay
/// out as one string; anything else is drawn cell by cell at its own column.
fn batchable(c: char) -> bool {
    c == ' ' || c.is_ascii_graphic()
}

/// Text runs of a row: same-styled ASCII merged, other glyphs (and cells with
/// combining marks) alone, blanks skipped.
pub fn text_runs(cells: &[StyledCell]) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = Vec::new();
    let mut open = false;
    for cell in cells {
        if cell.blank || powerline::is_sprite(cell.c) || (cell.c == ' ' && !open) {
            open = false;
            continue;
        }
        if batchable(cell.c) && cell.zerowidth.is_empty() {
            if let Some(run) = runs.last_mut().filter(|run| {
                open && run.fg == cell.fg
                    && run.bold == cell.bold
                    && run.italic == cell.italic
                    && run.col + run.text.len() == cell.col
            }) {
                run.text.push(cell.c);
                continue;
            }
            runs.push(TextRun {
                col: cell.col,
                text: cell.c.to_string(),
                fg: cell.fg,
                bold: cell.bold,
                italic: cell.italic,
            });
            open = true;
        } else {
            runs.push(TextRun {
                col: cell.col,
                text: std::iter::once(cell.c).chain(cell.zerowidth.iter().copied()).collect(),
                fg: cell.fg,
                bold: cell.bold,
                italic: cell.italic,
            });
            open = false;
        }
    }
    for run in &mut runs {
        let trimmed = run.text.trim_end_matches(' ').len();
        run.text.truncate(trimmed);
    }
    runs.retain(|run| !run.text.is_empty());
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_term::Color;

    fn rgb(v: u8) -> Rgb {
        Rgb { r: v, g: v, b: v }
    }

    fn cell(col: usize, c: char, fg: u8, bg: u8) -> StyledCell {
        StyledCell {
            col,
            c,
            zerowidth: Vec::new(),
            fg: rgb(fg),
            bg: rgb(bg),
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            wide: false,
            blank: false,
        }
    }

    fn row(text: &str) -> Vec<StyledCell> {
        text.chars().enumerate().map(|(col, c)| cell(col, c, 200, 0)).collect()
    }

    #[test]
    fn styles_flags() {
        let view = CellView {
            row: 0,
            col: 3,
            c: 'x',
            fg: Color::Indexed(1),
            bg: Color::Background,
            flags: Flags::BOLD | Flags::ITALIC | Flags::UNDERCURL | Flags::INVERSE,
            zerowidth: Vec::new(),
            selected: false,
        };
        let p = Palette::dark();
        let styled = style_cell(&view, &p);
        assert!(styled.bold && styled.italic && styled.underline && !styled.strike && !styled.blank);
        assert_eq!(styled.fg, p.background());
        assert_eq!(styled.bg, p.get(9));
        let spacer = CellView { flags: Flags::WIDE_CHAR_SPACER, ..view.clone() };
        assert!(style_cell(&spacer, &p).blank);
    }

    #[test]
    fn selection_swaps_colors() {
        let p = Palette::dark();
        let view = CellView {
            row: 0,
            col: 0,
            c: 'a',
            fg: Color::Foreground,
            bg: Color::Background,
            flags: Flags::empty(),
            zerowidth: Vec::new(),
            selected: false,
        };
        let plain = style_cell(&view, &p);
        let selected = style_cell(&CellView { selected: true, ..view }, &p);
        assert_eq!((selected.fg, selected.bg), (plain.bg, plain.fg));
    }

    #[test]
    fn combining_marks_ride_in_their_own_run() {
        let mut cells = row("cafe!");
        cells[3].zerowidth = vec!['\u{301}'];
        let runs = text_runs(&cells);
        let texts: Vec<_> = runs.iter().map(|r| (r.col, r.text.as_str())).collect();
        assert_eq!(texts, vec![(0, "caf"), (3, "e\u{301}"), (4, "!")]);
    }

    #[test]
    fn powerline_separators_leave_the_text_runs() {
        let runs = text_runs(&row("ab\u{E0B0}cd"));
        let texts: Vec<_> = runs.iter().map(|r| (r.col, r.text.as_str())).collect();
        assert_eq!(texts, vec![(0, "ab"), (3, "cd")]);
    }

    #[test]
    fn ascii_runs_merge_and_trim() {
        let runs = text_runs(&row("  ls -la   x "));
        let texts: Vec<_> = runs.iter().map(|r| (r.col, r.text.as_str())).collect();
        // Inner spaces stay in the run (one galley per word group); outer ones go.
        assert_eq!(texts, vec![(2, "ls -la   x")]);
    }

    #[test]
    fn style_change_and_wide_chars_split_runs() {
        let mut cells = row("ab界  cd");
        cells[1].fg = rgb(10);
        cells[2].wide = true;
        cells[3].blank = true; // spacer of 界
        cells[3].c = ' ';
        let runs = text_runs(&cells);
        let texts: Vec<_> = runs.iter().map(|r| (r.col, r.text.as_str())).collect();
        // "界" sits at col 2, its spacer at col 3; the row continues at col 4.
        assert_eq!(texts, vec![(0, "a"), (1, "b"), (2, "界"), (5, "cd")]);
    }

    #[test]
    fn backgrounds_merge_adjacent_equal_colors() {
        let mut cells = row("abcdef");
        cells[1].bg = rgb(50);
        cells[2].bg = rgb(50);
        cells[3].bg = rgb(60);
        cells[5].bg = rgb(50);
        assert_eq!(
            background_spans(&cells, rgb(0)),
            vec![
                Span { col: 1, width: 2, color: rgb(50) },
                Span { col: 3, width: 1, color: rgb(60) },
                Span { col: 5, width: 1, color: rgb(50) },
            ]
        );
    }

    #[test]
    fn underline_spans_cover_wide_cells() {
        let mut cells = row("ab界 c");
        for c in &mut cells[..3] {
            c.underline = true;
        }
        cells[2].wide = true;
        cells[3].blank = true;
        cells[4].underline = true;
        assert_eq!(line_spans(&cells, |c| c.underline), vec![Span { col: 0, width: 5, color: rgb(200) }]);
    }
}
