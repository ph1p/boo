//! `rules.json` as loose JSON for the form editor.

use super::*;

/// `rules.json` as loose JSON, for the form editor. Keys the form doesn't know
/// and entries it can't read survive an edit, so an untouched rule keeps its
/// fingerprint.
#[derive(Clone, Debug, PartialEq)]
pub struct RulesDocument {
    /// The root object of a `{"rules": [...]}` file; None for a bare array.
    root: Option<Map<String, Value>>,
    /// Every entry of the rules array, as written.
    pub items: Vec<Value>,
}

impl RulesDocument {
    /// None when the text is not JSON or not a rules file. Blank text is an
    /// empty document.
    pub fn new(text: &str) -> Option<Self> {
        if text.trim().is_empty() {
            return Some(Self { root: Some(Map::new()), items: Vec::new() });
        }
        match serde_json::from_str::<Value>(text).ok()? {
            Value::Object(dict) => {
                let items = match dict.get("rules") {
                    Some(Value::Array(list)) => list.clone(),
                    Some(_) => return None,
                    None => Vec::new(),
                };
                Some(Self { root: Some(dict), items })
            }
            Value::Array(list) => Some(Self { root: None, items: list }),
            _ => None,
        }
    }

    /// The rule at `index`; None when the entry is not an object.
    pub fn rule(&self, index: usize) -> Option<&Map<String, Value>> {
        self.items.get(index)?.as_object()
    }

    /// The ids of all rules except the one at `index`.
    pub fn ids(&self, except: Option<usize>) -> HashSet<String> {
        self.items
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != except)
            .filter_map(|(_, item)| item.get("id")?.as_str().map(str::to_string))
            .collect()
    }

    pub fn replace(&mut self, index: usize, rule: Map<String, Value>) {
        if let Some(item) = self.items.get_mut(index) {
            *item = Value::Object(rule);
        }
    }

    pub fn append(&mut self, rule: Map<String, Value>) {
        self.items.push(Value::Object(rule));
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.items.len() {
            self.items.remove(index);
        }
    }

    /// Moves the entry at `index` one place up (`-1`) or down (`1`).
    pub fn move_at(&mut self, index: usize, offset: isize) {
        let Some(target) = index.checked_add_signed(offset) else { return };
        if index < self.items.len() && target < self.items.len() {
            self.items.swap(index, target);
        }
    }

    pub fn set_enabled(&mut self, enabled: bool, index: usize) {
        if let Some(Value::Object(rule)) = self.items.get_mut(index) {
            rule.insert("enabled".into(), Value::Bool(enabled));
        }
    }

    /// The file text: the same root shape as the source, two-space indent.
    pub fn text(&self) -> String {
        let value = match &self.root {
            Some(root) => {
                let mut root = root.clone();
                root.insert("rules".into(), Value::Array(self.items.clone()));
                Value::Object(root)
            }
            None => Value::Array(self.items.clone()),
        };
        render(&value, "") + "\n"
    }
}

/// Keys written first, in this order, wherever they occur.
fn key_rank(key: &str) -> Option<usize> {
    const HEAD: [&str; 7] = ["rules", "id", "enabled", "when", "then", "cooldown", "altScreen"];
    const TAIL: [&str; 3] = ["profile", "title", "body"];
    HEAD.iter().chain(RuleCondition::ORDERED_KEYS.iter()).chain(TAIL.iter()).position(|k| *k == key)
}

fn render(value: &Value, indent: &str) -> String {
    let inner = format!("{indent}  ");
    match value {
        Value::Object(dict) if dict.is_empty() => "{}".into(),
        Value::Object(dict) => {
            let mut keys: Vec<&String> = dict.keys().collect();
            keys.sort_by(|a, b| match (key_rank(a), key_rank(b)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.cmp(b),
            });
            let lines: Vec<String> = keys
                .into_iter()
                .map(|key| format!("{inner}{}: {}", json::string_literal(key, false), render(&dict[key], &inner)))
                .collect();
            format!("{{\n{}\n{indent}}}", lines.join(",\n"))
        }
        Value::Array(list) if list.is_empty() => "[]".into(),
        Value::Array(list) => {
            let lines: Vec<String> = list.iter().map(|item| format!("{inner}{}", render(item, &inner))).collect();
            format!("[\n{}\n{indent}]", lines.join(",\n"))
        }
        scalar => json::compact(scalar, false, false),
    }
}
