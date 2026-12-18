//! The sidebar column as a stack of islands: the plugin switcher, the main
//! panel it switches, and plugin islands kept open beside them.
//!
//! A plugin whose main island (its id, like `git`) is in the stack is
//! "pinned": it stays open and its icon leaves the switcher. A workspace may
//! carry its own layout; one without uses the global one in the settings.
//!
//! The aside is a second column on the window edge across from the sidebar:
//! islands only, dropped there one by one. A panel shows in one place, the
//! stack or the aside.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// The stack entry for the plugin switcher (when it sits in the stack).
pub const SWITCHER: &str = "@switcher";
/// The stack entry for the main panel the switcher picks.
pub const MAIN: &str = "@main";
/// The stack entry for the workspace list, while `workspacesSlot` is the
/// sidebar: an island like a plugin's, which cannot be closed.
pub const WORKSPACES: &str = "@workspaces";
/// An island's height before it is resized, in points.
pub const DEFAULT_HEIGHT: f64 = 220.0;
/// The least an island can be resized to, in points.
pub const MIN_HEIGHT: f64 = 72.0;

/// Where the plugin switcher sits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SwitcherPlace {
    /// A row in the stack, at the [`SWITCHER`] entry.
    #[default]
    Stack,
    /// A rail along the column's left edge.
    Left,
    /// A rail along the column's right edge.
    Right,
    /// In the window toolbar.
    Toolbar,
}

/// The sidebar column's islands, top to bottom.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarLayout {
    #[serde(default)]
    pub switcher: SwitcherPlace,
    /// [`MAIN`], [`SWITCHER`] and island ids (`git`, `git/branches`).
    #[serde(default = "default_stack")]
    pub stack: Vec<String>,
    /// Island heights; the main panel takes what is left.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub heights: BTreeMap<String, f64>,
    /// The islands of the column across the window, top to bottom; none
    /// hides it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aside: Vec<String>,
    /// The aside's width once resized, in points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aside_width: Option<f64>,
}

fn default_stack() -> Vec<String> {
    vec![MAIN.to_string(), SWITCHER.to_string()]
}

impl Default for SidebarLayout {
    fn default() -> Self {
        Self {
            switcher: SwitcherPlace::Stack,
            stack: default_stack(),
            heights: BTreeMap::new(),
            aside: Vec::new(),
            aside_width: None,
        }
    }
}

/// Whether `id` is one of the fixed entries, not an island.
pub fn is_fixed(id: &str) -> bool {
    id == MAIN || id == SWITCHER
}

/// The plugin an island id belongs to: `git/branches` and `git` both give
/// `git`.
pub fn plugin_of(id: &str) -> &str {
    id.split_once('/').map_or(id, |(plugin, _)| plugin)
}

/// The island id of `plugin`'s island `island`; the main panel is the bare
/// plugin id.
pub fn island_id(plugin: &str, island: &str) -> String {
    if island.is_empty() {
        plugin.to_string()
    } else {
        format!("{plugin}/{island}")
    }
}

impl SidebarLayout {
    /// From stored JSON; anything unreadable is the default.
    pub fn from_value(value: &Value) -> Option<Self> {
        serde_json::from_value::<Self>(value.clone()).ok().map(Self::normalized)
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Every entry once (the first), with [`MAIN`] and [`SWITCHER`] present.
    /// The aside holds islands only, none of the stack's.
    pub fn normalized(mut self) -> Self {
        let mut seen = std::collections::HashSet::new();
        self.stack.retain(|id| !id.is_empty() && seen.insert(id.clone()));
        self.aside.retain(|id| !id.is_empty() && !is_fixed(id) && id != WORKSPACES && seen.insert(id.clone()));
        if !self.stack.iter().any(|id| id == MAIN) {
            self.stack.insert(0, MAIN.to_string());
        }
        if !self.stack.iter().any(|id| id == SWITCHER) {
            let main = self.index(MAIN).unwrap_or(0);
            self.stack.insert(main + 1, SWITCHER.to_string());
        }
        self.heights.retain(|id, _| seen.contains(id));
        self
    }

    pub fn index(&self, id: &str) -> Option<usize> {
        self.stack.iter().position(|entry| entry == id)
    }

    /// Whether `id` shows in the stack or the aside.
    pub fn contains(&self, id: &str) -> bool {
        self.index(id).is_some() || self.aside.iter().any(|entry| entry == id)
    }

    /// The plugin islands in the stack and the aside, without the fixed
    /// entries or the workspace list.
    pub fn islands(&self) -> impl Iterator<Item = &str> {
        let stack = self.stack.iter().map(String::as_str).filter(|id| !is_fixed(id) && *id != WORKSPACES);
        stack.chain(self.aside.iter().map(String::as_str))
    }

    /// Puts the workspace list in the stack, at the top unless it has a
    /// place already, or takes it out.
    pub fn show_workspaces(&mut self, shown: bool) {
        match (shown, self.index(WORKSPACES)) {
            (true, None) => self.stack.insert(0, WORKSPACES.to_string()),
            (false, Some(at)) => {
                self.stack.remove(at);
            }
            _ => {}
        }
    }

    /// Whether `plugin`'s main panel is kept open as its own island.
    pub fn is_pinned(&self, plugin: &str) -> bool {
        self.contains(plugin)
    }

    /// The entries drawn in the column: the switcher only while it sits in
    /// the stack.
    pub fn column(&self) -> impl Iterator<Item = &str> {
        let in_stack = self.switcher == SwitcherPlace::Stack;
        self.stack.iter().map(String::as_str).filter(move |id| in_stack || *id != SWITCHER)
    }

    /// Where a new island lands: under the main panel, past the switcher
    /// when that sits right under it.
    pub fn default_slot(&self) -> usize {
        let main = self.index(MAIN).unwrap_or(0);
        match self.index(SWITCHER) {
            Some(switcher) if switcher == main + 1 && self.switcher == SwitcherPlace::Stack => main + 2,
            _ => main + 1,
        }
    }

    /// Puts `id` at `slot` (a stack index counted before it moves), or at
    /// [`Self::default_slot`]. An entry shows once: one already there
    /// moves, out of the aside too. Returns whether anything changed.
    pub fn insert(&mut self, id: &str, slot: Option<usize>) -> bool {
        let before = (self.stack.clone(), self.aside.len());
        self.aside.retain(|entry| entry != id);
        let mut slot = slot.unwrap_or_else(|| self.default_slot());
        if let Some(at) = self.index(id) {
            self.stack.remove(at);
            if at < slot {
                slot -= 1;
            }
        }
        self.stack.insert(slot.min(self.stack.len()), id.to_string());
        (self.stack.clone(), self.aside.len()) != before
    }

    /// Puts island `id` in the aside at `slot` (an index counted before it
    /// moves), or last, out of the stack. Returns whether anything changed.
    pub fn insert_aside(&mut self, id: &str, slot: Option<usize>) -> bool {
        if is_fixed(id) || id == WORKSPACES {
            return false;
        }
        let before = (self.stack.len(), self.aside.clone());
        self.stack.retain(|entry| entry != id);
        let mut slot = slot.unwrap_or(self.aside.len());
        if let Some(at) = self.aside.iter().position(|entry| entry == id) {
            self.aside.remove(at);
            if at < slot {
                slot -= 1;
            }
        }
        self.aside.insert(slot.min(self.aside.len()), id.to_string());
        (self.stack.len(), self.aside.clone()) != before
    }

    /// Takes island `id` out of the column. The fixed entries and the
    /// workspace list stay.
    pub fn remove(&mut self, id: &str) -> bool {
        if is_fixed(id) || id == WORKSPACES {
            return false;
        }
        let aside = self.aside.len();
        self.aside.retain(|entry| entry != id);
        match self.index(id) {
            Some(at) => {
                self.stack.remove(at);
            }
            None if self.aside.len() == aside => return false,
            None => {}
        }
        self.heights.remove(id);
        true
    }

    /// Removes the islands `keep` rejects (a plugin that went away).
    pub fn retain_islands(&mut self, keep: impl Fn(&str) -> bool) {
        self.stack.retain(|id| is_fixed(id) || id == WORKSPACES || keep(id));
        self.aside.retain(|id| keep(id));
        let (stack, aside) = (&self.stack, &self.aside);
        self.heights.retain(|id, _| stack.contains(id) || aside.contains(id));
    }

    pub fn height(&self, id: &str) -> f64 {
        self.heights.get(id).copied().unwrap_or(DEFAULT_HEIGHT)
    }

    pub fn set_height(&mut self, id: &str, height: f64) {
        self.heights.insert(id.to_string(), height.max(MIN_HEIGHT).round());
    }

    /// Moves the switcher to a side, the toolbar, or slot `slot` of the
    /// stack.
    pub fn place_switcher(&mut self, place: SwitcherPlace, slot: Option<usize>) {
        self.switcher = place;
        if let (SwitcherPlace::Stack, Some(slot)) = (place, slot) {
            self.insert(SWITCHER, Some(slot));
        }
    }
}

/// Splits the column's height among its entries: each island its own
/// height (scaled down to fit), the switcher `strip`, the main panel the
/// rest. Returns one height per entry of `entries`.
pub fn heights(layout: &SidebarLayout, entries: &[&str], total: f64, strip: f64, gap: f64) -> Vec<f64> {
    let gaps = gap * entries.len().saturating_sub(1) as f64;
    let room = (total - gaps).max(0.0);
    let fixed: f64 = entries.iter().filter(|id| **id == SWITCHER).count() as f64 * strip;
    let has_main = entries.contains(&MAIN);
    let wanted: f64 = entries.iter().filter(|id| !is_fixed(id)).map(|id| layout.height(id)).sum();
    // The main panel keeps at least a third of the room.
    let main_floor = if has_main { (room / 3.0).max(MIN_HEIGHT) } else { 0.0 };
    let available = (room - fixed - main_floor).max(0.0);
    let scale = if wanted > available && wanted > 0.0 { available / wanted } else { 1.0 };
    let islands = wanted * scale;
    // Without a main panel the last island takes what is left.
    let last_island = entries.iter().rposition(|id| !is_fixed(id));
    entries
        .iter()
        .enumerate()
        .map(|(i, id)| match *id {
            SWITCHER => strip,
            MAIN => (room - fixed - islands).max(0.0),
            _ if !has_main && Some(i) == last_island => {
                let others = islands - layout.height(id) * scale;
                (room - fixed - others).max(0.0)
            }
            _ => layout.height(id) * scale,
        })
        .collect()
}

#[cfg(test)]
mod tests;
