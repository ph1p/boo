//! Spreads out the frames that terminal output and model changes ask for.
//!
//! A frame draws the whole window. A program that prints without pause asks
//! for one per read, so without a limit the window draws at the display's
//! full rate, 120 times a second on many, for text nobody can read that fast.

use std::time::{Duration, Instant};

/// The least time between two such frames: 60 a second.
pub const FOCUSED: Duration = Duration::from_micros(16_667);
/// The same while no Boo window has the keyboard: 30 a second.
pub const AWAY: Duration = Duration::from_micros(33_333);

/// "Now", as a delay. Not zero: egui draws two frames for a request without
/// a delay, and output needs one.
const NOW: Duration = Duration::from_nanos(1);

/// When the last frame was, or is, due.
#[derive(Debug, Default)]
pub struct Pacer {
    due: Option<Instant>,
}

impl Pacer {
    /// How long from `now` the next frame should wait. A frame still to come
    /// is asked for again, not taken for granted: eframe drops a delayed
    /// request when other frames were drawn since.
    pub fn delay(&mut self, now: Instant, interval: Duration) -> Duration {
        let due = match self.due {
            Some(due) if due > now => due,
            Some(due) => now.max(due + interval),
            None => now,
        };
        self.due = Some(due);
        (due - now).max(NOW)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const INTERVAL: Duration = Duration::from_millis(16);

    #[test]
    fn the_first_change_draws_at_once() {
        let mut pacer = Pacer::default();
        let start = Instant::now();
        assert_eq!(pacer.delay(start, INTERVAL), NOW);
        // And so does one after a pause.
        assert_eq!(pacer.delay(start + 100 * MS, INTERVAL), NOW);
    }

    #[test]
    fn changes_in_a_burst_share_the_next_frame() {
        let mut pacer = Pacer::default();
        let start = Instant::now();
        pacer.delay(start, INTERVAL);
        assert_eq!(pacer.delay(start + 4 * MS, INTERVAL), 12 * MS);
        assert_eq!(pacer.delay(start + 10 * MS, INTERVAL), 6 * MS);
        // That frame was drawn; the next is a whole interval after it.
        assert_eq!(pacer.delay(start + 17 * MS, INTERVAL), 15 * MS);
    }

    #[test]
    fn a_steady_stream_never_beats_the_interval() {
        let mut pacer = Pacer::default();
        let start = Instant::now();
        let mut frames = std::collections::BTreeSet::new();
        for ms in 0..1000 {
            let now = start + ms * MS;
            let delay = pacer.delay(now, INTERVAL);
            frames.insert(if delay == NOW { now } else { now + delay });
        }
        assert!((60..=64).contains(&frames.len()), "{} frames in a second", frames.len());
    }
}
