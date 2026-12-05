//! Pure layout rules for the status bar: which side each segment sits on and
//! in what order. Ported from Swift's `StatusBarLayout`, free of any drawing
//! so the rules can be tested.

use std::collections::{HashMap, HashSet};

/// Segment ids per side, in visual left-to-right order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Arrangement {
    pub left: Vec<String>,
    pub right: Vec<String>,
}

/// Merges the user's saved order into the built-in one. Saved ids keep their
/// side and order; ids the user never placed (new plugins, script segments)
/// go on their default side, before the first saved neighbour that follows
/// them in the built-in order. Saved ids that no longer exist are dropped.
pub fn arrange(defaults: &Arrangement, left_order: &[String], right_order: &[String]) -> Arrangement {
    let mut rank: HashMap<&str, usize> = HashMap::new();
    for (i, id) in defaults.left.iter().chain(&defaults.right).enumerate() {
        rank.entry(id.as_str()).or_insert(i);
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut known = |ids: &[String]| -> Vec<String> {
        ids.iter().filter(|id| rank.contains_key(id.as_str()) && seen.insert((*id).clone())).cloned().collect()
    };
    let mut result = Arrangement { left: known(left_order), right: known(right_order) };

    let insert = |id: &str, list: &mut Vec<String>| {
        let at = rank[id];
        let index = list.iter().position(|other| rank.get(other.as_str()).copied().unwrap_or(usize::MAX) > at);
        list.insert(index.unwrap_or(list.len()), id.to_string());
    };
    for id in &defaults.left {
        if seen.insert(id.clone()) {
            insert(id, &mut result.left);
        }
    }
    for id in &defaults.right {
        if seen.insert(id.clone()) {
            insert(id, &mut result.right);
        }
    }
    result
}

/// Moves `id` to one side. It lands on the inner end of the right group, or
/// the outer end of the left group, where it is easiest to spot; `at_end`
/// puts it last on either side.
pub fn move_to_side(id: &str, to_left: bool, at_end: bool, arrangement: &Arrangement) -> Arrangement {
    let mut result = arrangement.clone();
    result.left.retain(|s| s != id);
    result.right.retain(|s| s != id);
    if to_left {
        result.left.push(id.to_string());
    } else if at_end {
        result.right.push(id.to_string());
    } else {
        result.right.insert(0, id.to_string());
    }
    result
}

/// Moves `id` one place up (`up`) or down within its side. A segment at the
/// end of its side stays put.
pub fn step(id: &str, up: bool, arrangement: &Arrangement) -> Arrangement {
    let mut result = arrangement.clone();
    for list in [&mut result.left, &mut result.right] {
        if let Some(at) = list.iter().position(|s| s == id) {
            let to = if up { at.checked_sub(1) } else { (at + 1 < list.len()).then_some(at + 1) };
            if let Some(to) = to {
                list.swap(at, to);
            }
            break;
        }
    }
    result
}

/// Drag-and-drop move: puts `id` where `target` sits, on `target`'s side.
/// Moving down within a side lands after the target, so passing over a
/// neighbour swaps the two instead of bouncing back and forth.
pub fn move_onto(id: &str, target: &str, arrangement: &Arrangement) -> Arrangement {
    if id == target {
        return arrangement.clone();
    }
    let target_left = arrangement.left.iter().any(|s| s == target);
    if !target_left && !arrangement.right.iter().any(|s| s == target) {
        return arrangement.clone();
    }
    let original = if target_left { &arrangement.left } else { &arrangement.right };
    let target_at = original.iter().position(|s| s == target).unwrap_or(0);
    let source_left = arrangement.left.iter().position(|s| s == id).map(|i| (true, i));
    let source = source_left.or_else(|| arrangement.right.iter().position(|s| s == id).map(|i| (false, i)));
    let downwards = source.is_some_and(|(left, index)| left == target_left && index < target_at);
    let mut result = arrangement.clone();
    result.left.retain(|s| s != id);
    result.right.retain(|s| s != id);
    let list = if target_left { &mut result.left } else { &mut result.right };
    if let Some(t) = list.iter().position(|s| s == target) {
        list.insert(if downwards { t + 1 } else { t }, id.to_string());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn arrangement(left: &[&str], right: &[&str]) -> Arrangement {
        Arrangement { left: ids(left), right: ids(right) }
    }

    #[test]
    fn no_saved_order_is_the_default() {
        let defaults = arrangement(&["a", "b"], &["c", "d"]);
        assert_eq!(arrange(&defaults, &[], &[]), defaults);
    }

    #[test]
    fn saved_order_wins_and_moves_across_sides() {
        let defaults = arrangement(&["a", "b"], &["c", "d"]);
        let got = arrange(&defaults, &ids(&["b", "d"]), &ids(&["c", "a"]));
        assert_eq!(got, arrangement(&["b", "d"], &["c", "a"]));
    }

    #[test]
    fn new_ids_go_before_the_next_saved_neighbour() {
        let defaults = arrangement(&["a", "n", "b"], &["c"]);
        let got = arrange(&defaults, &ids(&["b", "a"]), &ids(&["c"]));
        // `n` follows `a` and precedes `b` by default; `b` is the first saved
        // id after it, so it lands before `b`.
        assert_eq!(got, arrangement(&["n", "b", "a"], &["c"]));
    }

    #[test]
    fn unknown_and_duplicate_saved_ids_are_dropped() {
        let defaults = arrangement(&["a"], &["b"]);
        let got = arrange(&defaults, &ids(&["gone", "a", "a"]), &ids(&["a", "b"]));
        assert_eq!(got, arrangement(&["a"], &["b"]));
    }

    #[test]
    fn move_to_side_lands_at_the_easy_end() {
        let start = arrangement(&["a", "b"], &["c", "d"]);
        assert_eq!(move_to_side("a", false, false, &start), arrangement(&["b"], &["a", "c", "d"]));
        assert_eq!(move_to_side("a", false, true, &start), arrangement(&["b"], &["c", "d", "a"]));
        assert_eq!(move_to_side("d", true, false, &start), arrangement(&["a", "b", "d"], &["c"]));
    }

    #[test]
    fn step_swaps_with_a_neighbour_and_stops_at_the_ends() {
        let start = arrangement(&["a", "b", "c"], &["d", "e"]);
        assert_eq!(step("b", true, &start), arrangement(&["b", "a", "c"], &["d", "e"]));
        assert_eq!(step("a", true, &start), start);
        assert_eq!(step("c", false, &start), start);
        assert_eq!(step("d", false, &start), arrangement(&["a", "b", "c"], &["e", "d"]));
    }

    #[test]
    fn move_onto_swaps_downwards_and_inserts_before_upwards() {
        let start = arrangement(&["a", "b", "c"], &["d"]);
        assert_eq!(move_onto("a", "b", &start), arrangement(&["b", "a", "c"], &["d"]));
        assert_eq!(move_onto("c", "a", &start), arrangement(&["c", "a", "b"], &["d"]));
        assert_eq!(move_onto("a", "d", &start), arrangement(&["b", "c"], &["a", "d"]));
        assert_eq!(move_onto("a", "zzz", &start), start);
    }
}
