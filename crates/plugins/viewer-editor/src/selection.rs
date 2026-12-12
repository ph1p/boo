//! Selections: one per cursor, kept sorted and disjoint.

use std::ops::Range;

/// A selection in char offsets. `head` is the end that moves; an empty
/// selection is a plain cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sel {
    pub anchor: usize,
    pub head: usize,
    /// The column vertical moves aim for, kept across short lines.
    pub goal: Option<usize>,
}

impl Sel {
    pub fn cursor(at: usize) -> Self {
        Self { anchor: at, head: at, goal: None }
    }

    pub fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head, goal: None }
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn range(&self) -> Range<usize> {
        self.start()..self.end()
    }
}

/// Sorts `sels` and merges the ones that overlap (or a cursor that touches a
/// selection). Returns where the selection that was at `primary` went.
pub fn normalize(sels: &mut Vec<Sel>, primary: usize) -> usize {
    let mut order: Vec<(usize, Sel)> = sels.iter().copied().enumerate().collect();
    order.sort_by_key(|(_, s)| (s.start(), s.end()));
    let mut merged: Vec<Sel> = Vec::with_capacity(order.len());
    let mut new_primary = 0;
    for (index, sel) in order {
        match merged.last_mut() {
            Some(last)
                if sel.start() < last.end() || (sel.start() == last.end() && (sel.is_empty() || last.is_empty())) =>
            {
                let (start, end) = (last.start(), last.end().max(sel.end()));
                let forward = if sel.is_empty() { last.head >= last.anchor } else { sel.head >= sel.anchor };
                *last = if forward { Sel::new(start, end) } else { Sel::new(end, start) };
                last.goal = None;
            }
            _ => merged.push(sel),
        }
        if index == primary {
            new_primary = merged.len() - 1;
        }
    }
    *sels = merged;
    new_primary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_overlaps_and_keeps_the_primary() {
        let mut sels = vec![Sel::new(10, 14), Sel::cursor(2), Sel::new(12, 16), Sel::cursor(2)];
        let primary = normalize(&mut sels, 2);
        assert_eq!(sels, vec![Sel::cursor(2), Sel::new(10, 16)]);
        assert_eq!(primary, 1);
    }

    #[test]
    fn adjacent_selections_stay_apart_but_a_touching_cursor_merges() {
        let mut sels = vec![Sel::new(0, 2), Sel::new(2, 4)];
        normalize(&mut sels, 0);
        assert_eq!(sels.len(), 2);
        let mut sels = vec![Sel::new(0, 2), Sel::cursor(2)];
        normalize(&mut sels, 0);
        assert_eq!(sels, vec![Sel::new(0, 2)]);
    }
}
