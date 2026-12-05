//! Focus Back / Forward: the places focus went, like a browser's history
//! (Swift's `FocusHistory`).

/// How many places the history keeps (Swift: 50).
pub const LIMIT: usize = 50;

/// Visited places, oldest first, with a cursor on the current one.
#[derive(Clone, Debug)]
pub struct FocusHistory<T> {
    entries: Vec<T>,
    index: usize,
}

impl<T> Default for FocusHistory<T> {
    fn default() -> Self {
        Self { entries: Vec::new(), index: 0 }
    }
}

impl<T: Clone + PartialEq> FocusHistory<T> {
    /// Notes a focus change. The current place again is no visit; a visit
    /// after going back drops the places ahead.
    pub fn record(&mut self, place: T) {
        if self.current() == Some(&place) {
            return;
        }
        if !self.entries.is_empty() {
            self.entries.truncate(self.index + 1);
        }
        self.entries.push(place);
        if self.entries.len() > LIMIT {
            self.entries.remove(0);
        }
        self.index = self.entries.len() - 1;
    }

    pub fn current(&self) -> Option<&T> {
        self.entries.get(self.index)
    }

    /// Steps `by` places (negative: back), skipping places `is_valid`
    /// rejects (closed since). None, and no move, at either end.
    pub fn step(&mut self, by: isize, is_valid: impl Fn(&T) -> bool) -> Option<T> {
        if by == 0 {
            return None;
        }
        let mut index = self.index as isize;
        let mut left = by.unsigned_abs();
        let unit = by.signum();
        while left > 0 {
            index += unit;
            let place = self.entries.get(usize::try_from(index).ok()?)?;
            if is_valid(place) {
                left -= 1;
            }
        }
        self.index = index as usize;
        self.current().cloned()
    }

    pub fn can_step(&self, by: isize, is_valid: impl Fn(&T) -> bool) -> bool {
        self.clone().step(by, is_valid).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(places: &[u32]) -> FocusHistory<u32> {
        let mut history = FocusHistory::default();
        for place in places {
            history.record(*place);
        }
        history
    }

    #[test]
    fn back_and_forward_walk_the_visits() {
        let mut h = history(&[1, 2, 3]);
        assert_eq!(h.step(-1, |_| true), Some(2));
        assert_eq!(h.step(-1, |_| true), Some(1));
        assert_eq!(h.step(-1, |_| true), None);
        assert_eq!(h.current(), Some(&1));
        assert_eq!(h.step(2, |_| true), Some(3));
        assert_eq!(h.step(1, |_| true), None);
    }

    #[test]
    fn the_same_place_twice_is_one_visit() {
        let mut h = history(&[1, 1, 2, 2]);
        assert_eq!(h.step(-1, |_| true), Some(1));
        assert!(!h.can_step(-1, |_| true));
    }

    #[test]
    fn a_visit_after_going_back_drops_the_places_ahead() {
        let mut h = history(&[1, 2, 3]);
        h.step(-2, |_| true);
        h.record(4);
        assert!(!h.can_step(1, |_| true));
        assert_eq!(h.step(-1, |_| true), Some(1));
    }

    #[test]
    fn closed_places_are_skipped() {
        let mut h = history(&[1, 2, 3]);
        assert_eq!(h.step(-1, |p| *p != 2), Some(1));
        assert!(!h.can_step(-1, |_| true));
        assert!(h.can_step(1, |_| true));
        assert!(!h.can_step(1, |p| *p == 9));
    }

    #[test]
    fn it_keeps_the_newest_fifty() {
        let mut h = history(&(0..60).collect::<Vec<_>>());
        assert_eq!(h.step(-(LIMIT as isize - 1), |_| true), Some(10));
        assert!(!h.can_step(-1, |_| true));
    }
}
