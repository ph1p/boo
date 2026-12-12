//! Find and replace over the rope. Pure, like the commands.

use std::ops::Range;
use std::time::Instant;

use crate::document::{find_matches, map_pos, Document, Edit, EditKind};
use crate::selection::Sel;

/// Past this many matches the rest are not looked for.
pub const MAX_MATCHES: usize = 50_000;

/// What to look for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The char ranges of every match, ascending and disjoint.
pub fn find(doc: &Document, query: &Query) -> Vec<Range<usize>> {
    if query.text.is_empty() {
        return Vec::new();
    }
    let text = doc.text();
    let mut found = Vec::new();
    for bytes in find_matches(&text, &query.text, query.case_sensitive) {
        if query.whole_word {
            let before = text[..bytes.start].chars().next_back();
            let after = text[bytes.end..].chars().next();
            if before.is_some_and(is_word) || after.is_some_and(is_word) {
                continue;
            }
        }
        found.push(doc.rope().byte_to_char(bytes.start)..doc.rope().byte_to_char(bytes.end));
        if found.len() >= MAX_MATCHES {
            break;
        }
    }
    found
}

/// The index of the match to go to: the first at or after `from` (forward)
/// or the last ending before it (backward), wrapping around.
pub fn next_match(matches: &[Range<usize>], from: usize, forward: bool) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    if forward {
        Some(matches.iter().position(|m| m.start >= from).unwrap_or(0))
    } else {
        Some(matches.iter().rposition(|m| m.end < from.max(1)).unwrap_or(matches.len() - 1))
    }
}

impl Document {
    /// Selects `range` as the only selection.
    pub fn select_range(&mut self, range: Range<usize>) {
        self.set_selection(Sel::new(range.start, range.end));
    }

    /// Replaces the given matches with `with`, as one undo step.
    pub fn replace_matches(&mut self, matches: &[Range<usize>], with: &str, now: Instant) {
        let edits: Vec<Edit> = matches.iter().map(|m| Edit::new(m.clone(), with)).collect();
        let after = self.sels().iter().map(|s| Sel::new(map_pos(s.anchor, &edits), map_pos(s.head, &edits))).collect();
        self.edit(&edits, after, EditKind::Other, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Loaded;
    use std::path::PathBuf;

    fn doc(text: &str) -> Document {
        Document::new(PathBuf::from("/nonexistent/t.txt"), Loaded { text: text.into(), blocked: None, modified: None })
    }

    fn query(text: &str) -> Query {
        Query { text: text.into(), ..Query::default() }
    }

    #[test]
    fn finds_in_char_offsets_with_options() {
        let d = doc("é Foo foo food\nFOO");
        assert_eq!(find(&d, &query("foo")), vec![2..5, 6..9, 10..13, 15..18]);
        assert_eq!(find(&d, &Query { case_sensitive: true, ..query("foo") }), vec![6..9, 10..13]);
        assert_eq!(find(&d, &Query { whole_word: true, ..query("foo") }), vec![2..5, 6..9, 15..18]);
        assert!(find(&d, &query("")).is_empty());
        assert!(find(&d, &query("zzz")).is_empty());
    }

    #[test]
    fn stepping_wraps_both_ways() {
        let matches = vec![0..3, 8..11, 16..19];
        assert_eq!(next_match(&matches, 1, true), Some(1));
        assert_eq!(next_match(&matches, 17, true), Some(0));
        assert_eq!(next_match(&matches, 8, false), Some(0));
        assert_eq!(next_match(&matches, 0, false), Some(2));
        assert_eq!(next_match(&[], 0, true), None);
    }

    #[test]
    fn replace_all_is_one_undo_step_and_keeps_the_cursor_in_place() {
        let mut d = doc("foo bar foo");
        d.set_selection(Sel::cursor(5));
        let matches = find(&d, &query("foo"));
        d.replace_matches(&matches, "quux", Instant::now());
        assert_eq!(d.text(), "quux bar quux");
        assert_eq!(d.primary(), Sel::cursor(6));
        d.undo();
        assert_eq!(d.text(), "foo bar foo");
        assert_eq!(d.primary(), Sel::cursor(5));
        assert!(!d.undo());
    }

    #[test]
    fn replace_one_then_the_next_match_shifts() {
        let mut d = doc("aa aa");
        let matches = find(&d, &query("aa"));
        d.replace_matches(&matches[..1], "b", Instant::now());
        assert_eq!(d.text(), "b aa");
        assert_eq!(find(&d, &query("aa")), vec![2..4]);
        d.replace_matches(&[], "x", Instant::now());
        assert_eq!(d.text(), "b aa");
    }
}
