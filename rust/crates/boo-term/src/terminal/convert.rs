//! `alacritty_terminal` types to Boo's own (see [`crate::style`]).

use alacritty_terminal::index;
use alacritty_terminal::term::cell::Flags as GridFlags;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{self, NamedColor};

use crate::style::{Color, CursorShape, CursorStyle, Flags, Modes, Rgb, Side};

pub(super) fn rgb(c: ansi::Rgb) -> Rgb {
    Rgb { r: c.r, g: c.g, b: c.b }
}

pub(super) fn color(c: ansi::Color) -> Color {
    match c {
        ansi::Color::Spec(c) => Color::Rgb(rgb(c)),
        ansi::Color::Indexed(i) => Color::Indexed(i),
        ansi::Color::Named(name) => match name {
            NamedColor::Background => Color::Background,
            // The basic and bright colors are palette entries 0-15.
            n if (n as usize) < 16 => Color::Indexed(n as u8),
            // Dim names come with the DIM flag already; drawing dims them.
            n if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&(n as usize)) => {
                Color::Indexed((n as usize - NamedColor::DimBlack as usize) as u8)
            }
            _ => Color::Foreground,
        },
    }
}

pub(super) fn flags(f: GridFlags) -> Flags {
    const MAP: [(GridFlags, Flags); 14] = [
        (GridFlags::BOLD, Flags::BOLD),
        (GridFlags::DIM, Flags::DIM),
        (GridFlags::ITALIC, Flags::ITALIC),
        (GridFlags::UNDERLINE, Flags::UNDERLINE),
        (GridFlags::DOUBLE_UNDERLINE, Flags::DOUBLE_UNDERLINE),
        (GridFlags::UNDERCURL, Flags::UNDERCURL),
        (GridFlags::DOTTED_UNDERLINE, Flags::DOTTED_UNDERLINE),
        (GridFlags::DASHED_UNDERLINE, Flags::DASHED_UNDERLINE),
        (GridFlags::INVERSE, Flags::INVERSE),
        (GridFlags::HIDDEN, Flags::HIDDEN),
        (GridFlags::STRIKEOUT, Flags::STRIKEOUT),
        (GridFlags::WIDE_CHAR, Flags::WIDE_CHAR),
        (GridFlags::WIDE_CHAR_SPACER, Flags::WIDE_CHAR_SPACER),
        (GridFlags::LEADING_WIDE_CHAR_SPACER, Flags::LEADING_WIDE_CHAR_SPACER),
    ];
    let mut out = Flags::empty();
    for (from, to) in MAP {
        out.set(to, f.contains(from));
    }
    out
}

pub(super) fn side(side: Side) -> index::Side {
    match side {
        Side::Left => index::Side::Left,
        Side::Right => index::Side::Right,
    }
}

pub(super) fn modes(mode: TermMode) -> Modes {
    Modes {
        show_cursor: mode.contains(TermMode::SHOW_CURSOR),
        app_cursor: mode.contains(TermMode::APP_CURSOR),
        alt_screen: mode.contains(TermMode::ALT_SCREEN),
        alternate_scroll: mode.contains(TermMode::ALTERNATE_SCROLL),
        bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
        mouse_click: mode.contains(TermMode::MOUSE_REPORT_CLICK),
        mouse_drag: mode.contains(TermMode::MOUSE_DRAG),
        mouse_motion: mode.contains(TermMode::MOUSE_MOTION),
        sgr_mouse: mode.contains(TermMode::SGR_MOUSE),
        utf8_mouse: mode.contains(TermMode::UTF8_MOUSE),
    }
}

pub(super) fn cursor_style(style: ansi::CursorStyle) -> Option<CursorStyle> {
    if style == ansi::CursorStyle::default() {
        return None;
    }
    let shape = match style.shape {
        ansi::CursorShape::Block => CursorShape::Block,
        ansi::CursorShape::Beam => CursorShape::Beam,
        ansi::CursorShape::Underline => CursorShape::Underline,
        ansi::CursorShape::HollowBlock => CursorShape::HollowBlock,
        ansi::CursorShape::Hidden => CursorShape::Hidden,
    };
    Some(CursorStyle { shape, blinking: style.blinking })
}
