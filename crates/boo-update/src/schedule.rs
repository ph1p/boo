//! When to check on its own: Sparkle's automatic checks
//! (`SUEnableAutomaticChecks`, `SUScheduledCheckInterval`, one day).

use std::time::Duration;

/// Sparkle's default interval.
pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// Sparkle's floor: never check more than once an hour.
pub const MIN_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// The automatic-check settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schedule {
    pub automatic: bool,
    pub interval: Duration,
}

impl Default for Schedule {
    fn default() -> Self {
        Self { automatic: true, interval: DEFAULT_INTERVAL }
    }
}

impl Schedule {
    /// A schedule from an interval in hours, clamped to at least an hour.
    pub fn hours(automatic: bool, hours: f64) -> Self {
        let secs = if hours.is_finite() && hours > 0.0 { (hours * 3600.0) as u64 } else { 0 };
        Self { automatic, interval: Duration::from_secs(secs).max(MIN_INTERVAL) }
    }

    /// Whether a check is due at `now` (Unix seconds), given the last check
    /// (`None`: never). A last check in the future (clock moved back) counts
    /// as due, so a bad clock never stops checks for good.
    pub fn is_due(&self, last_check: Option<u64>, now: u64) -> bool {
        if !self.automatic {
            return false;
        }
        match last_check {
            None => true,
            Some(last) if last > now => true,
            Some(last) => now - last >= self.interval.as_secs(),
        }
    }

    /// Seconds until the next check is due; 0 when due now.
    pub fn wait(&self, last_check: Option<u64>, now: u64) -> u64 {
        match last_check {
            Some(last) if last <= now => self.interval.as_secs().saturating_sub(now - last),
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_once_per_interval() {
        let day = Schedule::default();
        assert!(day.is_due(None, 1_000));
        assert!(!day.is_due(Some(1_000), 1_000 + 3_600));
        assert!(day.is_due(Some(1_000), 1_000 + 86_400));
        assert!(day.is_due(Some(5_000), 1_000), "clock went back");
        assert_eq!(day.wait(Some(1_000), 1_000 + 86_000), 400);
        assert_eq!(day.wait(None, 1), 0);
    }

    #[test]
    fn honors_the_switch_and_the_floor() {
        assert!(!Schedule::hours(false, 24.0).is_due(None, 1));
        assert_eq!(Schedule::hours(true, 0.1).interval, MIN_INTERVAL);
        assert_eq!(Schedule::hours(true, f64::NAN).interval, MIN_INTERVAL);
        assert_eq!(Schedule::hours(true, 48.0).interval, Duration::from_secs(48 * 3600));
    }
}
