//! Frame-time statistics for the frame HUD (Cmd+Opt+F) and the
//! `BOO_FRAME_LOG=1` stderr log: the last [`WINDOW`] frames' work times and
//! timestamps, and what they add up to. Pure: the app feeds it.

use std::collections::VecDeque;

/// How many frames the statistics cover.
pub const WINDOW: usize = 240;

/// A frame that took longer than this misses a 60 Hz refresh.
pub const BUDGET_MS: f32 = 1000.0 / 60.0;

/// The last [`WINDOW`] frames.
#[derive(Debug, Default)]
pub struct FrameStats {
    /// `(time in seconds, work in milliseconds)`, oldest first.
    frames: VecDeque<(f64, f32)>,
}

/// What [`FrameStats::summary`] reports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Summary {
    /// Frames painted in the last second.
    pub fps: usize,
    /// Median work time, in milliseconds.
    pub p50: f32,
    /// 99th percentile work time, in milliseconds.
    pub p99: f32,
    /// Frames over [`BUDGET_MS`].
    pub over: usize,
    /// Frames counted.
    pub frames: usize,
}

impl FrameStats {
    /// Records a frame that ended at `time` (seconds) after `work_ms` of work.
    pub fn record(&mut self, time: f64, work_ms: f32) {
        if self.frames.len() == WINDOW {
            self.frames.pop_front();
        }
        self.frames.push_back((time, work_ms));
    }

    /// The frames recorded within one second before the newest.
    pub fn fps(&self) -> usize {
        let Some(&(last, _)) = self.frames.back() else { return 0 };
        self.frames.iter().rev().take_while(|(time, _)| last - time < 1.0).count()
    }

    /// The `p`th percentile (0..=100) of the work times, nearest rank.
    pub fn percentile(&self, p: f32) -> f32 {
        let mut times: Vec<f32> = self.frames.iter().map(|(_, ms)| *ms).collect();
        if times.is_empty() {
            return 0.0;
        }
        times.sort_by(f32::total_cmp);
        let rank = ((p / 100.0) * times.len() as f32).ceil() as usize;
        times[rank.clamp(1, times.len()) - 1]
    }

    /// The frames whose work took longer than `budget_ms`.
    pub fn over(&self, budget_ms: f32) -> usize {
        self.frames.iter().filter(|(_, ms)| *ms > budget_ms).count()
    }

    pub fn summary(&self) -> Summary {
        Summary {
            fps: self.fps(),
            p50: self.percentile(50.0),
            p99: self.percentile(99.0),
            over: self.over(BUDGET_MS),
            frames: self.frames.len(),
        }
    }
}

impl std::fmt::Display for Summary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} fps  p50 {:.2} ms  p99 {:.2} ms  >16.7ms {}/{}",
            self.fps, self.p50, self.p99, self.over, self.frames
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_stats_are_zero() {
        let stats = FrameStats::default();
        assert_eq!(stats.summary(), Summary { fps: 0, p50: 0.0, p99: 0.0, over: 0, frames: 0 });
    }

    #[test]
    fn keeps_only_the_last_window() {
        let mut stats = FrameStats::default();
        for i in 0..WINDOW + 10 {
            stats.record(i as f64, if i < 10 { 100.0 } else { 1.0 });
        }
        assert_eq!(stats.summary().frames, WINDOW);
        assert_eq!(stats.over(BUDGET_MS), 0, "the slow first frames fell out");
    }

    #[test]
    fn fps_counts_the_last_second() {
        let mut stats = FrameStats::default();
        for i in 0..240 {
            stats.record(i as f64 / 120.0, 1.0);
        }
        assert_eq!(stats.fps(), 120);
    }

    #[test]
    fn percentiles_use_nearest_rank() {
        let mut stats = FrameStats::default();
        for ms in 1..=100 {
            stats.record(ms as f64, ms as f32);
        }
        assert_eq!(stats.percentile(50.0), 50.0);
        assert_eq!(stats.percentile(99.0), 99.0);
        assert_eq!(stats.percentile(100.0), 100.0);
        assert_eq!(stats.percentile(0.0), 1.0);
    }

    #[test]
    fn counts_frames_over_budget() {
        let mut stats = FrameStats::default();
        for (i, ms) in [2.0, 16.0, 16.8, 40.0].into_iter().enumerate() {
            stats.record(i as f64, ms);
        }
        assert_eq!(stats.summary().over, 2);
    }
}
