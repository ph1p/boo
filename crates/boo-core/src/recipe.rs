//! Saved workspace layouts: `~/.boo/recipes/<name>.json` holds a folder plus
//! a tree of splits whose leaves are panes of terminal tabs.
//!
//! ```json
//! { "name": "dev", "folder": "~/code/app",
//!   "layout": { "split": "right", "ratio": 0.6,
//!     "a": { "tabs": [{ "command": "pnpm dev" }] },
//!     "b": { "tabs": [{ "cwd": "./api", "env": { "PORT": "4000" } }] } } }
//! ```
//!
//! Decoding errors read like the Swift app's (`layout.b.split: split must
//! be "right" or "down", not "up"`).

mod plan;
mod store;

pub use plan::*;
pub use store::*;

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Map, Value};

use crate::content::{ContentState, ContentType, PluginViewContentState};
use crate::pane::{Pane, Tab as PaneTab, TabState};
use crate::path::{expanding_tilde, standardizing};
use crate::sidebar_layout::SidebarLayout;
use crate::workspace::Workspace;
use crate::worktree::abbreviate;
use crate::{Id, SplitDirection, SplitTree};

#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub name: Option<String>,
    pub folder: String,
    pub layout: Node,
    /// The sidebar column (switcher, islands, sizes); `None` keeps the
    /// global one.
    pub sidebar: Option<SidebarLayout>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Right,
    Down,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// One pane. An empty list opens a single plain tab.
    Tabs(Vec<Tab>),
    /// `a` is left of (`right`) or above (`down`) `b`; `ratio` is `a`'s share.
    Split { direction: Direction, ratio: f64, a: Box<Node>, b: Box<Node> },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tab {
    /// Typed into the shell when it starts.
    pub command: Option<String>,
    /// Absolute, `~/…`, or relative to the recipe's folder.
    pub cwd: Option<String>,
    /// In file order.
    pub env: Option<Vec<(String, String)>>,
    /// What the tab ran last when it was saved. Never run.
    pub last_command: Option<String>,
    /// A sidebar panel shown as an island tab (its id, like `git-panel`);
    /// such a tab runs no shell and ignores `command`, `cwd` and `env`.
    pub panel: Option<String>,
    /// The island tab's title and SF Symbol, kept from when it was saved.
    pub title: Option<String>,
    pub icon: Option<String>,
}

/// Why a recipe cannot be loaded, found or run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecipeError {
    Invalid { path: String, reason: String },
    MissingFolder(String),
    NotFound { name: String, available: Vec<String> },
}

impl RecipeError {
    pub fn message(&self, home: Option<&str>) -> String {
        match self {
            RecipeError::Invalid { path, reason } => {
                format!("{} is not a valid recipe: {reason}", abbreviate(path, home))
            }
            RecipeError::MissingFolder(folder) => {
                format!("The recipe's folder {} does not exist.", abbreviate(folder, home))
            }
            RecipeError::NotFound { name, available } => {
                let list = if available.is_empty() {
                    "There are no recipes in ~/.boo/recipes.".to_string()
                } else {
                    format!("Recipes: {}.", available.join(", "))
                };
                format!("No recipe named \"{name}\". {list}")
            }
        }
    }
}

/// A decoding failure: where, and what went wrong there.
#[derive(Debug)]
struct DecodeError {
    path: Vec<String>,
    reason: String,
}

impl DecodeError {
    fn describe(&self) -> String {
        let joined = self.path.join(".").replace(".[", "[");
        if joined.is_empty() {
            self.reason.clone()
        } else {
            format!("{joined}: {}", self.reason)
        }
    }
}

const STRING: &str = "String";
const DOUBLE: &str = "Double";
const OBJECT: &str = "Dictionary<String, Any>";
const ARRAY: &str = "Array<Any>";

fn mismatch(path: &[String], key: &str, kind: &str) -> DecodeError {
    let mut path = path.to_vec();
    if !key.is_empty() {
        path.push(key.to_string());
    }
    DecodeError { path, reason: format!("expected {kind}") }
}

fn object<'a>(value: &'a Value, path: &[String]) -> Result<&'a Map<String, Value>, DecodeError> {
    value.as_object().ok_or_else(|| mismatch(path, "", OBJECT))
}

fn required<'a>(map: &'a Map<String, Value>, key: &str, path: &[String]) -> Result<&'a Value, DecodeError> {
    match map.get(key) {
        None => Err(DecodeError { path: path.to_vec(), reason: format!("missing \"{key}\"") }),
        Some(value) => Ok(value),
    }
}

/// A present, non-null value of `key`.
fn present<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    map.get(key).filter(|value| !value.is_null())
}

fn string(value: &Value, path: &[String], key: &str) -> Result<String, DecodeError> {
    value.as_str().map(str::to_string).ok_or_else(|| mismatch(path, key, STRING))
}

fn optional_string(map: &Map<String, Value>, key: &str, path: &[String]) -> Result<Option<String>, DecodeError> {
    present(map, key).map(|value| string(value, path, key)).transpose()
}

fn child(path: &[String], key: &str) -> Vec<String> {
    let mut path = path.to_vec();
    path.push(key.to_string());
    path
}

impl Recipe {
    /// Parses recipe JSON; the error is the reason Swift would give.
    pub fn parse(text: &str) -> Result<Recipe, String> {
        let value: Value = serde_json::from_str(text).map_err(|_| "not JSON".to_string())?;
        Self::decode(&value).map_err(|error| error.describe())
    }

    fn decode(value: &Value) -> Result<Recipe, DecodeError> {
        let root = object(value, &[])?;
        let name = optional_string(root, "name", &[])?;
        let folder = string(required(root, "folder", &[])?, &[], "folder")?;
        let layout = Node::decode(required(root, "layout", &[])?, &["layout".to_string()])?;
        let sidebar = root.get("sidebar").and_then(SidebarLayout::from_value);
        Ok(Recipe { name, folder, layout, sidebar })
    }
}

impl Node {
    fn decode(value: &Value, path: &[String]) -> Result<Node, DecodeError> {
        let map = object(value, path)?;
        if map.contains_key("split") {
            let raw = string(required(map, "split", path)?, path, "split")?;
            let direction = match raw.as_str() {
                "right" => Direction::Right,
                "down" => Direction::Down,
                _ => {
                    return Err(DecodeError {
                        path: child(path, "split"),
                        reason: format!("split must be \"right\" or \"down\", not \"{raw}\""),
                    })
                }
            };
            let ratio = match present(map, "ratio") {
                Some(value) => value.as_f64().ok_or_else(|| mismatch(path, "ratio", DOUBLE))?,
                None => 0.5,
            };
            let a = Node::decode(required(map, "a", path)?, &child(path, "a"))?;
            let b = Node::decode(required(map, "b", path)?, &child(path, "b"))?;
            return Ok(Node::Split { direction, ratio: ratio.clamp(0.1, 0.9), a: Box::new(a), b: Box::new(b) });
        }
        let Some(tabs) = present(map, "tabs") else { return Ok(Node::Tabs(Vec::new())) };
        let tabs_path = child(path, "tabs");
        let list = tabs.as_array().ok_or_else(|| mismatch(path, "tabs", ARRAY))?;
        list.iter()
            .enumerate()
            .map(|(index, tab)| Tab::decode(tab, &child(&tabs_path, &format!("[{index}]"))))
            .collect::<Result<Vec<_>, _>>()
            .map(Node::Tabs)
    }
}

impl Tab {
    fn decode(value: &Value, path: &[String]) -> Result<Tab, DecodeError> {
        let map = object(value, path)?;
        let command = optional_string(map, "command", path)?;
        let cwd = optional_string(map, "cwd", path)?;
        let env = match present(map, "env") {
            None => None,
            Some(value) => {
                let env_path = child(path, "env");
                let entries = value.as_object().ok_or_else(|| mismatch(path, "env", OBJECT))?;
                let pairs = entries
                    .iter()
                    .map(|(key, value)| Ok((key.clone(), string(value, &env_path, key)?)))
                    .collect::<Result<Vec<_>, DecodeError>>()?;
                Some(pairs)
            }
        };
        let last_command = optional_string(map, "lastCommand", path)?;
        let panel = optional_string(map, "panel", path)?.filter(|panel| !panel.is_empty());
        let title = optional_string(map, "title", path)?;
        let icon = optional_string(map, "icon", path)?;
        Ok(Tab { command, cwd, env, last_command, panel, title, icon })
    }
}

#[cfg(test)]
mod tests;
