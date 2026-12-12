//! Portable shortcuts for [`crate::Command`]s: `"Primary+Shift+P"`.
//!
//! `Primary` is Cmd on macOS and Ctrl+Shift elsewhere (a terminal keeps plain
//! Ctrl for the shell), like Boo's own shortcuts. Other tokens: `Shift`,
//! `Alt`, `Ctrl`, and one key by its egui name (`P`, `Comma`, `F5`, `Enter`).
//! The key matches the typed character or the physical key, so a binding
//! keeps working on layouts like QWERTZ.

use egui::{Key, Modifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    pub key: Key,
    pub primary: bool,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Shortcut {
    /// Parses `"Primary+Shift+P"`; `None` for an unknown token or no key.
    pub fn parse(spec: &str) -> Option<Self> {
        let mut shortcut = Shortcut { key: Key::A, primary: false, shift: false, alt: false, ctrl: false };
        let mut key = None;
        for token in spec.split('+').map(str::trim).filter(|t| !t.is_empty()) {
            match token.to_ascii_lowercase().as_str() {
                "primary" | "cmdorctrl" => shortcut.primary = true,
                "shift" => shortcut.shift = true,
                "alt" | "option" => shortcut.alt = true,
                "ctrl" | "control" => shortcut.ctrl = true,
                _ => key = Some(Key::from_name(token).or_else(|| Key::from_name(&token.to_ascii_uppercase()))?),
            }
        }
        shortcut.key = key?;
        Some(shortcut)
    }

    /// Whether `key` (or the physical key) with `mods` presses this shortcut.
    pub fn matches(&self, key: Key, physical: Option<Key>, mods: Modifiers, mac: bool) -> bool {
        if key != self.key && physical != Some(self.key) {
            return false;
        }
        let (cmd, ctrl, shift) =
            if self.primary && !mac { (false, true, true) } else { (self.primary && mac, self.ctrl, self.shift) };
        let shift = shift || self.shift;
        mods.mac_cmd == cmd && mods.ctrl == ctrl && mods.shift == shift && mods.alt == self.alt
    }

    /// The label shown in menus and the palette (`⌘⇧P`, `Ctrl+Shift+P`).
    pub fn label(&self, mac: bool) -> String {
        let name = self.key.symbol_or_name();
        if mac {
            let mut s = String::new();
            for (on, glyph) in
                [(self.ctrl, "\u{2303}"), (self.alt, "\u{2325}"), (self.shift, "\u{21E7}"), (self.primary, "\u{2318}")]
            {
                if on {
                    s.push_str(glyph);
                }
            }
            return s + name;
        }
        let mut parts = Vec::new();
        if self.ctrl || self.primary {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift || self.primary {
            parts.push("Shift");
        }
        parts.push(name);
        parts.join("+")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(cmd: bool, ctrl: bool, shift: bool) -> Modifiers {
        Modifiers { alt: false, ctrl, shift, mac_cmd: cmd, command: cmd || ctrl }
    }

    #[test]
    fn primary_is_cmd_on_mac_and_ctrl_shift_elsewhere() {
        let s = Shortcut::parse("Primary+P").unwrap();
        assert!(s.matches(Key::P, None, mods(true, false, false), true));
        assert!(!s.matches(Key::P, None, mods(false, true, false), true));
        assert!(s.matches(Key::P, None, mods(false, true, true), false));
        assert!(!s.matches(Key::P, None, mods(false, true, false), false));
    }

    #[test]
    fn physical_key_matches_on_other_layouts() {
        let s = Shortcut::parse("Primary+Shift+Z").unwrap();
        assert!(s.matches(Key::Y, Some(Key::Z), mods(true, false, true), true));
    }

    #[test]
    fn parses_names_and_rejects_junk() {
        assert_eq!(Shortcut::parse("Primary+Comma").unwrap().key, Key::Comma);
        assert_eq!(Shortcut::parse("alt+f5").unwrap().key, Key::F5);
        assert!(Shortcut::parse("Primary+Shift").is_none());
        assert!(Shortcut::parse("Hyper+P").is_none());
        assert_eq!(Shortcut::parse("Primary+Shift+P").unwrap().label(false), "Ctrl+Shift+P");
        assert_eq!(Shortcut::parse("Primary+Shift+P").unwrap().label(true), "\u{21E7}\u{2318}P");
    }
}
