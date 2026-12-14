//! Keys a frontend hands the terminal core to encode, in the core's own
//! terms, so the GUI toolkit stays out of `boo-term`.

/// A key press that does not arrive as text: named keys, and the letters,
/// digits and space that Ctrl or Alt turn into a sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TermKey {
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Insert,
    Delete,
    PageUp,
    PageDown,
    /// F1 to F12.
    F(u8),
    /// A lowercase ASCII letter or digit, or a space.
    Char(char),
}

/// The modifiers held with a [`TermKey`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyMods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub super_: bool,
}
