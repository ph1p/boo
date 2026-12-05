//! Icon names to drawable icons. Manifests and models keep Swift's SF Symbol
//! names (`server.rack`, `note.text`), which no font draws; [`icon`] maps
//! them to a Lucide [`Icon`] from the bundled icon font, so every platform
//! shows the same icon. The map itself is [`crate::style::Icon::from_symbol`]:
//! add a name there once instead of mapping it at each draw site.

use crate::style::Icon;

/// The icon for `name`: an SF Symbol name (exact, without `.fill`, then by
/// a shorter dotted prefix) or a Lucide name. Anything else, a stray emoji
/// included, gets [`Icon::FALLBACK`], never a letter.
pub fn icon(name: &str) -> Icon {
    Icon::from_symbol(name)
}

/// `text` without the invisible code points the bundled fonts have no glyph
/// for, so they do not draw as tofu boxes: variation selectors (the U+FE0F
/// after `🖌` in a workspace named `🖌️ tw`), zero-width joiners and emoji
/// tag characters. egui draws each part of a joined emoji on its own anyway.
pub fn display_text(text: &str) -> std::borrow::Cow<'_, str> {
    if text.chars().any(is_invisible) {
        std::borrow::Cow::Owned(text.chars().filter(|c| !is_invisible(*c)).collect())
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

fn is_invisible(c: char) -> bool {
    matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{200D}' | '\u{E0020}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_symbol_names_to_icons() {
        assert_eq!(icon("server.rack"), Icon::Server);
        assert_eq!(icon("gauge.with.dots.needle.33percent"), Icon::Gauge);
        assert_eq!(icon("\u{1F4E6}"), Icon::FALLBACK);
        assert_eq!(icon(">_"), Icon::FALLBACK);
        assert_eq!(icon(""), Icon::FALLBACK);
    }

    #[test]
    fn display_text_drops_invisible_selectors() {
        assert_eq!(display_text("\u{1F58C}\u{FE0F} tw"), "\u{1F58C} tw");
        assert_eq!(display_text("a\u{200D}b"), "ab");
        assert!(matches!(display_text("plain"), std::borrow::Cow::Borrowed("plain")));
    }
}
