//! What a frontend reads from a [`crate::Terminal`] to draw it: cell colors
//! and attributes, terminal modes and the cursor style. These types belong
//! to Boo, not to the emulator behind the terminal, so the emulator can
//! change without touching the frontends.

use std::ops::{BitAnd, BitOr, BitOrAssign};

/// A 24-bit color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// A cell's foreground or background as the program set it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    /// The default foreground.
    Foreground,
    /// The default background.
    Background,
    /// An entry of the 256-color palette: 0-7 the basic colors, 8-15 their
    /// bright forms, 16-255 xterm's cube and gray ramp.
    Indexed(u8),
    /// True color (SGR 38;2 / 48;2).
    Rgb(Rgb),
}

/// Color table slots past the 256 palette entries, as OSC 10/11/12 set them
/// (see [`crate::Terminal::color_override`]).
pub mod slot {
    pub const FOREGROUND: usize = 256;
    pub const BACKGROUND: usize = 257;
    pub const CURSOR: usize = 258;
}

/// A cell's attributes.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Flags(u16);

impl Flags {
    pub const BOLD: Flags = Flags(1);
    pub const DIM: Flags = Flags(1 << 1);
    pub const ITALIC: Flags = Flags(1 << 2);
    pub const UNDERLINE: Flags = Flags(1 << 3);
    pub const DOUBLE_UNDERLINE: Flags = Flags(1 << 4);
    pub const UNDERCURL: Flags = Flags(1 << 5);
    pub const DOTTED_UNDERLINE: Flags = Flags(1 << 6);
    pub const DASHED_UNDERLINE: Flags = Flags(1 << 7);
    pub const INVERSE: Flags = Flags(1 << 8);
    pub const HIDDEN: Flags = Flags(1 << 9);
    pub const STRIKEOUT: Flags = Flags(1 << 10);
    /// The first cell of a two-column character.
    pub const WIDE_CHAR: Flags = Flags(1 << 11);
    /// The second cell of a two-column character; draws nothing.
    pub const WIDE_CHAR_SPACER: Flags = Flags(1 << 12);
    /// The last column, left empty because a wide character wrapped to the
    /// next row; draws nothing.
    pub const LEADING_WIDE_CHAR_SPACER: Flags = Flags(1 << 13);
    pub const ALL_UNDERLINES: Flags = Flags(
        Self::UNDERLINE.0
            | Self::DOUBLE_UNDERLINE.0
            | Self::UNDERCURL.0
            | Self::DOTTED_UNDERLINE.0
            | Self::DASHED_UNDERLINE.0,
    );

    pub const fn empty() -> Flags {
        Flags(0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Every flag of `other` is set.
    pub const fn contains(self, other: Flags) -> bool {
        self.0 & other.0 == other.0
    }

    /// Any flag of `other` is set.
    pub const fn intersects(self, other: Flags) -> bool {
        self.0 & other.0 != 0
    }

    pub fn insert(&mut self, other: Flags) {
        self.0 |= other.0;
    }

    pub fn remove(&mut self, other: Flags) {
        self.0 &= !other.0;
    }

    pub fn set(&mut self, other: Flags, on: bool) {
        if on {
            self.insert(other);
        } else {
            self.remove(other);
        }
    }
}

impl BitOr for Flags {
    type Output = Flags;
    fn bitor(self, other: Flags) -> Flags {
        Flags(self.0 | other.0)
    }
}

impl BitOrAssign for Flags {
    fn bitor_assign(&mut self, other: Flags) {
        self.0 |= other.0;
    }
}

impl BitAnd for Flags {
    type Output = Flags;
    fn bitand(self, other: Flags) -> Flags {
        Flags(self.0 & other.0)
    }
}

impl std::fmt::Debug for Flags {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const NAMES: [&str; 14] = [
            "BOLD",
            "DIM",
            "ITALIC",
            "UNDERLINE",
            "DOUBLE_UNDERLINE",
            "UNDERCURL",
            "DOTTED_UNDERLINE",
            "DASHED_UNDERLINE",
            "INVERSE",
            "HIDDEN",
            "STRIKEOUT",
            "WIDE_CHAR",
            "WIDE_CHAR_SPACER",
            "LEADING_WIDE_CHAR_SPACER",
        ];
        let set: Vec<&str> =
            NAMES.iter().enumerate().filter(|(i, _)| self.0 & (1 << i) != 0).map(|(_, n)| *n).collect();
        write!(f, "Flags({})", set.join(" | "))
    }
}

/// Which half of a cell a pointer is over; selections include a cell only
/// when they cover the right side of their start and the left of their end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// The terminal modes a frontend acts on (DEC private modes and friends).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Modes {
    /// DECTCEM: the cursor is drawn.
    pub show_cursor: bool,
    /// DECCKM: cursor keys send `ESC O` instead of `ESC [`.
    pub app_cursor: bool,
    /// The alternate screen is active (a full-screen program).
    pub alt_screen: bool,
    /// Mode 1007: the wheel sends arrow keys on the alternate screen.
    pub alternate_scroll: bool,
    /// Mode 2004: pastes are bracketed.
    pub bracketed_paste: bool,
    /// Mode 1000: the program gets clicks.
    pub mouse_click: bool,
    /// Mode 1002: the program gets drags.
    pub mouse_drag: bool,
    /// Mode 1003: the program gets every motion.
    pub mouse_motion: bool,
    /// Mode 1006: mouse reports use SGR encoding.
    pub sgr_mouse: bool,
    /// Mode 1005: mouse reports use UTF-8 encoding.
    pub utf8_mouse: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Modes {
            show_cursor: true,
            app_cursor: false,
            alt_screen: false,
            alternate_scroll: false,
            bracketed_paste: false,
            mouse_click: false,
            mouse_drag: false,
            mouse_motion: false,
            sgr_mouse: false,
            utf8_mouse: false,
        }
    }
}

/// How the cursor is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Beam,
    Underline,
    HollowBlock,
    Hidden,
}

/// The cursor a program picked with DECSCUSR (`CSI q`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorStyle {
    pub shape: CursorShape,
    pub blinking: bool,
}
