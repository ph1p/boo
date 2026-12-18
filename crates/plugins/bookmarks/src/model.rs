//! Bookmarks as data: the list, its JSON form and the edits on it. Pure;
//! the plugin stores the JSON in its settings.

use boo_plugin::serde_json::{json, Value};

/// The namespace of bookmarks made in a local terminal.
pub const LOCAL: &str = "local";

/// One bookmarked folder, in the shape Swift's `BookmarkService` saves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub id: String,
    pub name: String,
    pub path: String,
    /// An SF Symbol name; kept for the Swift app, not drawn here.
    pub icon: String,
    /// `local`, or `<kind>:<host>` for a remote session.
    pub namespace: String,
}

impl Bookmark {
    pub fn new(id: impl Into<String>, name: impl Into<String>, path: impl Into<String>, namespace: &str) -> Self {
        Self { id: id.into(), name: name.into(), path: path.into(), icon: "folder".into(), namespace: namespace.into() }
    }

    fn from_value(value: &Value) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(String::from);
        Some(Self {
            id: text("id")?,
            name: text("name")?,
            path: text("path")?,
            icon: text("icon").unwrap_or_else(|| "folder".into()),
            namespace: text("namespace").unwrap_or_else(|| LOCAL.into()),
        })
    }

    fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "path": self.path,
            "icon": self.icon,
            "namespace": self.namespace,
        })
    }
}

/// The last path component, used as a new bookmark's name.
pub fn default_name(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rsplit('/').next() {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => "/".to_string(),
    }
}

/// `path` with the home folder written as `~`.
pub fn abbreviate(path: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return path.to_string();
    }
    match path.strip_prefix(home) {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// Every bookmark, in the user's order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bookmarks {
    items: Vec<Bookmark>,
}

impl Bookmarks {
    /// Reads a JSON array; entries that do not parse are skipped. `None`
    /// when `value` is not an array.
    pub fn from_value(value: &Value) -> Option<Self> {
        let items = value.as_array()?.iter().filter_map(Bookmark::from_value).collect();
        Some(Self { items })
    }

    pub fn to_value(&self) -> Value {
        Value::Array(self.items.iter().map(Bookmark::to_value).collect())
    }

    pub fn all(&self) -> &[Bookmark] {
        &self.items
    }

    /// The bookmarks of one namespace, in order.
    pub fn in_namespace<'a>(&'a self, namespace: &'a str) -> impl Iterator<Item = &'a Bookmark> + 'a {
        self.items.iter().filter(move |b| b.namespace == namespace)
    }

    pub fn find(&self, path: &str, namespace: &str) -> Option<&Bookmark> {
        self.items.iter().find(|b| b.path == path && b.namespace == namespace)
    }

    pub fn contains(&self, path: &str, namespace: &str) -> bool {
        self.find(path, namespace).is_some()
    }

    /// Adds `path` named after its last component; nothing when it is
    /// already bookmarked in `namespace`. Returns whether it was added.
    pub fn add(&mut self, id: String, path: &str, namespace: &str) -> bool {
        if path.is_empty() || self.contains(path, namespace) {
            return false;
        }
        self.items.push(Bookmark::new(id, default_name(path), path, namespace));
        true
    }

    /// Adds `path`, or removes it when it is already bookmarked. Returns
    /// whether it is bookmarked afterwards.
    pub fn toggle(&mut self, id: String, path: &str, namespace: &str) -> bool {
        match self.find(path, namespace).map(|b| b.id.clone()) {
            Some(existing) => {
                self.remove(&existing);
                false
            }
            None => self.add(id, path, namespace),
        }
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|b| b.id != id);
        self.items.len() != before
    }

    /// Renames a bookmark; a blank name is refused.
    pub fn rename(&mut self, id: &str, name: &str) -> bool {
        let name = name.trim();
        match self.items.iter_mut().find(|b| b.id == id) {
            Some(b) if !name.is_empty() && b.name != name => {
                b.name = name.to_string();
                true
            }
            _ => false,
        }
    }

    /// Swaps a bookmark with its neighbor in the same namespace, `up`
    /// toward the start. Returns whether it moved.
    pub fn shift(&mut self, id: &str, up: bool) -> bool {
        let Some(at) = self.items.iter().position(|b| b.id == id) else { return false };
        let namespace = self.items[at].namespace.clone();
        let same = |b: &Bookmark| b.namespace == namespace;
        let other = if up {
            self.items[..at].iter().rposition(same)
        } else {
            self.items[at + 1..].iter().position(same).map(|i| at + 1 + i)
        };
        match other {
            Some(other) => {
                self.items.swap(at, other);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(b: &Bookmarks, ns: &str) -> Vec<String> {
        b.in_namespace(ns).map(|b| b.name.clone()).collect()
    }

    #[test]
    fn adds_once_per_namespace() {
        let mut b = Bookmarks::default();
        assert!(b.add("1".into(), "/Users/me/code", LOCAL));
        assert!(!b.add("2".into(), "/Users/me/code", LOCAL));
        assert!(b.add("3".into(), "/Users/me/code", "ssh:box"));
        assert!(!b.add("4".into(), "", LOCAL));
        assert_eq!(names(&b, LOCAL), ["code"]);
        assert_eq!(names(&b, "ssh:box"), ["code"]);
        assert_eq!(default_name("/"), "/");
        assert_eq!(default_name("/a/b/"), "b");
    }

    #[test]
    fn toggles_renames_and_removes() {
        let mut b = Bookmarks::default();
        assert!(b.toggle("1".into(), "/a", LOCAL));
        assert!(!b.toggle("2".into(), "/a", LOCAL));
        assert!(b.all().is_empty());
        b.add("1".into(), "/a", LOCAL);
        assert!(b.rename("1", "  Alpha "));
        assert!(!b.rename("1", " "));
        assert_eq!(b.all()[0].name, "Alpha");
        assert!(b.remove("1"));
        assert!(!b.remove("1"));
    }

    #[test]
    fn shifts_within_the_namespace() {
        let mut b = Bookmarks::default();
        b.add("1".into(), "/a", LOCAL);
        b.add("2".into(), "/r", "ssh:h");
        b.add("3".into(), "/b", LOCAL);
        assert!(b.shift("3", true));
        assert_eq!(names(&b, LOCAL), ["b", "a"]);
        assert_eq!(b.all()[1].namespace, "ssh:h", "the other namespace stays put");
        assert!(!b.shift("3", true));
        assert!(b.shift("3", false));
        assert!(!b.shift("3", false));
        assert!(!b.shift("missing", false));
    }

    #[test]
    fn json_round_trip_matches_swift() {
        let swift = json!([
            {"icon": "folder", "id": "A-1", "name": "code", "path": "/c"},
            {"icon": "star", "id": "B-2", "name": "box", "path": "/r", "namespace": "ssh:box"},
            {"id": "broken"}
        ]);
        let b = Bookmarks::from_value(&swift).unwrap();
        assert_eq!(b.all().len(), 2);
        assert_eq!(b.all()[0].namespace, LOCAL, "a missing namespace means local");
        assert_eq!(b.all()[1].icon, "star");
        assert_eq!(Bookmarks::from_value(&b.to_value()).unwrap(), b);
        assert!(Bookmarks::from_value(&json!({})).is_none());
    }

    #[test]
    fn abbreviates_home() {
        assert_eq!(abbreviate("/Users/me/x", "/Users/me"), "~/x");
        assert_eq!(abbreviate("/Users/me", "/Users/me/"), "~");
        assert_eq!(abbreviate("/Users/meow", "/Users/me"), "/Users/meow");
        assert_eq!(abbreviate("/x", ""), "/x");
    }
}
