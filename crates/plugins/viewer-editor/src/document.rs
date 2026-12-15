//! A text file open in an editor tab: a rope buffer with its selections and
//! undo history, the saved copy, and the reasons it cannot be edited. Pure
//! apart from the file reads and writes.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use ropey::Rope;

use crate::selection::{normalize, Sel};

/// Files larger than this open read-only in the editor's place.
pub const MAX_EDIT_BYTES: u64 = 4 * 1024 * 1024;

/// Typing or deleting pauses longer than this start a new undo step.
pub const BURST_GAP: Duration = Duration::from_millis(1000);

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

/// A replacement of a char range (insertion when the range is empty).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

impl Edit {
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Self {
        Self { range, text: text.into() }
    }

    fn inserted(&self) -> usize {
        self.text.chars().count()
    }
}

/// What kind of edit this is: only typing and deleting merge into one undo
/// step, and only with their own kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Deleting,
    Other,
}

/// One applied replacement, enough to undo and redo it.
#[derive(Clone, Debug)]
struct Change {
    at: usize,
    removed: String,
    inserted: String,
}

/// An undo step: the changes in the order they were applied.
#[derive(Clone, Debug)]
struct Group {
    changes: Vec<Change>,
    before: Vec<Sel>,
    before_primary: usize,
    after: Vec<Sel>,
    after_primary: usize,
    kind: EditKind,
    last_edit: Instant,
}

/// Where `pos` lands once `edits` (ascending, disjoint) are applied. A
/// position inside a replaced range goes to the end of its new text; one at
/// an insertion point goes after it.
pub fn map_pos(pos: usize, edits: &[Edit]) -> usize {
    let mut delta: isize = 0;
    for edit in edits {
        if pos < edit.range.start {
            break;
        }
        if pos < edit.range.end {
            return (edit.range.start as isize + delta) as usize + edit.inserted();
        }
        delta += edit.inserted() as isize - edit.range.len() as isize;
    }
    (pos as isize + delta) as usize
}

pub struct Document {
    pub path: PathBuf,
    rope: Rope,
    sels: Vec<Sel>,
    primary: usize,
    pub blocked: Option<String>,
    /// Modification time of the file as last read or written.
    pub modified: Option<SystemTime>,
    /// The file changed on disk while the buffer had edits.
    pub conflict: bool,
    /// Counts every change of the text, for caches.
    version: u64,
    undo: Vec<Group>,
    redo: Vec<Group>,
    /// How many undo steps the saved text is after, `None` once it is gone
    /// from the history.
    saved_depth: Option<usize>,
    /// What one indent level is: a tab or spaces.
    pub indent: String,
    /// The indent unit the text itself uses, when it shows one.
    pub detected_indent: Option<String>,
}

impl Document {
    pub fn new(path: PathBuf, loaded: Loaded) -> Self {
        let rope = Rope::from_str(&loaded.text);
        let detected_indent = detect_indent(&rope, &path);
        Self {
            path,
            rope,
            sels: vec![Sel::cursor(0)],
            primary: 0,
            blocked: loaded.blocked,
            modified: loaded.modified,
            conflict: false,
            version: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            saved_depth: Some(0),
            indent: detected_indent.clone().unwrap_or_else(|| "    ".into()),
            detected_indent,
        }
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    /// The line `pos` is on (zero-based).
    pub fn line_of(&self, pos: usize) -> usize {
        self.rope.char_to_line(pos.min(self.len_chars()))
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_char(line.min(self.line_count() - 1))
    }

    /// The end of `line` before its line break.
    pub fn line_end(&self, line: usize) -> usize {
        let line = line.min(self.line_count() - 1);
        let start = self.rope.line_to_char(line);
        if line + 1 >= self.line_count() {
            return self.len_chars();
        }
        let mut end = self.rope.line_to_char(line + 1) - 1;
        if end > start && self.rope.char(end - 1) == '\r' {
            end -= 1;
        }
        end
    }

    /// The text of `line` without its line break.
    pub fn line_text(&self, line: usize) -> String {
        self.rope.slice(self.line_start(line)..self.line_end(line)).to_string()
    }

    /// Zero-based column (in chars) of `pos`.
    pub fn column_of(&self, pos: usize) -> usize {
        pos - self.line_start(self.line_of(pos))
    }

    pub fn char_at(&self, pos: usize) -> Option<char> {
        (pos < self.len_chars()).then(|| self.rope.char(pos))
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        self.rope.slice(range).to_string()
    }

    /// The char offset of one-based `line` and `column`, clamped.
    pub fn offset_of(&self, line: i64, column: i64) -> usize {
        let line = (line.max(1) as usize - 1).min(self.line_count() - 1);
        let start = self.line_start(line);
        (start + (column.max(1) as usize - 1)).min(self.line_end(line))
    }

    pub fn sels(&self) -> &[Sel] {
        &self.sels
    }

    pub fn primary(&self) -> Sel {
        self.sels[self.primary.min(self.sels.len() - 1)]
    }

    pub fn primary_index(&self) -> usize {
        self.primary.min(self.sels.len() - 1)
    }

    /// One-based line and column of the primary cursor.
    pub fn cursor_line_column(&self) -> (usize, usize) {
        let head = self.primary().head;
        (self.line_of(head) + 1, self.column_of(head) + 1)
    }

    /// Replaces the selections; `primary` indexes `sels`.
    pub fn set_sels(&mut self, mut sels: Vec<Sel>, primary: usize) {
        if sels.is_empty() {
            sels.push(Sel::cursor(0));
        }
        let len = self.len_chars();
        for sel in &mut sels {
            sel.anchor = sel.anchor.min(len);
            sel.head = sel.head.min(len);
        }
        let primary = primary.min(sels.len() - 1);
        self.primary = normalize(&mut sels, primary);
        self.sels = sels;
    }

    /// A single selection; ends the current undo step.
    pub fn set_selection(&mut self, sel: Sel) {
        self.set_sels(vec![sel], 0);
        self.break_group();
    }

    /// The next edit starts a new undo step.
    pub fn break_group(&mut self) {
        if let Some(group) = self.undo.last_mut() {
            group.kind = EditKind::Other;
        }
    }

    pub fn is_editable(&self) -> bool {
        self.blocked.is_none()
    }

    /// Applies `edits` (ascending, disjoint, in current offsets) as one change
    /// and leaves `after` as the selections. Typing and deleting bursts merge
    /// into the previous undo step.
    pub fn edit(&mut self, edits: &[Edit], after: Vec<Sel>, kind: EditKind, now: Instant) {
        if self.blocked.is_some() {
            return;
        }
        let edits: Vec<&Edit> = edits.iter().filter(|e| !(e.range.is_empty() && e.text.is_empty())).collect();
        if edits.is_empty() {
            self.set_sels(after, self.primary);
            return;
        }
        let merge = kind != EditKind::Other
            && self
                .undo
                .last()
                .is_some_and(|g| g.kind == kind && now.saturating_duration_since(g.last_edit) <= BURST_GAP);
        let before = self.sels.clone();
        let before_primary = self.primary;

        let mut changes = Vec::with_capacity(edits.len());
        // Back to front, so the offsets of the edits still to come hold.
        for edit in edits.iter().rev() {
            let removed = self.rope.slice(edit.range.clone()).to_string();
            self.rope.remove(edit.range.clone());
            self.rope.insert(edit.range.start, &edit.text);
            changes.push(Change { at: edit.range.start, removed, inserted: edit.text.clone() });
        }
        self.version += 1;

        // The redo steps and any saved copy after this point are gone.
        self.redo.clear();
        if self.saved_depth.is_some_and(|d| d > self.undo.len() || (merge && d == self.undo.len())) {
            self.saved_depth = None;
        }
        self.set_sels(after, self.primary);
        if merge {
            if let Some(group) = self.undo.last_mut() {
                group.changes.extend(changes);
                group.after = self.sels.clone();
                group.after_primary = self.primary;
                group.last_edit = now;
                return;
            }
        }
        self.undo.push(Group {
            changes,
            before,
            before_primary,
            after: self.sels.clone(),
            after_primary: self.primary,
            kind,
            last_edit: now,
        });
    }

    fn replace_raw(&mut self, at: usize, remove: usize, insert: &str) {
        self.rope.remove(at..at + remove);
        self.rope.insert(at, insert);
    }

    pub fn undo(&mut self) -> bool {
        let Some(group) = self.undo.pop() else { return false };
        for change in group.changes.iter().rev() {
            self.replace_raw(change.at, change.inserted.chars().count(), &change.removed);
        }
        self.version += 1;
        self.set_sels(group.before.clone(), group.before_primary);
        self.redo.push(group);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(mut group) = self.redo.pop() else { return false };
        for change in &group.changes {
            self.replace_raw(change.at, change.removed.chars().count(), &change.inserted);
        }
        self.version += 1;
        self.set_sels(group.after.clone(), group.after_primary);
        group.kind = EditKind::Other;
        self.undo.push(group);
        true
    }

    pub fn dirty(&self) -> bool {
        self.blocked.is_none() && self.saved_depth != Some(self.undo.len())
    }

    /// Writes the text; a trailing newline is kept as typed.
    pub fn save(&mut self) -> Result<(), String> {
        if let Some(reason) = &self.blocked {
            return Err(reason.clone());
        }
        let file = std::fs::File::create(&self.path).map_err(|e| format!("Could not save: {e}"))?;
        let mut out = std::io::BufWriter::new(file);
        self.rope.write_to(&mut out).map_err(|e| format!("Could not save: {e}"))?;
        std::io::Write::flush(&mut out).map_err(|e| format!("Could not save: {e}"))?;
        self.saved_depth = Some(self.undo.len());
        self.break_group();
        self.modified = modified(&self.path);
        self.conflict = false;
        Ok(())
    }

    /// Tidies the text before a save, as one undo step: trims trailing
    /// blanks (`trim`), except on the lines in `keep`, and ends the text
    /// with a newline (`final_newline`). Returns whether anything changed.
    pub fn tidy(&mut self, trim: bool, final_newline: bool, keep: &[usize], now: Instant) -> bool {
        let mut edits = Vec::new();
        if trim {
            for line in 0..self.line_count() {
                if keep.contains(&line) {
                    continue;
                }
                let (start, end) = (self.line_start(line), self.line_end(line));
                let blanks = self.slice(start..end).chars().rev().take_while(|c| matches!(c, ' ' | '\t')).count();
                if blanks > 0 {
                    edits.push(Edit::new(end - blanks..end, ""));
                }
            }
        }
        // Selections keep their place before the added newline, so a cursor
        // at the end of the text stays on its line.
        let trims = edits.len();
        let len = self.len_chars();
        if final_newline && len > 0 && self.rope.char(len - 1) != '\n' {
            edits.push(Edit::new(len..len, "\n"));
        }
        if edits.is_empty() {
            return false;
        }
        let sels = self
            .sels
            .iter()
            .map(|s| Sel {
                anchor: map_pos(s.anchor, &edits[..trims]),
                head: map_pos(s.head, &edits[..trims]),
                goal: None,
            })
            .collect();
        self.edit(&edits, sels, EditKind::Other, now);
        true
    }

    /// The file on disk changed to `loaded`: take it unless there are edits,
    /// or `reload` is off. Returns whether the buffer was replaced.
    pub fn disk_changed(&mut self, loaded: Loaded, reload: bool) -> bool {
        if self.dirty() || !reload {
            self.conflict = true;
            self.modified = loaded.modified;
            return false;
        }
        self.replace_with(loaded);
        true
    }

    /// Drops the edits and takes `loaded`.
    pub fn revert(&mut self, loaded: Loaded) {
        self.replace_with(loaded);
    }

    fn replace_with(&mut self, loaded: Loaded) {
        let (sels, primary) = (self.sels.clone(), self.primary);
        let version = self.version + 1;
        *self = Self::new(std::mem::take(&mut self.path), loaded);
        self.version = version;
        self.set_sels(sels, primary);
    }
}

/// What one indent level is in this file: a tab when most indented lines
/// start with one, else 2 or 4 spaces by the smallest indent seen.
/// The indent unit of `rope`: a tab or two or four spaces; `None` when no
/// line is indented.
fn detect_indent(rope: &Rope, path: &Path) -> Option<String> {
    let (mut tabs, mut spaces, mut smallest) = (0usize, 0usize, usize::MAX);
    for line in rope.lines().take(400) {
        let mut chars = line.chars();
        match chars.next() {
            Some('\t') => tabs += 1,
            Some(' ') => {
                let width = 1 + chars.take_while(|c| *c == ' ').count();
                if width < line.len_chars().saturating_sub(1) {
                    spaces += 1;
                    smallest = smallest.min(width);
                }
            }
            _ => {}
        }
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let tabby = path.extension().is_some_and(|e| e == "go") || name == "Makefile";
    let unit = if tabs > spaces || (tabby && spaces == 0) {
        "\t"
    } else if spaces == 0 {
        return None;
    } else if smallest == 2 {
        "  "
    } else {
        "    "
    };
    Some(unit.into())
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

/// Byte ranges of `query` in `text`, case-insensitive for ASCII letters.
pub fn find_all(text: &str, query: &str) -> Vec<Range<usize>> {
    find_matches(text, query, false)
}

/// Byte ranges of `query` in `text`, without overlaps.
pub fn find_matches(text: &str, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let hay = text.as_bytes();
    let needle = query.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        let same = if case_sensitive {
            &hay[i..i + needle.len()] == needle
        } else {
            hay[i..i + needle.len()].eq_ignore_ascii_case(needle)
        };
        if same && text.is_char_boundary(i) {
            found.push(i..i + needle.len());
            i += needle.len();
        } else {
            i += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn doc(text: &str) -> Document {
        Document::new(
            PathBuf::from("/nonexistent/test.txt"),
            Loaded { text: text.into(), blocked: None, modified: None },
        )
    }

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
        let end = doc.len_chars();
        doc.edit(&[Edit::new(end..end, " world")], vec![Sel::cursor(11)], EditKind::Typing, Instant::now());
        assert!(doc.dirty());
        doc.save().unwrap();
        assert!(!doc.dirty());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello world");

        let fresh = dir.join("new.txt");
        let mut doc = Document::new(fresh.clone(), load(&fresh));
        doc.edit(&[Edit::new(0..0, "x")], vec![Sel::cursor(1)], EditKind::Typing, Instant::now());
        doc.save().unwrap();
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "x");

        let binary = dir.join("blob.bin");
        std::fs::write(&binary, [0u8, 1, 2]).unwrap();
        let mut doc = Document::new(binary.clone(), load(&binary));
        assert!(doc.blocked.is_some());
        doc.edit(&[Edit::new(0..0, "x")], vec![Sel::cursor(1)], EditKind::Typing, Instant::now());
        assert_eq!(doc.len_chars(), 0);
        assert!(!doc.dirty());
        assert!(doc.save().is_err());
        assert_eq!(std::fs::read(&binary).unwrap(), vec![0, 1, 2]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn disk_changes_reload_only_clean_buffers() {
        let loaded = |t: &str| Loaded { text: t.into(), blocked: None, modified: None };
        let mut doc = doc("a");
        assert!(doc.disk_changed(loaded("b"), true));
        assert_eq!(doc.text(), "b");
        doc.edit(&[Edit::new(1..1, "!")], vec![Sel::cursor(2)], EditKind::Typing, Instant::now());
        assert!(!doc.disk_changed(loaded("c"), true));
        assert!(doc.conflict);
        assert_eq!(doc.text(), "b!");
        doc.revert(loaded("c"));
        assert_eq!(doc.text(), "c");
        assert!(!doc.conflict && !doc.dirty());
        assert_eq!(doc.path, PathBuf::from("/nonexistent/test.txt"));
        // With reloading off, even a clean buffer only flags the change.
        let mut clean = doc;
        assert!(!clean.disk_changed(loaded("d"), false));
        assert!(clean.conflict);
        assert_eq!(clean.text(), "c");
    }

    #[test]
    fn tidy_trims_and_ends_with_a_newline_in_one_undo_step() {
        let mut d = doc("a  \nb\t\n  c  ");
        d.set_selection(Sel::cursor(d.len_chars()));
        assert!(d.tidy(true, true, &[1], Instant::now()));
        assert_eq!(d.text(), "a\nb\t\n  c\n");
        assert_eq!(d.primary().head, d.len_chars() - 1);
        assert!(d.tidy(true, true, &[], Instant::now()));
        assert_eq!(d.text(), "a\nb\n  c\n");
        d.undo();
        d.undo();
        assert_eq!(d.text(), "a  \nb\t\n  c  ");
        assert!(!doc("").tidy(false, true, &[], Instant::now()));
    }

    #[test]
    fn lines_and_columns() {
        let doc = doc("ab\r\ncdé\nf");
        assert_eq!(doc.line_count(), 3);
        assert_eq!(doc.line_end(0), 2);
        assert_eq!(doc.line_start(1), 4);
        assert_eq!(doc.line_text(1), "cdé");
        assert_eq!(doc.line_of(6), 1);
        assert_eq!(doc.column_of(6), 2);
        assert_eq!(doc.offset_of(2, 3), 6);
        assert_eq!(doc.offset_of(2, 99), 7);
        assert_eq!(doc.offset_of(9, 1), 8);
        let trailing = super::tests::doc("a\n");
        assert_eq!(trailing.line_count(), 2);
        assert_eq!(trailing.line_end(1), 2);
    }

    #[test]
    fn byte_positions() {
        let text = "ab\ncdé\nf";
        assert_eq!(line_column(text, 0), (1, 1));
        assert_eq!(line_column(text, 3), (2, 1));
        assert_eq!(line_column(text, 7), (2, 4));
        assert_eq!(line_column(text, 99), (3, 2));
    }

    #[test]
    fn edits_apply_together_and_map_positions() {
        let mut doc = doc("one two three");
        let edits = [Edit::new(0..3, "1"), Edit::new(4..7, "22"), Edit::new(8..8, ">")];
        assert_eq!(map_pos(5, &edits), 4);
        assert_eq!(map_pos(8, &edits), 6);
        assert_eq!(map_pos(13, &edits), 11);
        doc.edit(&edits, vec![Sel::cursor(0)], EditKind::Other, Instant::now());
        assert_eq!(doc.text(), "1 22 >three");
        assert!(doc.undo());
        assert_eq!(doc.text(), "one two three");
        assert!(doc.redo());
        assert_eq!(doc.text(), "1 22 >three");
    }

    #[test]
    fn undo_groups_bursts_by_kind_and_time() {
        let mut doc = doc("");
        let t0 = Instant::now();
        let type_char = |doc: &mut Document, c: &str, at: Instant| {
            let end = doc.len_chars();
            doc.edit(&[Edit::new(end..end, c)], vec![Sel::cursor(end + 1)], EditKind::Typing, at);
        };
        type_char(&mut doc, "a", t0);
        type_char(&mut doc, "b", t0 + Duration::from_millis(200));
        type_char(&mut doc, "c", t0 + Duration::from_millis(400));
        // A pause starts a new step.
        type_char(&mut doc, "d", t0 + Duration::from_millis(3000));
        // So does a delete.
        doc.edit(&[Edit::new(3..4, "")], vec![Sel::cursor(3)], EditKind::Deleting, t0 + Duration::from_millis(3100));
        assert_eq!(doc.text(), "abc");
        assert!(doc.undo());
        assert_eq!(doc.text(), "abcd");
        assert!(doc.undo());
        assert_eq!(doc.text(), "abc");
        assert!(doc.undo());
        assert_eq!(doc.text(), "");
        assert!(!doc.undo());
        assert!(doc.redo() && doc.redo() && doc.redo());
        assert_eq!(doc.text(), "abc");
        assert!(!doc.redo());
    }

    #[test]
    fn moving_the_cursor_ends_a_burst() {
        let mut doc = doc("");
        let t0 = Instant::now();
        doc.edit(&[Edit::new(0..0, "a")], vec![Sel::cursor(1)], EditKind::Typing, t0);
        doc.set_selection(Sel::cursor(0));
        doc.edit(&[Edit::new(0..0, "b")], vec![Sel::cursor(1)], EditKind::Typing, t0);
        assert_eq!(doc.text(), "ba");
        doc.undo();
        assert_eq!(doc.text(), "a");
        assert_eq!(doc.primary(), Sel::cursor(0));
    }

    #[test]
    fn dirty_follows_the_saved_point_through_undo() {
        let dir = temp_dir("dirty");
        let file = dir.join("a.txt");
        std::fs::write(&file, "x").unwrap();
        let mut doc = Document::new(file, load(&dir.join("a.txt")));
        let t0 = Instant::now();
        doc.edit(&[Edit::new(1..1, "y")], vec![Sel::cursor(2)], EditKind::Typing, t0);
        assert!(doc.dirty());
        doc.undo();
        assert!(!doc.dirty());
        doc.redo();
        assert!(doc.dirty());
        doc.save().unwrap();
        assert!(!doc.dirty());
        // Typing on after the save does not merge into the saved step.
        doc.edit(&[Edit::new(2..2, "z")], vec![Sel::cursor(3)], EditKind::Typing, t0);
        assert!(doc.dirty());
        doc.undo();
        assert!(!doc.dirty());
        assert_eq!(doc.text(), "xy");
        // A new edit after undoing past the save point can never be clean.
        doc.undo();
        doc.edit(&[Edit::new(1..1, "q")], vec![Sel::cursor(2)], EditKind::Other, t0);
        assert!(doc.dirty());
        doc.undo();
        assert!(doc.dirty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn detects_the_indent_unit() {
        assert_eq!(doc("a\n  b\n  c\n").indent, "  ");
        assert_eq!(doc("a\n    b\n").indent, "    ");
        assert_eq!(doc("a\n\tb\n\tc\n").indent, "\t");
        assert_eq!(doc("plain").indent, "    ");
        assert_eq!(doc("plain").detected_indent, None);
        assert_eq!(doc("a\n\tb\n").detected_indent.as_deref(), Some("\t"));
    }

    #[test]
    fn find_wraps_and_respects_case() {
        let text = "Foo bar foo baz FOO";
        assert_eq!(find_all(text, "foo"), vec![0..3, 8..11, 16..19]);
        assert_eq!(find_matches(text, "foo", true), vec![8..11]);
        assert!(find_all(text, "").is_empty());
        assert_eq!(find_all("ééé", "é"), vec![0..2, 2..4, 4..6]);
    }
}
