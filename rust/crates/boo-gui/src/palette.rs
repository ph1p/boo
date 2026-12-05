//! Terminal colors: a dark default palette laid out like alacritty's color table, and
//! the mapping from a cell's `Color` plus attribute flags to the RGB values drawn.

use boo_term::{Color, Flags, NamedColor, Rgb};

/// Entries in the color table: 256 indexed colors, then foreground, background,
/// cursor, the eight dim colors, bright foreground and dim foreground.
pub const COUNT: usize = 269;

const FOREGROUND: usize = NamedColor::Foreground as usize;
const BACKGROUND: usize = NamedColor::Background as usize;
const CURSOR: usize = NamedColor::Cursor as usize;
const DIM_BLACK: usize = NamedColor::DimBlack as usize;
const BRIGHT_FOREGROUND: usize = NamedColor::BrightForeground as usize;
const DIM_FOREGROUND: usize = NamedColor::DimForeground as usize;

const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}

/// The 16 ANSI colors of the default dark theme.
const ANSI: [Rgb; 16] = [
    rgb(0x1d, 0x1f, 0x21),
    rgb(0xcc, 0x66, 0x66),
    rgb(0xb5, 0xbd, 0x68),
    rgb(0xf0, 0xc6, 0x74),
    rgb(0x81, 0xa2, 0xbe),
    rgb(0xb2, 0x94, 0xbb),
    rgb(0x8a, 0xbe, 0xb7),
    rgb(0xc5, 0xc8, 0xc6),
    rgb(0x66, 0x66, 0x66),
    rgb(0xd5, 0x4e, 0x53),
    rgb(0xb9, 0xca, 0x4a),
    rgb(0xe7, 0xc5, 0x47),
    rgb(0x7a, 0xa6, 0xda),
    rgb(0xc3, 0x97, 0xd8),
    rgb(0x70, 0xc0, 0xb1),
    rgb(0xea, 0xea, 0xea),
];

/// xterm's 6x6x6 cube (16..=231) and gray ramp (232..=255); `None` below 16.
pub fn xterm_color(index: u8) -> Option<Rgb> {
    match index {
        0..=15 => None,
        16..=231 => {
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            let i = index - 16;
            Some(rgb(level(i / 36), level(i / 6 % 6), level(i % 6)))
        }
        232..=255 => {
            let v = 8 + (index - 232) * 10;
            Some(rgb(v, v, v))
        }
    }
}

/// Scales a color to two thirds, for faint (SGR 2) text.
pub fn dimmed(color: Rgb) -> Rgb {
    let scale = |v: u8| (v as u16 * 2 / 3) as u8;
    rgb(scale(color.r), scale(color.g), scale(color.b))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    colors: [Rgb; COUNT],
}

impl Default for Palette {
    fn default() -> Self {
        Self::dark()
    }
}

impl Palette {
    pub fn dark() -> Self {
        let mut colors = [rgb(0, 0, 0); COUNT];
        colors[..16].copy_from_slice(&ANSI);
        for index in 16..=255u8 {
            colors[index as usize] = xterm_color(index).unwrap_or_default();
        }
        colors[FOREGROUND] = rgb(0xd8, 0xd8, 0xd8);
        colors[BACKGROUND] = rgb(0x16, 0x17, 0x1a);
        colors[CURSOR] = rgb(0xd8, 0xd8, 0xd8);
        for i in 0..8 {
            colors[DIM_BLACK + i] = dimmed(ANSI[i]);
        }
        colors[BRIGHT_FOREGROUND] = rgb(0xff, 0xff, 0xff);
        colors[DIM_FOREGROUND] = dimmed(colors[FOREGROUND]);
        Palette { colors }
    }

    /// The color table of a Boo theme: its 16 ANSI colors, foreground,
    /// background and cursor; the dim entries are scaled from them. Bold
    /// text on the default foreground keeps the foreground, as Ghostty does.
    pub fn from_theme(theme: &boo_app::themes::TerminalTheme) -> Self {
        let to = |(r, g, b): boo_app::themes::Rgb| rgb(r, g, b);
        let ansi: [Rgb; 16] = std::array::from_fn(|i| to(theme.ansi[i]));
        let mut palette = Self::dark();
        palette.colors[..16].copy_from_slice(&ansi);
        palette.colors[FOREGROUND] = to(theme.foreground);
        palette.colors[BACKGROUND] = to(theme.background);
        palette.colors[CURSOR] = to(theme.cursor);
        for i in 0..8 {
            palette.colors[DIM_BLACK + i] = dimmed(ansi[i]);
        }
        palette.colors[BRIGHT_FOREGROUND] = to(theme.foreground);
        palette.colors[DIM_FOREGROUND] = dimmed(to(theme.foreground));
        palette
    }

    /// A copy with the entries set by the program (OSC 4/10/11/12) replaced.
    pub fn with_overrides(&self, entry: impl Fn(usize) -> Option<Rgb>) -> Palette {
        let mut palette = self.clone();
        for (index, color) in palette.colors.iter_mut().enumerate() {
            if let Some(over) = entry(index) {
                *color = over;
            }
        }
        palette
    }

    pub fn get(&self, index: usize) -> Rgb {
        self.colors.get(index).copied().unwrap_or(self.colors[FOREGROUND])
    }

    pub fn foreground(&self) -> Rgb {
        self.colors[FOREGROUND]
    }

    pub fn background(&self) -> Rgb {
        self.colors[BACKGROUND]
    }

    pub fn cursor(&self) -> Rgb {
        self.colors[CURSOR]
    }

    pub fn resolve(&self, color: Color) -> Rgb {
        match color {
            Color::Named(name) => self.get(name as usize),
            Color::Spec(rgb) => rgb,
            Color::Indexed(index) => self.get(index as usize),
        }
    }
}

/// Table index of a palette color (named or indexed), `None` for true color.
fn table_index(color: Color) -> Option<usize> {
    match color {
        Color::Named(name) => Some(name as usize),
        Color::Indexed(index) => Some(index as usize),
        Color::Spec(_) => None,
    }
}

/// Foreground and background to draw for a cell: bold brightens the eight basic
/// colors, faint uses the dim table (or scales true color), inverse swaps both.
pub fn cell_colors(fg: Color, bg: Color, flags: Flags, palette: &Palette) -> (Rgb, Rgb) {
    let bold = flags.contains(Flags::BOLD);
    let dim = flags.contains(Flags::DIM);
    let mut front = match table_index(fg) {
        Some(index) if dim && index < 8 => palette.get(DIM_BLACK + index),
        Some(FOREGROUND) if dim => palette.get(DIM_FOREGROUND),
        Some(index) if bold && index < 8 => palette.get(index + 8),
        Some(FOREGROUND) if bold => palette.get(BRIGHT_FOREGROUND),
        _ if dim => dimmed(palette.resolve(fg)),
        _ => palette.resolve(fg),
    };
    let mut back = palette.resolve(bg);
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut front, &mut back);
    }
    if flags.contains(Flags::HIDDEN) {
        front = back;
    }
    (front, back)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: NamedColor) -> Color {
        Color::Named(name)
    }

    #[test]
    fn xterm_cube_and_gray_ramp() {
        assert_eq!(xterm_color(15), None);
        assert_eq!(xterm_color(16), Some(rgb(0, 0, 0)));
        assert_eq!(xterm_color(196), Some(rgb(255, 0, 0)));
        assert_eq!(xterm_color(21), Some(rgb(0, 0, 255)));
        assert_eq!(xterm_color(110), Some(rgb(135, 175, 215)));
        assert_eq!(xterm_color(231), Some(rgb(255, 255, 255)));
        assert_eq!(xterm_color(232), Some(rgb(8, 8, 8)));
        assert_eq!(xterm_color(255), Some(rgb(238, 238, 238)));
    }

    #[test]
    fn resolve_named_indexed_and_spec() {
        let p = Palette::dark();
        assert_eq!(p.resolve(named(NamedColor::Red)), ANSI[1]);
        assert_eq!(p.resolve(Color::Indexed(9)), ANSI[9]);
        assert_eq!(p.resolve(Color::Indexed(196)), rgb(255, 0, 0));
        assert_eq!(p.resolve(Color::Spec(rgb(1, 2, 3))), rgb(1, 2, 3));
        assert_eq!(p.resolve(named(NamedColor::Background)), p.background());
        assert_eq!(p.resolve(named(NamedColor::Foreground)), p.foreground());
    }

    #[test]
    fn bold_brightens_basic_colors_only() {
        let p = Palette::dark();
        let bg = named(NamedColor::Background);
        assert_eq!(cell_colors(named(NamedColor::Green), bg, Flags::BOLD, &p).0, ANSI[10]);
        assert_eq!(cell_colors(Color::Indexed(2), bg, Flags::BOLD, &p).0, ANSI[10]);
        assert_eq!(cell_colors(named(NamedColor::Foreground), bg, Flags::BOLD, &p).0, rgb(255, 255, 255));
        assert_eq!(cell_colors(Color::Indexed(196), bg, Flags::BOLD, &p).0, rgb(255, 0, 0));
        assert_eq!(cell_colors(named(NamedColor::BrightRed), bg, Flags::BOLD, &p).0, ANSI[9]);
    }

    #[test]
    fn dim_and_inverse_and_hidden() {
        let p = Palette::dark();
        let fg = named(NamedColor::Foreground);
        let bg = named(NamedColor::Background);
        assert_eq!(cell_colors(named(NamedColor::Red), bg, Flags::DIM, &p).0, dimmed(ANSI[1]));
        assert_eq!(cell_colors(fg, bg, Flags::DIM, &p).0, dimmed(p.foreground()));
        assert_eq!(cell_colors(Color::Spec(rgb(30, 60, 90)), bg, Flags::DIM, &p).0, rgb(20, 40, 60));
        assert_eq!(cell_colors(fg, bg, Flags::INVERSE, &p), (p.background(), p.foreground()));
        let (front, back) = cell_colors(fg, bg, Flags::HIDDEN, &p);
        assert_eq!(front, back);
    }

    #[test]
    fn built_from_a_theme() {
        let theme = boo_app::themes::find("Catppuccin Latte");
        let p = Palette::from_theme(theme);
        let (r, g, b) = theme.background;
        assert_eq!(p.background(), rgb(r, g, b));
        let (r, g, b) = theme.ansi[9];
        assert_eq!(p.get(9), rgb(r, g, b));
        assert_eq!(p.get(DIM_BLACK + 1), dimmed(p.get(1)));
        assert_eq!(p.get(BRIGHT_FOREGROUND), p.foreground());
        assert_eq!(p.get(196), rgb(255, 0, 0), "the xterm cube stays");
    }

    #[test]
    fn overrides_replace_entries() {
        let p = Palette::dark().with_overrides(|i| (i == 1 || i == BACKGROUND).then_some(rgb(9, 9, 9)));
        assert_eq!(p.get(1), rgb(9, 9, 9));
        assert_eq!(p.background(), rgb(9, 9, 9));
        assert_eq!(p.get(2), ANSI[2]);
        assert_eq!(p.get(COUNT + 5), p.foreground());
    }
}
