//! Pure layout rules for the status bar: which side each segment sits on and
//! in what order, free of any drawing
//! so the rules can be tested.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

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

/// Drop placement: takes `id` out of the arrangement and puts it on one
/// side, before `before` when that id sits on the same side, else at the end
/// of that side. Ids not yet in the arrangement are added the same way.
pub fn place(id: &str, to_left: bool, before: Option<&str>, arrangement: &Arrangement) -> Arrangement {
    let mut result = arrangement.clone();
    result.left.retain(|s| s != id);
    result.right.retain(|s| s != id);
    let list = if to_left { &mut result.left } else { &mut result.right };
    let at = before.filter(|b| *b != id).and_then(|b| list.iter().position(|s| s == b));
    list.insert(at.unwrap_or(list.len()), id.to_string());
    result
}

/// A segment the bar draws itself, with what Settings shows for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuiltIn {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// Its side in the default layout.
    pub left: bool,
}

/// The bar's own segments in their default visual order, left side first.
pub const BUILT_IN: &[BuiltIn] = &[
    BuiltIn {
        id: "environment",
        name: "Connection",
        description: "The SSH host or container the pane runs in.",
        left: true,
    },
    BuiltIn { id: "path", name: "Folder", description: "The pane's working directory.", left: true },
    BuiltIn {
        id: "process",
        name: "Process",
        description: "The program running in the pane, when it is not the shell.",
        left: true,
    },
    BuiltIn {
        id: "ports",
        name: "Ports",
        description: "Servers started in any terminal, and the way back to their pane.",
        left: false,
    },
    BuiltIn { id: "pane-info", name: "Pane Info", description: "Pane number and terminal size.", left: false },
    BuiltIn { id: "time", name: "Clock", description: "The current time.", left: false },
];

/// The built-in entry for `id`.
pub fn built_in(id: &str) -> Option<&'static BuiltIn> {
    BUILT_IN.iter().find(|b| b.id == id)
}

/// The default arrangement of the built-in segments alone.
pub fn built_in_defaults() -> Arrangement {
    let ids = |left: bool| BUILT_IN.iter().filter(|b| b.left == left).map(|b| b.id.to_string()).collect();
    Arrangement { left: ids(true), right: ids(false) }
}

/// The user's status bar: saved order per side and the hidden segments.
/// Empty sides mean the default order. Stored as one JSON object,
/// `{"left": [...], "right": [...], "hidden": [...]}`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub left: Vec<String>,
    pub right: Vec<String>,
    pub hidden: Vec<String>,
}

impl Layout {
    /// Reads the stored object; missing or malformed lists read as empty.
    pub fn from_value(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let list = |key: &str| -> Vec<String> {
            let items = object.get(key).and_then(Value::as_array);
            let mut seen = HashSet::new();
            items
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|s| seen.insert(s.to_string()))
                .map(str::to_string)
                .collect()
        };
        Some(Self { left: list("left"), right: list("right"), hidden: list("hidden") })
    }

    pub fn to_value(&self) -> Value {
        json!({ "left": self.left, "right": self.right, "hidden": self.hidden })
    }

    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden.iter().any(|s| s == id)
    }

    pub fn set_hidden(&mut self, id: &str, hidden: bool) {
        self.hidden.retain(|s| s != id);
        if hidden {
            self.hidden.push(id.to_string());
        }
    }

    pub fn toggle(&mut self, id: &str) {
        let hidden = !self.is_hidden(id);
        self.set_hidden(id, hidden);
    }

    /// Every segment of `defaults` in the user's order.
    pub fn arrange(&self, defaults: &Arrangement) -> Arrangement {
        arrange(defaults, &self.left, &self.right)
    }

    /// Saves a whole arrangement as the order.
    pub fn set_order(&mut self, arrangement: Arrangement) {
        self.left = arrangement.left;
        self.right = arrangement.right;
    }

    /// `defaults` plus the ids the saved order lists that it lacks, at the
    /// end of their saved side: items not on the bar now (a plugin off, no
    /// repository) keep their place when the order is saved again.
    pub fn with_saved(&self, defaults: &Arrangement) -> Arrangement {
        let mut all = defaults.clone();
        let known: HashSet<String> = defaults.left.iter().chain(&defaults.right).cloned().collect();
        all.left.extend(self.left.iter().filter(|id| !known.contains(*id)).cloned());
        all.right.extend(self.right.iter().filter(|id| !known.contains(*id)).cloned());
        all
    }

    /// Drops `id` onto the bar: placed as `place` does and shown.
    pub fn drop_on_bar(&mut self, defaults: &Arrangement, id: &str, to_left: bool, before: Option<&str>) {
        let moved = place(id, to_left, before, &self.arrange(&self.with_saved(defaults)));
        self.set_order(moved);
        self.set_hidden(id, false);
    }
}

/// A chip as drawn: its key, its side and its horizontal extent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell<'a> {
    pub key: &'a str,
    pub left: bool,
    pub min: f32,
    pub max: f32,
}

/// Where a drop lands: the side, the chip it goes before (`None`: the end
/// of that side) and the x of the insertion marker.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub left: bool,
    pub before: Option<String>,
    pub marker: f32,
}

/// The slot a drop at `x` lands in. `cells` are the drawn chips, left to
/// right; `bar` the inner x range of the bar. The sides meet halfway between
/// the last left chip and the first right one (or the far end of the bar);
/// on its side the drop goes before the first chip whose centre is right of
/// `x`.
pub fn drop_slot(cells: &[Cell], bar: (f32, f32), x: f32) -> Slot {
    let last_left = cells.iter().filter(|c| c.left).map(|c| c.max).reduce(f32::max);
    let first_right = cells.iter().filter(|c| !c.left).map(|c| c.min).reduce(f32::min);
    let boundary = match (last_left, first_right) {
        (Some(l), Some(r)) => (l + r) / 2.0,
        (Some(l), None) => (l + bar.1) / 2.0,
        (None, Some(r)) => (bar.0 + r) / 2.0,
        (None, None) => (bar.0 + bar.1) / 2.0,
    };
    let left = x < boundary;
    let side: Vec<&Cell> = cells.iter().filter(|c| c.left == left).collect();
    match side.iter().position(|c| x < (c.min + c.max) / 2.0) {
        Some(at) => {
            let cell = side[at];
            let marker = if at > 0 { (side[at - 1].max + cell.min) / 2.0 } else { cell.min - 2.0 };
            Slot { left, before: Some(cell.key.to_string()), marker }
        }
        None => {
            let end = if left { bar.0 } else { bar.1 };
            Slot { left, before: None, marker: side.last().map_or(end, |c| c.max + 2.0) }
        }
    }
}

/// Whether dropping `id` in `slot` changes the order of the drawn chips.
/// An id not among them always moves (it comes onto the bar).
pub fn slot_moves(cells: &[Cell], id: &str, slot: &Slot) -> bool {
    let side = |left: bool| cells.iter().filter(|c| c.left == left).map(|c| c.key.to_string()).collect();
    let now = Arrangement { left: side(true), right: side(false) };
    place(id, slot.left, slot.before.as_deref(), &now) != now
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

    #[test]
    fn place_inserts_before_a_target_or_at_the_end() {
        let start = arrangement(&["a", "b"], &["c", "d"]);
        assert_eq!(place("d", true, Some("b"), &start), arrangement(&["a", "d", "b"], &["c"]));
        assert_eq!(place("a", false, None, &start), arrangement(&["b"], &["c", "d", "a"]));
        assert_eq!(place("a", true, None, &start), arrangement(&["b", "a"], &["c", "d"]));
        // A target on the other side counts as no target.
        assert_eq!(place("a", true, Some("c"), &start), arrangement(&["b", "a"], &["c", "d"]));
        assert_eq!(place("new", false, Some("d"), &start), arrangement(&["a", "b"], &["c", "new", "d"]));
        assert_eq!(place("b", true, Some("b"), &start), arrangement(&["a", "b"], &["c", "d"]));
    }

    #[test]
    fn built_in_defaults_follow_the_catalog() {
        let defaults = built_in_defaults();
        assert_eq!(defaults, arrangement(&["environment", "path", "process"], &["ports", "pane-info", "time"]));
        assert_eq!(built_in("time").map(|b| b.name), Some("Clock"));
        assert!(built_in("kube").is_none());
    }

    #[test]
    fn layout_round_trips_and_tolerates_bad_values() {
        let layout = Layout { left: ids(&["a"]), right: ids(&["b"]), hidden: ids(&["c"]) };
        assert_eq!(Layout::from_value(&layout.to_value()), Some(layout));
        let messy = json!({ "left": ["a", 3, "a"], "hidden": "nope" });
        assert_eq!(Layout::from_value(&messy), Some(Layout { left: ids(&["a"]), ..Layout::default() }));
        assert_eq!(Layout::from_value(&json!(["a"])), None);
    }

    #[test]
    fn layout_toggle_hides_and_shows() {
        let mut layout = Layout::default();
        layout.toggle("time");
        assert!(layout.is_hidden("time"));
        layout.set_hidden("time", true);
        assert_eq!(layout.hidden, ids(&["time"]));
        layout.toggle("time");
        assert!(!layout.is_hidden("time") && layout.hidden.is_empty());
    }

    #[test]
    fn dropping_on_the_bar_reorders_and_shows() {
        let defaults = arrangement(&["a", "b"], &["c", "d"]);
        let mut layout = Layout { hidden: ids(&["d"]), ..Layout::default() };
        layout.drop_on_bar(&defaults, "d", true, Some("a"));
        assert_eq!(layout.arrange(&defaults), arrangement(&["d", "a", "b"], &["c"]));
        assert!(!layout.is_hidden("d"));
        layout.drop_on_bar(&defaults, "a", false, None);
        assert_eq!((layout.left.clone(), layout.right.clone()), (ids(&["d", "b"]), ids(&["c", "a"])));
    }

    #[test]
    fn a_drop_keeps_the_place_of_items_not_shown_now() {
        // `git` is saved between a and b but is not on the bar now.
        let mut layout = Layout { left: ids(&["a", "git", "b"]), ..Layout::default() };
        let defaults = arrangement(&["a", "b"], &["c"]);
        layout.drop_on_bar(&defaults, "c", true, Some("a"));
        assert_eq!(layout.left, ids(&["c", "a", "git", "b"]));
        assert!(layout.right.is_empty());
    }

    fn cell(key: &str, left: bool, min: f32, max: f32) -> Cell<'_> {
        Cell { key, left, min, max }
    }

    #[test]
    fn a_drop_slot_picks_the_side_and_the_chip_after_the_pointer() {
        let cells = [cell("a", true, 10.0, 30.0), cell("b", true, 32.0, 52.0), cell("c", false, 200.0, 220.0)];
        let bar = (8.0, 292.0);
        let slot = |x: f32| drop_slot(&cells, bar, x);
        assert_eq!(slot(15.0), Slot { left: true, before: Some("a".into()), marker: 8.0 });
        assert_eq!(slot(25.0), Slot { left: true, before: Some("b".into()), marker: 31.0 });
        // Past the last left chip but short of the middle between the sides.
        assert_eq!(slot(100.0), Slot { left: true, before: None, marker: 54.0 });
        assert_eq!(slot(150.0), Slot { left: false, before: Some("c".into()), marker: 198.0 });
        assert_eq!(slot(250.0), Slot { left: false, before: None, marker: 222.0 });
    }

    #[test]
    fn an_empty_side_takes_drops_at_its_end_of_the_bar() {
        let cells = [cell("a", true, 10.0, 30.0)];
        let slot = drop_slot(&cells, (8.0, 292.0), 250.0);
        assert_eq!(slot, Slot { left: false, before: None, marker: 292.0 });
        assert_eq!(drop_slot(&[], (8.0, 292.0), 20.0), Slot { left: true, before: None, marker: 8.0 });
    }

    #[test]
    fn a_drop_moves_only_when_the_order_changes() {
        let cells = [cell("a", true, 10.0, 30.0), cell("b", true, 32.0, 52.0)];
        let stay = Slot { left: true, before: Some("b".into()), marker: 0.0 };
        assert!(!slot_moves(&cells, "a", &stay));
        assert!(!slot_moves(&cells, "b", &stay));
        let end = Slot { left: true, before: None, marker: 0.0 };
        assert!(slot_moves(&cells, "a", &end));
        assert!(slot_moves(&cells, "new", &stay));
    }
}
