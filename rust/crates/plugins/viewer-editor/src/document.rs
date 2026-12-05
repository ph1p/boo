//! A text file open in an editor tab: its text, the saved copy, and the
//! reasons it cannot be edited. Pure apart from the file reads and writes.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Files larger than this open read-only in the editor's place: an egui text
/// field re-lays out the whole text on every edit.
pub const MAX_EDIT_BYTES: u64 = 4 * 1024 * 1024;

/// What a load of a file returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub text: String,
    /// Why the file cannot be edited here (binary, too large, unreadable).
    pub blocked: Option<String>,
    pub modified: Option<SystemTime>,
}

/// Reads `path`; a missing file loads empty and is created on save.
pub fn load(path: &Path) -> Loaded {
    let blocked = |reason: String| Loaded { text: String::new(), blocked: Some(reason), modified: None };
    let meta = match std::fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Loaded { text: String::new(), blocked: None, modified: None }
        }
        Err(error) => return blocked(format!("Cannot open this file: {error}")),
        Ok(meta) => meta,
    };
    if meta.is_dir() {
        return blocked("This is a folder.".into());
    }
    if meta.len() > MAX_EDIT_BYTES {
        return blocked(format!("This file is too large to edit here ({} MB).", meta.len() / (1024 * 1024)));
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => return blocked(format!("Cannot open this file: {error}")),
    };
    if bytes.contains(&0) {
        return blocked("This is a binary file.".into());
    }
    match String::from_utf8(bytes) {
        Ok(text) => Loaded { text, blocked: None, modified: meta.modified().ok() },
        Err(_) => blocked("This file is not UTF-8 text.".into()),
    }
}

/// The modification time of `path`, `None` when it is gone.
pub fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

pub struct Document {
    pub path: PathBuf,
    pub text: String,
    saved: String,
    pub blocked: Option<String>,
    /// Modification time of the file as last read or written.
    pub modified: Option<SystemTime>,
    /// The file changed on disk while the buffer had edits.
    pub conflict: bool,
}

impl Document {
    pub fn new(path: PathBuf, loaded: Loaded) -> Self {
        Self {
            path,
            saved: loaded.text.clone(),
            text: loaded.text,
            blocked: loaded.blocked,
            modified: loaded.modified,
            conflict: false,
        }
    }

    pub fn dirty(&self) -> bool {
        self.blocked.is_none() && self.text != self.saved
    }

    /// Writes the text; a trailing newline is kept as typed.
    pub fn save(&mut self) -> Result<(), String> {
        if let Some(reason) = &self.blocked {
            return Err(reason.clone());
        }
        std::fs::write(&self.path, &self.text).map_err(|e| format!("Could not save: {e}"))?;
        self.saved = self.text.clone();
        self.modified = modified(&self.path);
        self.conflict = false;
        Ok(())
    }

    /// The file on disk changed to `loaded`: take it unless there are edits.
    /// Returns whether the buffer was replaced.
    pub fn disk_changed(&mut self, loaded: Loaded) -> bool {
        if self.dirty() {
            self.conflict = true;
            self.modified = loaded.modified;
            return false;
        }
        *self = Self::new(std::mem::take(&mut self.path), loaded);
        true
    }

    /// Drops the edits and takes `loaded`.
    pub fn revert(&mut self, loaded: Loaded) {
        *self = Self::new(std::mem::take(&mut self.path), loaded);
    }
}

/// One-based line and column of byte `offset` in `text` (columns count chars).
pub fn line_column(text: &str, offset: usize) -> (usize, usize) {
    let offset = floor_char_boundary(text, offset.min(text.len()));
    let before = &text[..offset];
    let line = before.matches('\n').count() + 1;
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    (line, before[line_start..].chars().count() + 1)
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// Byte offset of the `index`-th char.
pub fn byte_offset(text: &str, index: usize) -> usize {
    text.char_indices().nth(index).map_or(text.len(), |(i, _)| i)
}

/// Char index of byte `offset`.
pub fn char_index(text: &str, offset: usize) -> usize {
    text[..floor_char_boundary(text, offset.min(text.len()))].chars().count()
}

/// Byte ranges of `query` in `text`, case-insensitive for ASCII letters.
pub fn find_all(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let hay = text.as_bytes();
    let needle = query.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if hay[i..i + needle.len()].eq_ignore_ascii_case(needle) && text.is_char_boundary(i) {
            found.push(i..i + needle.len());
            i += needle.len();
        } else {
            i += 1;
        }
    }
    found
}

/// The match to select next: the first starting at or after `from`
/// (forward) or the last ending before it (backward), wrapping around.
pub fn next_match(matches: &[std::ops::Range<usize>], from: usize, forward: bool) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    if forward {
        Some(matches.iter().position(|m| m.start >= from).unwrap_or(0))
    } else {
        Some(matches.iter().rposition(|m| m.end < from.max(1)).unwrap_or(matches.len() - 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-viewer-editor-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn loads_saves_and_refuses_binaries() {
        let dir = temp_dir("doc");
        let file = dir.join("notes.txt");
        std::fs::write(&file, "hello").unwrap();
        let mut doc = Document::new(file.clone(), load(&file));
        assert!(!doc.dirty());
        doc.text.push_str(" world");
        assert!(doc.dirty());
        doc.save().unwrap();
        assert!(!doc.dirty());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello world");

        let fresh = dir.join("new.txt");
        let mut doc = Document::new(fresh.clone(), load(&fresh));
        doc.text.push('x');
        doc.save().unwrap();
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "x");

        let binary = dir.join("blob.bin");
        std::fs::write(&binary, [0u8, 1, 2]).unwrap();
        let mut doc = Document::new(binary.clone(), load(&binary));
        assert!(doc.blocked.is_some());
        doc.text.push('x');
        assert!(!doc.dirty());
        assert!(doc.save().is_err());
        assert_eq!(std::fs::read(&binary).unwrap(), vec![0, 1, 2]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn disk_changes_reload_only_clean_buffers() {
        let path = PathBuf::from("/nonexistent/x");
        let loaded = |t: &str| Loaded { text: t.into(), blocked: None, modified: None };
        let mut doc = Document::new(path.clone(), loaded("a"));
        assert!(doc.disk_changed(loaded("b")));
        assert_eq!(doc.text, "b");
        doc.text.push('!');
        assert!(!doc.disk_changed(loaded("c")));
        assert!(doc.conflict);
        assert_eq!(doc.text, "b!");
        doc.revert(loaded("c"));
        assert_eq!(doc.text, "c");
        assert!(!doc.conflict && !doc.dirty());
        assert_eq!(doc.path, path);
    }

    #[test]
    fn positions() {
        let text = "ab\ncdé\nf";
        assert_eq!(line_column(text, 0), (1, 1));
        assert_eq!(line_column(text, 3), (2, 1));
        assert_eq!(line_column(text, 7), (2, 4));
        assert_eq!(line_column(text, 99), (3, 2));
        assert_eq!(byte_offset(text, 6), 7);
        assert_eq!(byte_offset(text, 7), 8);
        assert_eq!(char_index(text, 8), 7);
    }

    #[test]
    fn find_wraps_both_ways() {
        let text = "Foo bar foo baz FOO";
        let matches = find_all(text, "foo");
        assert_eq!(matches, vec![0..3, 8..11, 16..19]);
        assert_eq!(next_match(&matches, 1, true), Some(1));
        assert_eq!(next_match(&matches, 17, true), Some(0));
        assert_eq!(next_match(&matches, 8, false), Some(0));
        assert_eq!(next_match(&matches, 0, false), Some(2));
        assert!(find_all(text, "").is_empty());
        assert_eq!(find_all("ééé", "é"), vec![0..2, 2..4, 4..6]);
    }
}
