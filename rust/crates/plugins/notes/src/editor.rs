//! The open note's text: autosaves shortly after the last edit, and reloads
//! when the file changes on disk while nothing is unsaved.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::store;

/// Saves this long after the last keystroke.
pub const AUTOSAVE_AFTER: Duration = Duration::from_millis(700);

pub struct NoteEditor {
    path: PathBuf,
    /// What the text field edits.
    pub text: String,
    saved: String,
    modified: Option<SystemTime>,
    edited: Option<Instant>,
}

impl NoteEditor {
    /// Loads `path`; a missing file is an empty note (written on first edit).
    pub fn open(path: PathBuf) -> Self {
        let text = fs::read_to_string(&path).unwrap_or_default();
        let modified = store::modified(&path);
        Self { path, saved: text.clone(), text, modified, edited: None }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_dirty(&self) -> bool {
        self.text != self.saved
    }

    /// Call after the text field changed the text.
    pub fn edited(&mut self, now: Instant) {
        self.edited = Some(now);
    }

    /// Saves when the last edit is [`AUTOSAVE_AFTER`] old. Returns whether
    /// it saved.
    pub fn tick(&mut self, now: Instant) -> io::Result<bool> {
        if !self.is_dirty() || self.edited.is_some_and(|t| now.duration_since(t) < AUTOSAVE_AFTER) {
            return Ok(false);
        }
        self.save().map(|_| true)
    }

    /// Writes unsaved text now.
    pub fn save(&mut self) -> io::Result<()> {
        if !self.is_dirty() {
            return Ok(());
        }
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        store::write_atomic(&self.path, self.text.as_bytes())?;
        self.saved = self.text.clone();
        self.modified = store::modified(&self.path);
        self.edited = None;
        Ok(())
    }

    /// Reloads when another writer changed the file and nothing is unsaved.
    /// Returns whether it did.
    pub fn reload_if_changed(&mut self) -> bool {
        if self.is_dirty() {
            return false;
        }
        let modified = store::modified(&self.path);
        if modified == self.modified {
            return false;
        }
        self.modified = modified;
        let text = fs::read_to_string(&self.path).unwrap_or_default();
        let changed = text != self.text;
        self.saved = text.clone();
        self.text = text;
        changed
    }
}

/// Char index of the start of 1-based `line` in `text` (its end when the
/// text has fewer lines).
pub fn line_start(text: &str, line: usize) -> usize {
    if line <= 1 {
        return 0;
    }
    let mut seen = 1;
    for (i, c) in text.chars().enumerate() {
        if c == '\n' {
            seen += 1;
            if seen == line {
                return i + 1;
            }
        }
    }
    text.chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_note() -> PathBuf {
        std::env::temp_dir().join(format!("boo-notes-editor-{}", boo_plugin::Id::new())).join("n.md")
    }

    #[test]
    fn autosaves_after_pause_only() {
        let path = temp_note();
        let mut editor = NoteEditor::open(path.clone());
        assert_eq!(editor.text, "");
        let t0 = Instant::now();
        assert!(!editor.tick(t0).unwrap(), "nothing to save");
        assert!(!path.exists(), "an untouched note is not created");
        editor.text.push_str("hello");
        editor.edited(t0);
        assert!(!editor.tick(t0 + Duration::from_millis(100)).unwrap());
        assert!(editor.tick(t0 + AUTOSAVE_AFTER).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "hello");
        assert!(!editor.is_dirty());
        fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn reloads_outside_changes_unless_dirty() {
        let path = temp_note();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "one").unwrap();
        let mut editor = NoteEditor::open(path.clone());
        let later = SystemTime::now() + Duration::from_secs(5);
        fs::write(&path, "two").unwrap();
        fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        assert!(editor.reload_if_changed());
        assert_eq!(editor.text, "two");
        assert!(!editor.reload_if_changed());

        editor.text = "mine".into();
        fs::write(&path, "three").unwrap();
        fs::File::options().write(true).open(&path).unwrap().set_modified(later + Duration::from_secs(5)).unwrap();
        assert!(!editor.reload_if_changed(), "unsaved edits win");
        editor.save().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "mine");
        fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn line_starts() {
        let text = "ab\nçd\n\nx";
        assert_eq!(line_start(text, 1), 0);
        assert_eq!(line_start(text, 2), 3);
        assert_eq!(line_start(text, 3), 6);
        assert_eq!(line_start(text, 4), 7);
        assert_eq!(line_start(text, 9), 8);
    }
}
