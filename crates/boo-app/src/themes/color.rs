//! Colors: 8-bit terminal colors ([`Rgb`]) and the floating-point sRGB
//! colors ([`Color`]) the generated chrome is made of.

/// An sRGB color, 0-255 per channel (Swift's `TerminalColor`).
pub type Rgb = (u8, u8, u8);

/// An sRGB color with alpha, each channel 0-1 (Swift's `NSColor` in sRGB).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Color {
    pub const CLEAR: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };

    pub const fn new(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self { r, g, b, a }
    }

    pub fn from_rgb8((r, g, b): Rgb) -> Self {
        Self::new(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0, 1.0)
    }

    /// `#RRGGBB` or `RRGGBB`; None for anything else.
    pub fn from_hex(hex: &str) -> Option<Self> {
        parse_hex(hex).map(Self::from_rgb8)
    }

    /// The same color at `alpha`.
    pub fn with_alpha(self, alpha: f64) -> Self {
        Self { a: alpha, ..self }
    }

    /// Channels rounded to 0-255, alpha dropped.
    pub fn to_rgb8(self) -> Rgb {
        let channel = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        (channel(self.r), channel(self.g), channel(self.b))
    }

    /// Channels and alpha rounded to 0-255 (unmultiplied).
    pub fn to_rgba8(self) -> [u8; 4] {
        let (r, g, b) = self.to_rgb8();
        [r, g, b, (self.a.clamp(0.0, 1.0) * 255.0).round() as u8]
    }

    /// `#RRGGBB`, uppercase like Swift's `hexString`; alpha dropped.
    pub fn hex(self) -> String {
        hex(self.to_rgb8())
    }

    /// `self` at `alpha` over an opaque `bg`, as an opaque color. For fills
    /// and borders that may draw over each other (Swift's `blend`).
    pub fn blend_over(self, bg: Color, alpha: f64) -> Color {
        let mix = |f: f64, b: f64| f * alpha + b * (1.0 - alpha);
        Color::new(mix(self.r, bg.r), mix(self.g, bg.g), mix(self.b, bg.b), 1.0)
    }
}

/// `#RRGGBB`, uppercase like Swift's `hexString`.
pub fn hex(color: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", color.0, color.1, color.2)
}

/// Swift's `TerminalColor(hex:)`: six hex digits, `#` optional, outer
/// whitespace ignored.
pub fn parse_hex(hex: &str) -> Option<Rgb> {
    let s = hex.trim();
    let s = s.strip_prefix('#').unwrap_or(s);
    if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// Swift's `TerminalColor.luminance`: perceived brightness, 0-1.
pub fn luminance((r, g, b): Rgb) -> f64 {
    0.299 * f64::from(r) / 255.0 + 0.587 * f64::from(g) / 255.0 + 0.114 * f64::from(b) / 255.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        assert_eq!(hex((12, 171, 255)), "#0CABFF");
        assert_eq!(parse_hex(" #0cabff "), Some((12, 171, 255)));
        assert_eq!(parse_hex("0CABFF"), Some((12, 171, 255)));
        assert_eq!(parse_hex("#0CABF"), None);
        assert_eq!(parse_hex("#0CABFG"), None);
        assert_eq!(Color::from_hex("#808080").map(Color::hex).as_deref(), Some("#808080"));
    }

    #[test]
    fn blend_is_opaque() {
        let white = Color::from_rgb8((255, 255, 255));
        let black = Color::from_rgb8((0, 0, 0));
        let mid = white.blend_over(black, 0.5);
        assert_eq!(mid.a, 1.0);
        assert_eq!(mid.to_rgb8(), (128, 128, 128));
    }
}
