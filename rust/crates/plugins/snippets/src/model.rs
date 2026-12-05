//! The snippet list and its file, `~/.boo/snippets.json` (Swift's
//! `SnippetService`): a pretty-printed JSON array with sorted keys.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use boo_plugin::serde_json::{self, Value};
use boo_plugin::Id;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snippet {
    /// An uppercase UUID, as Swift writes it.
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub description: String,
}

/// The snippets in their file. Every change saves at once.
pub struct SnippetStore {
    path: PathBuf,
    snippets: Vec<Snippet>,
    modified: Option<SystemTime>,
}

impl SnippetStore {
    /// Loads `path`; a missing or broken file is an empty list.
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let mut store = Self { path: path.into(), snippets: Vec::new(), modified: None };
        store.load();
        store
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn snippets(&self) -> &[Snippet] {
        &self.snippets
    }

    pub fn get(&self, id: &str) -> Option<&Snippet> {
        self.snippets.iter().find(|s| s.id == id)
    }

    fn load(&mut self) {
        self.modified = modified(&self.path);
        self.snippets =
            fs::read(&self.path).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default();
    }

    /// Reloads when another process (or the Swift app) wrote the file.
    /// Returns whether it did.
    pub fn reload_if_changed(&mut self) -> bool {
        if modified(&self.path) == self.modified {
            return false;
        }
        self.load();
        true
    }

    /// Adds a snippet at the end; returns its id. Values are trimmed.
    pub fn add(&mut self, name: &str, command: &str, description: &str) -> io::Result<String> {
        let snippet = Snippet {
            id: Id::new().to_string(),
            name: name.trim().to_string(),
            command: command.trim().to_string(),
            description: description.trim().to_string(),
        };
        let id = snippet.id.clone();
        self.snippets.push(snippet);
        self.save()?;
        Ok(id)
    }

    pub fn update(&mut self, id: &str, name: &str, command: &str, description: &str) -> io::Result<()> {
        if let Some(snippet) = self.snippets.iter_mut().find(|s| s.id == id) {
            snippet.name = name.trim().to_string();
            snippet.command = command.trim().to_string();
            snippet.description = description.trim().to_string();
            self.save()?;
        }
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> io::Result<()> {
        let before = self.snippets.len();
        self.snippets.retain(|s| s.id != id);
        if self.snippets.len() != before {
            self.save()?;
        }
        Ok(())
    }

    /// Moves the snippet at `from` to index `to`.
    pub fn move_item(&mut self, from: usize, to: usize) -> io::Result<()> {
        if from >= self.snippets.len() || from == to {
            return Ok(());
        }
        let snippet = self.snippets.remove(from);
        let to = to.min(self.snippets.len());
        self.snippets.insert(to, snippet);
        self.save()
    }

    fn save(&mut self) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let value = serde_json::to_value(&self.snippets).map_err(io::Error::other)?;
        fs::write(&self.path, swift_pretty(&value))?;
        self.modified = modified(&self.path);
        Ok(())
    }

    /// Indexes of the snippets whose name, command or description contains
    /// `query`, case-insensitive. All of them for an empty query.
    pub fn filter(&self, query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        self.snippets
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                query.is_empty()
                    || s.name.to_lowercase().contains(&query)
                    || s.command.to_lowercase().contains(&query)
                    || s.description.to_lowercase().contains(&query)
            })
            .map(|(i, _)| i)
            .collect()
    }
}

/// Whether a form may be saved: Swift requires a name and a command.
pub fn can_save(name: &str, command: &str) -> bool {
    !name.trim().is_empty() && !command.trim().is_empty()
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// JSON as Foundation's `JSONEncoder` writes it with `.prettyPrinted` and
/// `.sortedKeys`: two-space indent, `" : "` between key and value.
pub fn swift_pretty(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, 0);
    out
}

fn write_value(out: &mut String, value: &Value, depth: usize) {
    let pad = |out: &mut String, depth: usize| out.push_str(&"  ".repeat(depth));
    match value {
        Value::Array(items) if !items.is_empty() => {
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                pad(out, depth + 1);
                write_value(out, item, depth + 1);
                out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
            }
            pad(out, depth);
            out.push(']');
        }
        Value::Object(map) if !map.is_empty() => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push_str("{\n");
            for (i, key) in keys.iter().enumerate() {
                pad(out, depth + 1);
                out.push_str(&Value::from(key.as_str()).to_string());
                out.push_str(" : ");
                write_value(out, &map[key.as_str()], depth + 1);
                out.push_str(if i + 1 < keys.len() { ",\n" } else { "\n" });
            }
            pad(out, depth);
            out.push('}');
        }
        other => out.push_str(&other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-snippets-{}", Id::new()));
        dir.join("snippets.json")
    }

    #[test]
    fn missing_file_is_empty() {
        let store = SnippetStore::open(temp_file());
        assert!(store.snippets().is_empty());
    }

    #[test]
    fn reads_swift_file() {
        let path = temp_file();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"[
  {
    "command" : "du -sh",
    "description" : "",
    "id" : "3B8E6C9B-57C2-4006-9B9B-508EC8586BEB",
    "name" : "Folder size"
  }
]"#,
        )
        .unwrap();
        let store = SnippetStore::open(&path);
        assert_eq!(store.snippets().len(), 1);
        assert_eq!(store.snippets()[0].command, "du -sh");
        assert_eq!(store.snippets()[0].id, "3B8E6C9B-57C2-4006-9B9B-508EC8586BEB");
    }

    #[test]
    fn add_update_remove_move_persist() {
        let path = temp_file();
        let mut store = SnippetStore::open(&path);
        let a = store.add(" List ", " ls -la ", "").unwrap();
        let b = store.add("Disk", "df -h", "free space").unwrap();
        assert_eq!(a, a.to_uppercase());
        assert_eq!(store.snippets()[0].name, "List");
        assert_eq!(store.snippets()[0].command, "ls -la");

        store.update(&b, "Disk free", "df -h .", " here ").unwrap();
        store.move_item(1, 0).unwrap();
        let reread = SnippetStore::open(&path);
        assert_eq!(reread.snippets()[0].name, "Disk free");
        assert_eq!(reread.snippets()[0].description, "here");
        assert_eq!(reread.snippets()[1].id, a);

        store.remove(&a).unwrap();
        assert_eq!(SnippetStore::open(&path).snippets().len(), 1);
        fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn writes_sorted_pretty_json() {
        let path = temp_file();
        let mut store = SnippetStore::open(&path);
        store.add("n", "c", "d").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let command = text.find("\"command\" : \"c\"").unwrap();
        let description = text.find("\"description\"").unwrap();
        let id = text.find("\"id\"").unwrap();
        let name = text.find("\"name\"").unwrap();
        assert!(command < description && description < id && id < name);
        assert!(text.starts_with("[\n  {\n    \"command\""));
        fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn reloads_outside_writes() {
        let path = temp_file();
        let mut store = SnippetStore::open(&path);
        assert!(!store.reload_if_changed());
        let mut other = SnippetStore::open(&path);
        other.add("x", "echo x", "").unwrap();
        assert!(store.reload_if_changed());
        assert_eq!(store.snippets().len(), 1);
        fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn filter_matches_any_field() {
        let path = temp_file();
        let mut store = SnippetStore::open(&path);
        store.add("Folder size", "du -sh", "").unwrap();
        store.add("Ports", "lsof -i", "open sockets").unwrap();
        assert_eq!(store.filter(""), vec![0, 1]);
        assert_eq!(store.filter("DU"), vec![0]);
        assert_eq!(store.filter("sockets"), vec![1]);
        assert!(store.filter("zzz").is_empty());
        fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn save_needs_name_and_command() {
        assert!(can_save("a", "b"));
        assert!(!can_save(" ", "b"));
        assert!(!can_save("a", ""));
    }

    #[test]
    fn pretty_escapes_strings() {
        let value = serde_json::json!({"b": [1, "x\"y"], "a": {}});
        assert_eq!(swift_pretty(&value), "{\n  \"a\" : {},\n  \"b\" : [\n    1,\n    \"x\\\"y\"\n  ]\n}");
    }
}
