//! The binary tree of panes in a
//! workspace. Each leaf is a pane id; each split lays out two subtrees side by
//! side (horizontal) or stacked (vertical), `first` taking `ratio` of the space.

use crate::Id;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SplitDirection {
    /// Side by side.
    Horizontal,
    /// Top and bottom.
    Vertical,
}

/// Screen direction for moving focus, resizing and swapping panes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaneDirection {
    Left,
    Right,
    Up,
    Down,
}

impl PaneDirection {
    pub const ALL: [PaneDirection; 4] = [Self::Left, Self::Right, Self::Up, Self::Down];

    /// Split axis a divider must lie on to move in this direction.
    pub fn axis(self) -> SplitDirection {
        match self {
            Self::Left | Self::Right => SplitDirection::Horizontal,
            Self::Up | Self::Down => SplitDirection::Vertical,
        }
    }

    /// The control protocol's name for it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Up => "up",
            Self::Down => "down",
        }
    }

    /// The direction a control protocol name gives.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.name() == name)
    }

    /// Whether this direction grows coordinates (right, down in a top-left origin).
    pub fn is_forward(self) -> bool {
        matches!(self, Self::Right | Self::Down)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const fn new(width: f64, height: f64) -> Self {
        Size { width, height }
    }
}

/// A rectangle with a top-left origin.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Rect { x, y, width, height }
    }
    pub fn max_x(&self) -> f64 {
        self.x + self.width
    }
    pub fn max_y(&self) -> f64 {
        self.y + self.height
    }
    pub fn mid_x(&self) -> f64 {
        self.x + self.width / 2.0
    }
    pub fn mid_y(&self) -> f64 {
        self.y + self.height / 2.0
    }
    pub fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SplitTree {
    Leaf(Id),
    Split { direction: SplitDirection, first: Box<SplitTree>, second: Box<SplitTree>, ratio: f64 },
}

/// Where a leaf sat in the tree: enough to put it back after `removing`.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    /// The leaves of the subtree the leaf shared its split with.
    pub sibling_leaves: Vec<Id>,
    pub direction: SplitDirection,
    /// The ratio of the split the leaf was in.
    pub ratio: f64,
    /// Whether the leaf was the first child of that split.
    pub is_first: bool,
}

impl Slot {
    fn wrap(&self, sibling: SplitTree, id: Id) -> SplitTree {
        if self.is_first {
            SplitTree::split(self.direction, SplitTree::Leaf(id), sibling, self.ratio)
        } else {
            SplitTree::split(self.direction, sibling, SplitTree::Leaf(id), self.ratio)
        }
    }
}

/// `ratio` made safe to lay out: within 5%..95%, and even when it is not
/// a number. Saved sessions and recipes can hold any value.
pub fn sane_ratio(ratio: f64) -> f64 {
    if ratio.is_finite() {
        ratio.clamp(0.05, 0.95)
    } else {
        0.5
    }
}

impl SplitTree {
    pub fn split(direction: SplitDirection, first: SplitTree, second: SplitTree, ratio: f64) -> Self {
        SplitTree::Split { direction, first: Box::new(first), second: Box::new(second), ratio: sane_ratio(ratio) }
    }

    /// Split the leaf with the given id, returning the new tree and the new
    /// leaf's id; `(self, None)` when `leaf` is not in the tree.
    pub fn splitting(&self, leaf: Id, direction: SplitDirection) -> (SplitTree, Option<Id>) {
        match self {
            SplitTree::Leaf(id) if *id == leaf => {
                let new = Id::new();
                (SplitTree::split(direction, SplitTree::Leaf(*id), SplitTree::Leaf(new), 0.5), Some(new))
            }
            SplitTree::Split { direction: dir, first, second, ratio } => {
                if let (tree, Some(new)) = first.splitting(leaf, direction) {
                    return (SplitTree::split(*dir, tree, (**second).clone(), *ratio), Some(new));
                }
                if let (tree, Some(new)) = second.splitting(leaf, direction) {
                    return (SplitTree::split(*dir, (**first).clone(), tree, *ratio), Some(new));
                }
                (self.clone(), None)
            }
            SplitTree::Leaf(_) => (self.clone(), None),
        }
    }

    /// Remove a leaf, returning the sibling tree (or None if this is the last leaf).
    pub fn removing(&self, leaf: Id) -> Option<SplitTree> {
        match self {
            SplitTree::Leaf(id) => (*id != leaf).then(|| self.clone()),
            SplitTree::Split { direction, first, second, ratio } => {
                if **first == SplitTree::Leaf(leaf) {
                    return Some((**second).clone());
                }
                if **second == SplitTree::Leaf(leaf) {
                    return Some((**first).clone());
                }
                if first.contains(leaf) {
                    return Some(match first.removing(leaf) {
                        Some(tree) => SplitTree::split(*direction, tree, (**second).clone(), *ratio),
                        None => (**second).clone(),
                    });
                }
                if second.contains(leaf) {
                    return Some(match second.removing(leaf) {
                        Some(tree) => SplitTree::split(*direction, (**first).clone(), tree, *ratio),
                        None => (**first).clone(),
                    });
                }
                Some(self.clone())
            }
        }
    }

    pub fn contains(&self, leaf: Id) -> bool {
        match self {
            SplitTree::Leaf(id) => *id == leaf,
            SplitTree::Split { first, second, .. } => first.contains(leaf) || second.contains(leaf),
        }
    }

    /// All leaf ids in order.
    pub fn leaf_ids(&self) -> Vec<Id> {
        let mut ids = Vec::new();
        self.collect_leaves(&mut ids);
        ids
    }

    fn collect_leaves(&self, ids: &mut Vec<Id>) {
        match self {
            SplitTree::Leaf(id) => ids.push(*id),
            SplitTree::Split { first, second, .. } => {
                first.collect_leaves(ids);
                second.collect_leaves(ids);
            }
        }
    }

    pub fn leaf_count(&self) -> usize {
        match self {
            SplitTree::Leaf(_) => 1,
            SplitTree::Split { first, second, .. } => first.leaf_count() + second.leaf_count(),
        }
    }

    /// The closest sibling leaf: the nearest leaf in the sibling subtree of
    /// the leaf's direct parent split.
    pub fn sibling_leaf_id(&self, leaf: Id) -> Option<Id> {
        let SplitTree::Split { first, second, .. } = self else { return None };
        if **first == SplitTree::Leaf(leaf) {
            return second.leaf_ids().first().copied();
        }
        if **second == SplitTree::Leaf(leaf) {
            return first.leaf_ids().last().copied();
        }
        if first.contains(leaf) {
            return first.sibling_leaf_id(leaf).or_else(|| second.leaf_ids().first().copied());
        }
        if second.contains(leaf) {
            return second.sibling_leaf_id(leaf).or_else(|| first.leaf_ids().last().copied());
        }
        None
    }

    pub fn remapping_leaf_ids(&self, mapping: &HashMap<Id, Id>) -> SplitTree {
        match self {
            SplitTree::Leaf(id) => SplitTree::Leaf(*mapping.get(id).unwrap_or(id)),
            SplitTree::Split { direction, first, second, ratio } => SplitTree::split(
                *direction,
                first.remapping_leaf_ids(mapping),
                second.remapping_leaf_ids(mapping),
                *ratio,
            ),
        }
    }

    /// After splitting a leaf, the new pane is the second child. For left/top
    /// edge drops it must come first: this swaps the children of the split
    /// that holds `leaf` directly.
    pub fn swapping_children_at_parent(&self, leaf: Id) -> SplitTree {
        match self {
            SplitTree::Leaf(_) => self.clone(),
            SplitTree::Split { direction, first, second, ratio } => {
                if **first == SplitTree::Leaf(leaf) || **second == SplitTree::Leaf(leaf) {
                    return SplitTree::split(*direction, (**second).clone(), (**first).clone(), 1.0 - ratio);
                }
                let new_first = first.swapping_children_at_parent(leaf);
                if new_first != **first {
                    return SplitTree::split(*direction, new_first, (**second).clone(), *ratio);
                }
                SplitTree::split(*direction, (**first).clone(), second.swapping_children_at_parent(leaf), *ratio)
            }
        }
    }

    /// The slot of a leaf; None for the only leaf or a leaf that isn't here.
    pub fn slot(&self, leaf: Id) -> Option<Slot> {
        let SplitTree::Split { direction, first, second, ratio } = self else { return None };
        if **first == SplitTree::Leaf(leaf) {
            return Some(Slot {
                sibling_leaves: second.leaf_ids(),
                direction: *direction,
                ratio: *ratio,
                is_first: true,
            });
        }
        if **second == SplitTree::Leaf(leaf) {
            return Some(Slot {
                sibling_leaves: first.leaf_ids(),
                direction: *direction,
                ratio: *ratio,
                is_first: false,
            });
        }
        first.slot(leaf).or_else(|| second.slot(leaf))
    }

    /// Puts a leaf back at `slot`. When the subtree it sat beside has changed
    /// since, the leaf goes beside the first of its old neighbours that is
    /// still here, and beside the whole tree when none is.
    pub fn inserting(&self, id: Id, slot: &Slot) -> SplitTree {
        let mut wanted = slot.sibling_leaves.clone();
        wanted.sort();
        let same_leaves = |tree: &SplitTree| {
            let mut ids = tree.leaf_ids();
            ids.sort();
            ids == wanted
        };
        if let Some(tree) = self.wrapping(id, slot, &same_leaves) {
            return tree;
        }
        if let Some(anchor) = slot.sibling_leaves.iter().find(|leaf| self.contains(**leaf)) {
            if let Some(tree) = self.wrapping(id, slot, &|tree| *tree == SplitTree::Leaf(*anchor)) {
                return tree;
            }
        }
        slot.wrap(self.clone(), id)
    }

    /// Wraps the outermost subtree that passes `matches` in the slot's split.
    fn wrapping(&self, id: Id, slot: &Slot, matches: &dyn Fn(&SplitTree) -> bool) -> Option<SplitTree> {
        if matches(self) {
            return Some(slot.wrap(self.clone(), id));
        }
        let SplitTree::Split { direction, first, second, ratio } = self else { return None };
        if let Some(tree) = first.wrapping(id, slot, matches) {
            return Some(SplitTree::split(*direction, tree, (**second).clone(), *ratio));
        }
        second.wrapping(id, slot, matches).map(|tree| SplitTree::split(*direction, (**first).clone(), tree, *ratio))
    }

    /// Same shape: identical split directions and leaf ids in the same order.
    /// Ratios are ignored: a ratio-only change can be applied to an existing
    /// view hierarchy without rebuilding it.
    pub fn has_same_structure(&self, other: &SplitTree) -> bool {
        match (self, other) {
            (SplitTree::Leaf(a), SplitTree::Leaf(b)) => a == b,
            (
                SplitTree::Split { direction: d1, first: f1, second: s1, .. },
                SplitTree::Split { direction: d2, first: f2, second: s2, .. },
            ) => d1 == d2 && f1.has_same_structure(f2) && s1.has_same_structure(s2),
            _ => false,
        }
    }

    /// Number of panes laid out side by side along `axis`: splits on that axis
    /// add up, splits across it take the larger side.
    pub fn weight(&self, axis: SplitDirection) -> usize {
        match self {
            SplitTree::Leaf(_) => 1,
            SplitTree::Split { direction, first, second, .. } => {
                let (a, b) = (first.weight(axis), second.weight(axis));
                if *direction == axis {
                    a + b
                } else {
                    a.max(b)
                }
            }
        }
    }

    /// Ratio that gives every pane along this split's axis the same size.
    /// None for a leaf.
    pub fn balanced_ratio(&self) -> Option<f64> {
        let SplitTree::Split { direction, first, second, .. } = self else { return None };
        let (a, b) = (first.weight(*direction) as f64, second.weight(*direction) as f64);
        Some(a / (a + b))
    }

    /// Every pane the same size along each axis (a 3-way row gets thirds,
    /// not half + two quarters).
    pub fn equalized(&self) -> SplitTree {
        match self {
            SplitTree::Leaf(_) => self.clone(),
            SplitTree::Split { direction, first, second, .. } => SplitTree::split(
                *direction,
                first.equalized(),
                second.equalized(),
                self.balanced_ratio().unwrap_or(0.5),
            ),
        }
    }

    /// Exchange the positions of two leaves.
    pub fn swapping_leaves(&self, a: Id, b: Id) -> SplitTree {
        if a == b || !self.contains(a) || !self.contains(b) {
            return self.clone();
        }
        self.remapping_leaf_ids(&HashMap::from([(a, b), (b, a)]))
    }

    /// Sizes of the two children of a split laid out in `size`; dividers are
    /// ignored (the view layer subtracts them).
    pub fn child_sizes(size: Size, direction: SplitDirection, ratio: f64) -> (Size, Size) {
        match direction {
            SplitDirection::Horizontal => {
                let w = size.width * ratio;
                (Size::new(w, size.height), Size::new(size.width - w, size.height))
            }
            SplitDirection::Vertical => {
                let h = size.height * ratio;
                (Size::new(size.width, h), Size::new(size.width, size.height - h))
            }
        }
    }

    /// Frame of every leaf inside `rect`, in leaf order, origin top-left
    /// (`first` of a vertical split is the top pane).
    pub fn leaf_frames(&self, rect: Rect) -> Vec<(Id, Rect)> {
        let mut frames = Vec::new();
        self.collect_frames(rect, &mut frames);
        frames
    }

    fn collect_frames(&self, rect: Rect, frames: &mut Vec<(Id, Rect)>) {
        match self {
            SplitTree::Leaf(id) => frames.push((*id, rect)),
            SplitTree::Split { direction, first, second, ratio } => {
                let (a, _) = Self::child_sizes(rect.size(), *direction, *ratio);
                let (first_rect, second_rect) = match direction {
                    SplitDirection::Horizontal => (
                        Rect::new(rect.x, rect.y, a.width, rect.height),
                        Rect::new(rect.x + a.width, rect.y, rect.width - a.width, rect.height),
                    ),
                    SplitDirection::Vertical => (
                        Rect::new(rect.x, rect.y, rect.width, a.height),
                        Rect::new(rect.x, rect.y + a.height, rect.width, rect.height - a.height),
                    ),
                };
                first.collect_frames(first_rect, frames);
                second.collect_frames(second_rect, frames);
            }
        }
    }

    /// Pane next to `leaf` in `direction`, None at the edge. Among several
    /// touching panes, the one level with the source's centre wins, then the
    /// one sharing the longest edge. Laid out in a 1000×1000 square.
    pub fn neighbor(&self, leaf: Id, direction: PaneDirection) -> Option<Id> {
        self.neighbor_in(leaf, direction, Size::new(1000.0, 1000.0))
    }

    pub fn neighbor_in(&self, leaf: Id, direction: PaneDirection, size: Size) -> Option<Id> {
        let frames = self.leaf_frames(Rect::new(0.0, 0.0, size.width, size.height));
        let source = frames.iter().find(|(id, _)| *id == leaf)?.1;
        let epsilon = 0.5;
        let mut best: Option<(Id, bool, f64)> = None;
        for (id, frame) in frames.iter().filter(|(id, _)| *id != leaf) {
            let (touches, overlap, centred) = match direction {
                PaneDirection::Left | PaneDirection::Right => (
                    if direction == PaneDirection::Left {
                        (frame.max_x() - source.x).abs() < epsilon
                    } else {
                        (frame.x - source.max_x()).abs() < epsilon
                    },
                    frame.max_y().min(source.max_y()) - frame.y.max(source.y),
                    frame.y <= source.mid_y() && source.mid_y() <= frame.max_y(),
                ),
                PaneDirection::Up | PaneDirection::Down => (
                    if direction == PaneDirection::Up {
                        (frame.max_y() - source.y).abs() < epsilon
                    } else {
                        (frame.y - source.max_y()).abs() < epsilon
                    },
                    frame.max_x().min(source.max_x()) - frame.x.max(source.x),
                    frame.x <= source.mid_x() && source.mid_x() <= frame.max_x(),
                ),
            };
            if !touches || overlap <= epsilon {
                continue;
            }
            if let Some((_, best_centred, best_overlap)) = best {
                if best_centred && !centred {
                    continue;
                }
                if best_centred == centred && best_overlap >= overlap {
                    continue;
                }
            }
            best = Some((*id, centred, overlap));
        }
        best.map(|(id, _, _)| id)
    }

    /// Move the divider nearest to `leaf` on `direction`'s axis by `amount`
    /// points toward `direction`, keeping both sides at least `minimum` wide.
    /// Unchanged when no ancestor split lies on that axis.
    pub fn resizing(&self, leaf: Id, direction: PaneDirection, amount: f64, size: Size, minimum: f64) -> SplitTree {
        // The border on the pane's `direction` side moves first; a pane
        // with none there (at the edge) moves the border behind it.
        self.resized(leaf, direction, amount, size, minimum, true)
            .or_else(|| self.resized(leaf, direction, amount, size, minimum, false))
            .unwrap_or_else(|| self.clone())
    }

    /// `facing`: only a border on the pane's `toward` side.
    fn resized(
        &self,
        leaf: Id,
        toward: PaneDirection,
        amount: f64,
        size: Size,
        minimum: f64,
        facing: bool,
    ) -> Option<SplitTree> {
        let SplitTree::Split { direction, first, second, ratio } = self else { return None };
        if !self.contains(leaf) {
            return None;
        }
        let in_first = first.contains(leaf);
        let (first_size, second_size) = Self::child_sizes(size, *direction, *ratio);
        // The innermost matching split owns the divider next to the pane.
        let (child, child_size) = if in_first { (first, first_size) } else { (second, second_size) };
        if let Some(inner) = child.resized(leaf, toward, amount, child_size, minimum, facing) {
            return Some(if in_first {
                SplitTree::split(*direction, inner, (**second).clone(), *ratio)
            } else {
                SplitTree::split(*direction, (**first).clone(), inner, *ratio)
            });
        }
        if *direction != toward.axis() || (facing && in_first != toward.is_forward()) {
            return None;
        }
        let length = if *direction == SplitDirection::Horizontal { size.width } else { size.height };
        if length <= 0.0 {
            return Some(self.clone());
        }
        let delta = if toward.is_forward() { amount } else { -amount } / length;
        // Every pane a side stacks along the split keeps `minimum`.
        let (a, b) = (first.weight(*direction) as f64, second.weight(*direction) as f64);
        let (low, high) = (minimum * a / length, 1.0 - minimum * b / length);
        let new_ratio = if low > high { a / (a + b) } else { (ratio + delta).clamp(low, high) };
        Some(SplitTree::split(*direction, (**first).clone(), (**second).clone(), new_ratio))
    }
}

impl Serialize for SplitTree {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value().serialize(serializer)
    }
}

impl SplitTree {
    /// `{"type": "leaf", "id": …}` or `{"type": "split", "direction", "first", "second", "ratio"}`,
    /// keys in Swift's encode order.
    pub fn to_value(&self) -> Value {
        let mut object = Map::new();
        match self {
            SplitTree::Leaf(id) => {
                object.insert("type".into(), "leaf".into());
                object.insert("id".into(), id.to_string().into());
            }
            SplitTree::Split { direction, first, second, ratio } => {
                object.insert("type".into(), "split".into());
                let direction = if *direction == SplitDirection::Vertical { "vertical" } else { "horizontal" };
                object.insert("direction".into(), direction.into());
                object.insert("first".into(), first.to_value());
                object.insert("second".into(), second.to_value());
                object.insert("ratio".into(), (*ratio).into());
            }
        }
        Value::Object(object)
    }

    pub fn from_value(value: &Value) -> Result<SplitTree, String> {
        let field = |key: &str| value.get(key).ok_or_else(|| format!("split tree: missing {key}"));
        let kind = field("type")?.as_str().ok_or("split tree: type is not a string")?;
        if kind == "leaf" {
            let id = field("id")?.as_str().ok_or("split tree: id is not a string")?;
            return id.parse().map(SplitTree::Leaf).map_err(|error| format!("split tree: {error}"));
        }
        let direction = match field("direction")?.as_str() {
            Some("vertical") => SplitDirection::Vertical,
            Some(_) => SplitDirection::Horizontal,
            None => return Err("split tree: direction is not a string".into()),
        };
        let ratio = field("ratio")?.as_f64().ok_or("split tree: ratio is not a number")?;
        Ok(SplitTree::split(
            direction,
            SplitTree::from_value(field("first")?)?,
            SplitTree::from_value(field("second")?)?,
            ratio,
        ))
    }
}

impl<'de> Deserialize<'de> for SplitTree {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        SplitTree::from_value(&value).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SplitDirection::{Horizontal, Vertical};

    fn leaf(id: Id) -> SplitTree {
        SplitTree::Leaf(id)
    }

    fn ratio(tree: &SplitTree) -> f64 {
        match tree {
            SplitTree::Split { ratio, .. } => *ratio,
            SplitTree::Leaf(_) => f64::NAN,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.001
    }

    #[test]
    fn splitting_and_removing() {
        let id = Id::new();
        assert_eq!(leaf(id).leaf_ids(), [id]);
        let (unchanged, none) = leaf(id).splitting(Id::new(), Horizontal);
        assert_eq!(unchanged.leaf_ids(), [id]);
        assert!(none.is_none());

        let (tree, id2) = leaf(id).splitting(id, Horizontal);
        let id2 = id2.unwrap();
        assert_eq!(tree.removing(id2).unwrap().leaf_ids(), [id]);
        assert!(leaf(id).removing(id).is_none());

        let (tree, id3) = tree.splitting(id2, Vertical);
        let id3 = id3.unwrap();
        assert_eq!(tree.leaf_ids(), [id, id2, id3]);
        assert_eq!(tree.removing(id2).unwrap().leaf_ids(), [id, id3]);
        assert_eq!(tree.sibling_leaf_id(id), Some(id2));
        assert_eq!(tree.sibling_leaf_id(id3), Some(id2));
    }

    #[test]
    fn slot_round_trip_keeps_ratio_and_side() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let inner = SplitTree::split(Vertical, leaf(b), leaf(c), 0.3);
        let tree = SplitTree::split(Horizontal, leaf(a), inner, 0.7);
        for id in [a, b, c] {
            let slot = tree.slot(id).unwrap();
            assert_eq!(tree.removing(id).unwrap().inserting(id, &slot), tree);
        }
        assert_eq!(tree.slot(a).unwrap().ratio, 0.7);
        assert!(!tree.slot(c).unwrap().is_first);
        assert!(leaf(a).slot(a).is_none());
    }

    #[test]
    fn slot_falls_back_to_a_surviving_sibling() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let inner = SplitTree::split(Vertical, leaf(b), leaf(c), 0.5);
        let tree = SplitTree::split(Horizontal, leaf(a), inner, 0.7);
        let slot = tree.slot(a).unwrap();
        let only_c = tree.removing(a).unwrap().removing(b).unwrap();
        assert_eq!(only_c.inserting(a, &slot), SplitTree::split(Horizontal, leaf(a), leaf(c), 0.7));
    }

    #[test]
    fn swapping_children_and_structure() {
        let (a, b) = (Id::new(), Id::new());
        let tree = SplitTree::split(Horizontal, leaf(a), leaf(b), 0.3);
        let swapped = tree.swapping_children_at_parent(b);
        assert_eq!(swapped.leaf_ids(), [b, a]);
        assert!(close(ratio(&swapped), 0.7));
        let resized = SplitTree::split(Horizontal, leaf(a), leaf(b), 0.6);
        assert!(tree.has_same_structure(&resized));
        assert_ne!(tree, resized);
        assert!(!tree.has_same_structure(&swapped));
    }

    struct Fixture {
        a: Id,
        b: Id,
        c: Id,
        d: Id,
    }

    impl Fixture {
        fn new() -> Self {
            Fixture { a: Id::new(), b: Id::new(), c: Id::new(), d: Id::new() }
        }
        /// a | (b | c): three panes in a row.
        fn row(&self) -> SplitTree {
            SplitTree::split(
                Horizontal,
                leaf(self.a),
                SplitTree::split(Horizontal, leaf(self.b), leaf(self.c), 0.5),
                0.5,
            )
        }
        /// (a / b) | (c / d): a 2×2 grid, columns first.
        fn grid(&self) -> SplitTree {
            SplitTree::split(
                Horizontal,
                SplitTree::split(Vertical, leaf(self.a), leaf(self.b), 0.5),
                SplitTree::split(Vertical, leaf(self.c), leaf(self.d), 0.5),
                0.5,
            )
        }
    }

    fn frame(frames: &[(Id, Rect)], id: Id) -> Rect {
        frames.iter().find(|(leaf, _)| *leaf == id).unwrap().1
    }

    #[test]
    fn equalized_gives_three_pane_row_equal_thirds() {
        let f = Fixture::new();
        let frames = f.row().equalized().leaf_frames(Rect::new(0.0, 0.0, 900.0, 100.0));
        for id in [f.a, f.b, f.c] {
            assert!(close(frame(&frames, id).width, 300.0));
        }
    }

    #[test]
    fn equalized_cross_axis_subtree_counts_as_one() {
        let f = Fixture::new();
        let tree = SplitTree::split(Horizontal, leaf(f.a), SplitTree::split(Vertical, leaf(f.b), leaf(f.c), 0.2), 0.8);
        let eq = tree.equalized();
        assert!(close(ratio(&eq), 0.5));
        let SplitTree::Split { second, .. } = &eq else { panic!() };
        assert!(close(ratio(second), 0.5));
    }

    #[test]
    fn leaf_frames_top_left_origin() {
        let f = Fixture::new();
        let frames = f.grid().leaf_frames(Rect::new(0.0, 0.0, 200.0, 100.0));
        assert_eq!(frame(&frames, f.a), Rect::new(0.0, 0.0, 100.0, 50.0));
        assert_eq!(frame(&frames, f.b), Rect::new(0.0, 50.0, 100.0, 50.0));
        assert_eq!(frame(&frames, f.d), Rect::new(100.0, 50.0, 100.0, 50.0));
    }

    #[test]
    fn neighbor_in_grid() {
        let f = Fixture::new();
        let grid = f.grid();
        assert_eq!(grid.neighbor(f.a, PaneDirection::Right), Some(f.c));
        assert_eq!(grid.neighbor(f.a, PaneDirection::Down), Some(f.b));
        assert_eq!(grid.neighbor(f.d, PaneDirection::Left), Some(f.b));
        assert_eq!(grid.neighbor(f.d, PaneDirection::Up), Some(f.c));
        assert_eq!(grid.neighbor(f.a, PaneDirection::Left), None);
        assert_eq!(grid.neighbor(f.a, PaneDirection::Up), None);
    }

    #[test]
    fn neighbor_prefers_pane_level_with_centre() {
        let f = Fixture::new();
        let tree = SplitTree::split(Horizontal, leaf(f.a), SplitTree::split(Vertical, leaf(f.c), leaf(f.d), 0.8), 0.5);
        assert_eq!(tree.neighbor(f.a, PaneDirection::Right), Some(f.c));
        assert_eq!(tree.neighbor(f.d, PaneDirection::Left), Some(f.a));
    }

    #[test]
    fn resizing_moves_innermost_matching_divider() {
        let f = Fixture::new();
        let size = Size::new(1000.0, 1000.0);
        let resized = f.row().resizing(f.b, PaneDirection::Right, 50.0, size, 0.0);
        let SplitTree::Split { second, ratio: outer, .. } = &resized else { panic!() };
        assert!(close(*outer, 0.5));
        assert!(close(ratio(second), 0.6));
        assert!(close(ratio(&f.row().resizing(f.a, PaneDirection::Left, 100.0, size, 0.0)), 0.4));
        assert_eq!(f.row().resizing(f.a, PaneDirection::Up, 50.0, size, 0.0), f.row());
        assert!(close(ratio(&f.row().resizing(f.a, PaneDirection::Left, 10_000.0, size, 80.0)), 0.08));
        // The border on the pane's own side wins over a nearer one behind it.
        let left = f.row().resizing(f.b, PaneDirection::Left, 50.0, size, 0.0);
        let SplitTree::Split { second, ratio: outer, .. } = &left else { panic!() };
        assert!(close(*outer, 0.45));
        assert!(close(ratio(second), 0.5));
        // b and c each keep the minimum, so the outer border stops sooner.
        assert!(close(ratio(&f.row().resizing(f.a, PaneDirection::Right, 10_000.0, size, 80.0)), 0.84));
    }

    #[test]
    fn swapping_leaves_keeps_shape() {
        let f = Fixture::new();
        assert_eq!(f.grid().swapping_leaves(f.a, f.d).leaf_ids(), [f.d, f.b, f.c, f.a]);
        assert_eq!(f.grid().swapping_leaves(f.a, Id::new()), f.grid());
    }

    #[test]
    fn codable_matches_swift() {
        let (a, b) = (Id::new(), Id::new());
        let tree = SplitTree::split(Vertical, leaf(a), leaf(b), 0.25);
        let json = serde_json::to_string(&tree).unwrap();
        assert_eq!(
            json,
            format!(
                r#"{{"type":"split","direction":"vertical","first":{{"type":"leaf","id":"{a}"}},"second":{{"type":"leaf","id":"{b}"}},"ratio":0.25}}"#
            )
        );
        assert_eq!(serde_json::from_str::<SplitTree>(&json).unwrap(), tree);
        assert!(serde_json::from_str::<SplitTree>(r#"{"type":"leaf"}"#).is_err());
    }
}
