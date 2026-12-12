//! OKLab (Björn Ottosson), the space the chrome ladder steps in: equal
//! lightness steps look equal across hues. Ported from Swift's `OKLab`.

use super::color::Color;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OkLab {
    pub l: f64,
    pub a: f64,
    pub b: f64,
}

impl OkLab {
    pub fn new(l: f64, a: f64, b: f64) -> Self {
        Self { l, a, b }
    }

    /// The OKLab value of an sRGB color (alpha ignored).
    pub fn from_color(color: Color) -> Self {
        let r = linearize(color.r);
        let g = linearize(color.g);
        let bl = linearize(color.b);
        let lc = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * bl).cbrt();
        let mc = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * bl).cbrt();
        let sc = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * bl).cbrt();
        Self {
            l: 0.2104542553 * lc + 0.7936177850 * mc - 0.0040720468 * sc,
            a: 1.9779984951 * lc - 2.4285922050 * mc + 0.4505937099 * sc,
            b: 0.0259040371 * lc + 0.7827717662 * mc - 0.8086757660 * sc,
        }
    }

    pub fn chroma(&self) -> f64 {
        (self.a * self.a + self.b * self.b).sqrt()
    }

    pub fn with_lightness(&self, value: f64) -> Self {
        Self { l: value.clamp(0.0, 1.0), ..*self }
    }

    pub fn mixed(&self, other: &OkLab, t: f64) -> Self {
        Self {
            l: self.l + (other.l - self.l) * t,
            a: self.a + (other.a - self.a) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }

    /// The sRGB color, with chroma reduced until it fits the gamut.
    pub fn to_color(&self) -> Color {
        let mut scale = 1.0;
        for _ in 0..12 {
            let rgb = OkLab::new(self.l, self.a * scale, self.b * scale).linear_rgb();
            if rgb.iter().all(|v| (-0.0001..=1.0001).contains(v)) {
                return encode(rgb);
            }
            scale *= 0.8;
        }
        encode(OkLab::new(self.l, 0.0, 0.0).linear_rgb())
    }

    fn linear_rgb(&self) -> [f64; 3] {
        let lc = self.l + 0.3963377774 * self.a + 0.2158037573 * self.b;
        let mc = self.l - 0.1055613458 * self.a - 0.0638541728 * self.b;
        let sc = self.l - 0.0894841775 * self.a - 1.2914855480 * self.b;
        let (l3, m3, s3) = (lc * lc * lc, mc * mc * mc, sc * sc * sc);
        [
            4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
            -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
            -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3,
        ]
    }
}

fn encode(rgb: [f64; 3]) -> Color {
    fn gamma(v: f64) -> f64 {
        let x = v.clamp(0.0, 1.0);
        if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    }
    Color::new(gamma(rgb[0]), gamma(rgb[1]), gamma(rgb[2]), 1.0)
}

/// The sRGB transfer function, decoded to linear light.
fn linearize(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG relative luminance of an opaque color.
pub fn relative_luminance(color: Color) -> f64 {
    0.2126 * linearize(color.r) + 0.7152 * linearize(color.g) + 0.0722 * linearize(color.b)
}

/// WCAG contrast ratio between two opaque colors.
pub fn contrast(x: Color, y: Color) -> f64 {
    let (lx, ly) = (relative_luminance(x), relative_luminance(y));
    (lx.max(ly) + 0.05) / (lx.min(ly) + 0.05)
}

/// `color`, moved in lightness (lighter or darker) until it reaches
/// `minimum` contrast against every color in `against`.
pub fn ensure_contrast(color: Color, against: &[Color], minimum: f64, lighter: bool) -> Color {
    let passes = |c: Color| against.iter().all(|other| contrast(c, *other) >= minimum);
    if passes(color) {
        return color;
    }
    let mut lab = OkLab::from_color(color);
    let step = if lighter { 0.01 } else { -0.01 };
    for _ in 0..60 {
        lab = lab.with_lightness(lab.l + step);
        let c = lab.to_color();
        if passes(c) || lab.l <= 0.0 || lab.l >= 1.0 {
            return c;
        }
    }
    lab.to_color()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_srgb() {
        for rgb in [(0, 0, 0), (255, 255, 255), (12, 171, 255), (200, 30, 90)] {
            let color = Color::from_rgb8(rgb);
            assert_eq!(OkLab::from_color(color).to_color().to_rgb8(), rgb);
        }
    }

    #[test]
    fn white_on_black_is_21() {
        let ratio = contrast(Color::from_rgb8((0, 0, 0)), Color::from_rgb8((255, 255, 255)));
        assert!((ratio - 21.0).abs() < 1e-9);
    }

    #[test]
    fn ensure_contrast_moves_lightness() {
        let bg = Color::from_rgb8((30, 30, 30));
        let pushed = ensure_contrast(Color::from_rgb8((60, 60, 60)), &[bg], 4.5, true);
        assert!(contrast(pushed, bg) >= 4.5);
    }
}
