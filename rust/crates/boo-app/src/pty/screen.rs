use boo_term::{CellView, Color, Flags, NamedColor};

/// The visible screen as VT text: rows joined by CR LF, an SGR sequence
/// wherever the colors or styles change, trailing blanks and blank rows
/// dropped, and a reset at the end.
pub fn styled_screen(cells: impl Iterator<Item = CellView>) -> String {
    let mut rows: Vec<Vec<CellView>> = Vec::new();
    for cell in cells {
        if cell.row >= rows.len() {
            rows.resize_with(cell.row + 1, Vec::new);
        }
        rows[cell.row].push(cell);
    }
    let blank = |cell: &CellView| cell.c == ' ' && sgr(cell) == sgr_default();
    for row in &mut rows {
        while row.last().is_some_and(blank) {
            row.pop();
        }
    }
    while rows.last().is_some_and(Vec::is_empty) {
        rows.pop();
    }
    let mut out = String::new();
    let mut current = sgr_default();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push_str("\r\n");
        }
        for cell in row {
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let style = sgr(cell);
            if style != current {
                out.push_str(&format!("\x1b[{style}m"));
                current = style;
            }
            out.push(cell.c);
            out.extend(&cell.zerowidth);
        }
    }
    out.push_str("\x1b[0m");
    out
}

fn sgr_default() -> String {
    "0".to_string()
}

/// The SGR parameters that draw `cell`, from a reset.
fn sgr(cell: &CellView) -> String {
    let mut parts = vec!["0".to_string()];
    for (flag, code) in [
        (Flags::BOLD, "1"),
        (Flags::DIM, "2"),
        (Flags::ITALIC, "3"),
        (Flags::UNDERLINE, "4"),
        (Flags::INVERSE, "7"),
        (Flags::HIDDEN, "8"),
        (Flags::STRIKEOUT, "9"),
    ] {
        if cell.flags.contains(flag) {
            parts.push(code.to_string());
        }
    }
    parts.extend(sgr_color(cell.fg, 30));
    parts.extend(sgr_color(cell.bg, 40));
    parts.join(";")
}

/// `base` 30 sets the foreground, 40 the background; default colors set nothing.
fn sgr_color(color: Color, base: u16) -> Option<String> {
    match color {
        Color::Named(named) => {
            let index = named as usize;
            match index {
                0..=7 => Some((base + index as u16).to_string()),
                8..=15 => Some((base + 60 + index as u16 - 8).to_string()),
                _ => dim_base(named).map(|index| (base + index).to_string()),
            }
        }
        Color::Indexed(index) => Some(format!("{};5;{index}", base + 8)),
        Color::Spec(rgb) => Some(format!("{};2;{};{};{}", base + 8, rgb.r, rgb.g, rgb.b)),
    }
}

/// The normal color a dim named color darkens.
fn dim_base(named: NamedColor) -> Option<u16> {
    let index = match named {
        NamedColor::DimBlack => 0,
        NamedColor::DimRed => 1,
        NamedColor::DimGreen => 2,
        NamedColor::DimYellow => 3,
        NamedColor::DimBlue => 4,
        NamedColor::DimMagenta => 5,
        NamedColor::DimCyan => 6,
        NamedColor::DimWhite => 7,
        _ => return None,
    };
    Some(index)
}
