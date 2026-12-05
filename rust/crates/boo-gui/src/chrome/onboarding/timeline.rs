//! The first-launch splash as a pure function of time: the icon fades and
//! scales in, holds, then fades away and reveals the window.

/// Fade and scale in, ease-out.
pub const ENTER: f32 = 0.4;
/// The icon holds still.
pub const HOLD: f32 = 0.6;
/// The icon and its backdrop fade away.
pub const EXIT: f32 = 0.5;
/// The whole splash.
pub const TOTAL: f32 = ENTER + HOLD + EXIT;

/// The icon's scale as it appears; it grows to 1.
const SCALE_FROM: f32 = 0.85;
/// The icon's scale when it is gone; it grows a little as it fades.
const SCALE_TO: f32 = 1.08;

/// The splash at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// Opacity of the icon, 0..=1.
    pub icon_alpha: f32,
    /// Scale of the icon around its centre.
    pub icon_scale: f32,
    /// Opacity of the backdrop that hides the window, 0..=1.
    pub backdrop_alpha: f32,
    /// The splash is over.
    pub done: bool,
}

/// Cubic ease-out of `x` in 0..=1.
pub fn ease_out(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    1.0 - (1.0 - x).powi(3)
}

/// Cubic ease-in-out of `x` in 0..=1.
pub fn ease_in_out(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
    }
}

/// The splash `t` seconds after it started.
pub fn at(t: f32) -> Frame {
    let t = if t.is_finite() { t.max(0.0) } else { TOTAL };
    if t < ENTER {
        let e = ease_out(t / ENTER);
        return Frame {
            icon_alpha: e,
            icon_scale: SCALE_FROM + (1.0 - SCALE_FROM) * e,
            backdrop_alpha: 1.0,
            done: false,
        };
    }
    if t < ENTER + HOLD {
        return Frame { icon_alpha: 1.0, icon_scale: 1.0, backdrop_alpha: 1.0, done: false };
    }
    let p = ease_in_out((t - ENTER - HOLD) / EXIT);
    Frame { icon_alpha: 1.0 - p, icon_scale: 1.0 + (SCALE_TO - 1.0) * p, backdrop_alpha: 1.0 - p, done: t >= TOTAL }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn eases_start_and_end_on_their_bounds() {
        for ease in [ease_out, ease_in_out] {
            assert!(close(ease(0.0), 0.0));
            assert!(close(ease(1.0), 1.0));
            assert!(close(ease(-3.0), 0.0));
            assert!(close(ease(7.0), 1.0));
        }
        // Ease-out is ahead of linear; ease-in-out is half way at half time.
        assert!(ease_out(0.25) > 0.25);
        assert!(close(ease_in_out(0.5), 0.5));
    }

    #[test]
    fn the_icon_fades_in_holds_then_fades_away() {
        let start = at(0.0);
        assert!(close(start.icon_alpha, 0.0));
        assert!(close(start.icon_scale, SCALE_FROM));
        assert!(close(start.backdrop_alpha, 1.0));
        assert!(!start.done);

        let held = at(ENTER + HOLD / 2.0);
        assert_eq!(held, Frame { icon_alpha: 1.0, icon_scale: 1.0, backdrop_alpha: 1.0, done: false });

        let leaving = at(ENTER + HOLD + EXIT / 2.0);
        assert!(close(leaving.icon_alpha, 0.5));
        assert!(close(leaving.backdrop_alpha, 0.5));
        assert!(leaving.icon_scale > 1.0 && leaving.icon_scale < SCALE_TO);
        assert!(!leaving.done);

        let end = at(TOTAL);
        assert!(end.done);
        assert!(close(end.icon_alpha, 0.0));
        assert!(close(end.backdrop_alpha, 0.0));
        assert!(close(end.icon_scale, SCALE_TO));
    }

    #[test]
    fn opacity_never_leaves_its_range_and_only_rises_then_falls() {
        let mut last = 0.0;
        let mut falling = false;
        for i in 0..=200 {
            let frame = at(TOTAL * i as f32 / 200.0);
            assert!((0.0..=1.0).contains(&frame.icon_alpha));
            assert!((0.0..=1.0).contains(&frame.backdrop_alpha));
            if frame.icon_alpha < last - 1e-6 {
                falling = true;
            }
            if falling {
                assert!(frame.icon_alpha <= last + 1e-6, "rose again at step {i}");
            }
            last = frame.icon_alpha;
        }
        assert!(falling);
    }

    #[test]
    fn odd_times_settle() {
        assert_eq!(at(-1.0), at(0.0));
        assert!(at(f32::NAN).done);
        assert!(at(f32::INFINITY).done);
        assert!(at(TOTAL + 10.0).done);
    }
}
