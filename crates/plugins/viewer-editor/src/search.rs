//! Find and replace over the rope. Pure, like the commands, apart from the
//! process-wide list of recent queries.

use std::ops::Range;
use std::sync::Mutex;
use std::time::Instant;

use regex::{Regex, RegexBuilder};

use crate::document::{find_matches, map_pos, Document, Edit, EditKind};
use crate::selection::Sel;

/// Past this many matches the rest are not looked for.
pub const MAX_MATCHES: usize = 50_000;
/// How many recent queries the find field remembers.
const RECENT: usize = 50;

/// What to look for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    /// `text` is a regular expression; `$1` in the replacement names a group.
    pub regex: bool,
    /// Only look inside this char range.
    pub scope: Option<Range<usize>>,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Query {
    /// The compiled pattern of a regex query; `Ok(None)` for plain text.
    fn pattern(&self) -> Result<Option<Regex>, String> {
        if !self.regex {
            return Ok(None);
        }
        RegexBuilder::new(&self.text).case_insensitive(!self.case_sensitive).multi_line(true).build().map(Some).map_err(
            |e| match e {
                regex::Error::Syntax(text) => text.lines().last().unwrap_or("Invalid pattern").trim().to_string(),
                _ => "Pattern too big".into(),
            },
        )
    }
}

/// The char ranges of every match, ascending and disjoint, or what is wrong
/// with a regex.
pub fn find(doc: &Document, query: &Query) -> Result<Vec<Range<usize>>, String> {
    if query.text.is_empty() {
        return Ok(Vec::new());
    }
    let pattern = query.pattern()?;
    let text = doc.text();
    let scope = query.scope.as_ref().map_or(0..text.len(), |s| {
        let rope = doc.rope();
        rope.char_to_byte(s.start.min(rope.len_chars()))..rope.char_to_byte(s.end.min(rope.len_chars()))
    });
    let within = &text[..scope.end];
    let found: Box<dyn Iterator<Item = Range<usize>>> = match &pattern {
        // Empty matches (`^`, `a*`) select nothing, so they are left out.
        Some(re) => {
            Box::new(re.find_iter(within).map(|m| m.range()).filter(|r| !r.is_empty() && r.start >= scope.start))
        }
        None => Box::new(
            find_matches(&within[scope.start..], &query.text, query.case_sensitive)
                .into_iter()
                .map(|r| r.start + scope.start..r.end + scope.start),
        ),
    };
    let mut out = Vec::new();
    for bytes in found {
        if query.whole_word {
            let before = text[..bytes.start].chars().next_back();
            let after = text[bytes.end..].chars().next();
            if before.is_some_and(is_word) || after.is_some_and(is_word) {
                continue;
            }
        }
        out.push(doc.rope().byte_to_char(bytes.start)..doc.rope().byte_to_char(bytes.end));
        if out.len() >= MAX_MATCHES {
            break;
        }
    }
    Ok(out)
}

/// The text each of `matches` is replaced with: `with` itself, or for a
/// regex query `with` with `$1`, `${name}` and `$$` expanded.
pub fn replacements(doc: &Document, query: &Query, matches: &[Range<usize>], with: &str) -> Vec<String> {
    let Ok(Some(re)) = query.pattern() else { return vec![with.to_string(); matches.len()] };
    let text = doc.text();
    let rope = doc.rope();
    matches
        .iter()
        .map(|m| {
            let start = rope.char_to_byte(m.start);
            let mut out = String::new();
            match re.captures_at(&text, start).filter(|c| c.get(0).is_some_and(|g| g.start() == start)) {
                Some(caps) => caps.expand(with, &mut out),
                None => out.push_str(with),
            }
            out
        })
        .collect()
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

static HISTORY: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Puts `query` at the front of the recent queries, shared by every tab.
pub fn remember(query: &str) {
    if query.is_empty() {
        return;
    }
    let mut history = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
    history.retain(|q| q != query);
    history.insert(0, query.to_string());
    history.truncate(RECENT);
}

/// The recent queries, newest first.
pub fn history() -> Vec<String> {
    HISTORY.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

impl Document {
    /// Selects `range` as the only selection.
    pub fn select_range(&mut self, range: Range<usize>) {
        self.set_selection(Sel::new(range.start, range.end));
    }

    /// Replaces each of `matches` with the text of the same index in `with`,
    /// as one undo step.
    pub fn replace_matches(&mut self, matches: &[Range<usize>], with: &[String], now: Instant) {
        let edits: Vec<Edit> = matches.iter().zip(with).map(|(m, w)| Edit::new(m.clone(), w.as_str())).collect();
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

    fn found(d: &Document, q: &Query) -> Vec<Range<usize>> {
        find(d, q).expect("a valid query")
    }

    fn replace(d: &mut Document, q: &Query, matches: &[Range<usize>], with: &str) {
        let texts = replacements(d, q, matches, with);
        d.replace_matches(matches, &texts, Instant::now());
    }

    #[test]
    fn finds_in_char_offsets_with_options() {
        let d = doc("é Foo foo food\nFOO");
        assert_eq!(found(&d, &query("foo")), vec![2..5, 6..9, 10..13, 15..18]);
        assert_eq!(found(&d, &Query { case_sensitive: true, ..query("foo") }), vec![6..9, 10..13]);
        assert_eq!(found(&d, &Query { whole_word: true, ..query("foo") }), vec![2..5, 6..9, 15..18]);
        assert!(found(&d, &query("")).is_empty());
        assert!(found(&d, &query("zzz")).is_empty());
    }

    #[test]
    fn regex_queries_match_report_errors_and_skip_empty_matches() {
        let d = doc("é a1 b22\nc333");
        let re = |t: &str| Query { regex: true, ..query(t) };
        assert_eq!(found(&d, &re(r"\d+")), vec![3..4, 6..8, 10..13]);
        // `\w` is Unicode: é counts.
        assert_eq!(found(&d, &re(r"^\w")), vec![0..1, 9..10]);
        assert_eq!(found(&d, &Query { case_sensitive: true, ..re("C") }), Vec::<Range<usize>>::new());
        assert_eq!(found(&d, &re("C")), vec![9..10]);
        assert!(found(&d, &re("x*")).is_empty());
        assert!(find(&d, &re("(a")).is_err());
    }

    #[test]
    fn a_scope_limits_the_matches() {
        let d = doc("foo foo foo");
        let scoped = Query { scope: Some(2..9), ..query("foo") };
        assert_eq!(found(&d, &scoped), vec![4..7]);
        let regex = Query { regex: true, scope: Some(4..11), ..query("fo+") };
        assert_eq!(found(&d, &regex), vec![4..7, 8..11]);
    }

    #[test]
    fn regex_replacements_expand_groups() {
        let mut d = doc("a=1, b=2");
        let q = Query { regex: true, ..query(r"(\w)=(\d)") };
        let matches = found(&d, &q);
        replace(&mut d, &q, &matches, "$2:$1");
        assert_eq!(d.text(), "1:a, 2:b");
    }

    #[test]
    fn history_keeps_recent_queries_newest_first_without_repeats() {
        remember("zz-one");
        remember("zz-two");
        remember("zz-one");
        remember("");
        let mine: Vec<String> = history().into_iter().filter(|q| q.starts_with("zz-")).collect();
        assert_eq!(mine, vec!["zz-one", "zz-two"]);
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
        let matches = found(&d, &query("foo"));
        replace(&mut d, &query("foo"), &matches, "quux");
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
        let matches = found(&d, &query("aa"));
        replace(&mut d, &query("aa"), &matches[..1], "b");
        assert_eq!(d.text(), "b aa");
        assert_eq!(found(&d, &query("aa")), vec![2..4]);
        replace(&mut d, &query("aa"), &[], "x");
        assert_eq!(d.text(), "b aa");
    }
}
