//! Keyboard navigation over the visible tree: arrows, Home/End, folder
//! open/close and type-ahead find. Pure: it works on the flattened rows and
//! returns what should happen, so every rule is unit-tested.

use std::time::{Duration, Instant};

/// One file or folder row as navigation sees it (placeholder rows are left
/// out).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavRow<'a> {
    pub path: &'a str,
    pub name: &'a str,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
}

/// What a key asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Select the row at this index.
    Select(usize),
    Expand(String),
    Collapse(String),
}

/// The index of `selected` in `rows`.
pub fn position(rows: &[NavRow], selected: Option<&str>) -> Option<usize> {
    let selected = selected?;
    rows.iter().position(|r| r.path == selected)
}

/// Moves `delta` rows from `current` (none selected: from the top or the
/// bottom), stopping at the ends.
pub fn move_by(len: usize, current: Option<usize>, delta: isize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let target = match current {
        None if delta < 0 => len as isize - 1,
        None => 0,
        Some(i) => i as isize + delta,
    };
    Some(target.clamp(0, len as isize - 1) as usize)
}

/// Left: closes an open folder, else goes to the parent folder.
pub fn left(rows: &[NavRow], current: usize) -> Option<Step> {
    let row = rows.get(current)?;
    if row.is_dir && row.expanded {
        return Some(Step::Collapse(row.path.to_string()));
    }
    rows[..current].iter().rposition(|r| r.depth < row.depth).map(Step::Select)
}

/// Right: opens a closed folder, else goes to an open folder's first child.
pub fn right(rows: &[NavRow], current: usize) -> Option<Step> {
    let row = rows.get(current)?;
    if !row.is_dir {
        return None;
    }
    if !row.expanded {
        return Some(Step::Expand(row.path.to_string()));
    }
    rows.get(current + 1).filter(|next| next.depth > row.depth).map(|_| Step::Select(current + 1))
}

/// Typed letters that jump to the next name starting with them. A pause of
/// [`TypeAhead::RESET`] starts a new search.
#[derive(Clone, Debug, Default)]
pub struct TypeAhead {
    query: String,
    last: Option<Instant>,
}

impl TypeAhead {
    pub const RESET: Duration = Duration::from_secs(1);

    /// Whether a search is under way (so Space types a space).
    pub fn active(&self, now: Instant) -> bool {
        !self.query.is_empty() && self.last.is_some_and(|t| now.duration_since(t) < Self::RESET)
    }

    /// Adds `text` and returns the row to select: the first name from
    /// `current` on (from the next row for a new search) that starts with
    /// the query, ignoring case, wrapping around.
    pub fn push(&mut self, text: &str, now: Instant, rows: &[NavRow], current: Option<usize>) -> Option<usize> {
        let fresh = !self.active(now);
        if fresh {
            self.query.clear();
        }
        self.query.push_str(&text.to_lowercase());
        self.last = Some(now);
        if rows.is_empty() {
            return None;
        }
        // A repeated single letter cycles through the names with it.
        let repeated = self.query.chars().count() > 1 && {
            let mut chars = self.query.chars();
            let first = chars.next();
            chars.all(|c| Some(c) == first)
        };
        let query =
            if repeated { self.query[..self.query.chars().next()?.len_utf8()].to_string() } else { self.query.clone() };
        let start = match current {
            Some(i) if fresh || repeated => i + 1,
            Some(i) => i,
            None => 0,
        };
        (0..rows.len()).map(|k| (start + k) % rows.len()).find(|&i| rows[i].name.to_lowercase().starts_with(&query))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row<'a>(path: &'a str, depth: usize, is_dir: bool, expanded: bool) -> NavRow<'a> {
        let name = path.rsplit('/').next().unwrap_or(path);
        NavRow { path, name, depth, is_dir, expanded }
    }

    /// src/ (open) > lib.rs, main.rs; scripts/ (closed); README.md
    fn rows() -> Vec<NavRow<'static>> {
        vec![
            row("/p/src", 0, true, true),
            row("/p/src/lib.rs", 1, false, false),
            row("/p/src/main.rs", 1, false, false),
            row("/p/scripts", 0, true, false),
            row("/p/README.md", 0, false, false),
        ]
    }

    #[test]
    fn up_and_down_stop_at_the_ends() {
        assert_eq!(move_by(5, None, 1), Some(0));
        assert_eq!(move_by(5, None, -1), Some(4));
        assert_eq!(move_by(5, Some(0), -1), Some(0));
        assert_eq!(move_by(5, Some(3), 1), Some(4));
        assert_eq!(move_by(5, Some(4), 1), Some(4));
        assert_eq!(move_by(5, Some(1), isize::MAX / 2), Some(4));
        assert_eq!(move_by(0, None, 1), None);
    }

    #[test]
    fn left_closes_then_climbs() {
        let rows = rows();
        assert_eq!(left(&rows, 0), Some(Step::Collapse("/p/src".into())));
        assert_eq!(left(&rows, 2), Some(Step::Select(0)));
        assert_eq!(left(&rows, 3), None);
        assert_eq!(position(&rows, Some("/p/src/main.rs")), Some(2));
    }

    #[test]
    fn right_opens_then_descends() {
        let rows = rows();
        assert_eq!(right(&rows, 3), Some(Step::Expand("/p/scripts".into())));
        assert_eq!(right(&rows, 0), Some(Step::Select(1)));
        assert_eq!(right(&rows, 1), None);
    }

    #[test]
    fn type_ahead_finds_cycles_and_resets() {
        let rows = rows();
        let t0 = Instant::now();
        let mut find = TypeAhead::default();
        assert_eq!(find.push("m", t0, &rows, Some(0)), Some(2));
        assert!(find.active(t0));
        // A longer prefix keeps the match.
        assert_eq!(find.push("A", t0, &rows, Some(2)), Some(2));
        // After a pause the query starts over, from the next row.
        let later = t0 + TypeAhead::RESET;
        assert!(!find.active(later));
        assert_eq!(find.push("r", later, &rows, Some(2)), Some(4));
        // The same letter again cycles, wrapping around.
        let mut cycle = TypeAhead::default();
        assert_eq!(cycle.push("s", t0, &rows, None), Some(0));
        assert_eq!(cycle.push("s", t0, &rows, Some(0)), Some(3));
        assert_eq!(cycle.push("s", t0, &rows, Some(3)), Some(0));
        assert_eq!(find.push("zz", later, &rows, Some(0)), None);
    }
}
