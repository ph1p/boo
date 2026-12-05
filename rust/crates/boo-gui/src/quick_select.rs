//! Quick select: labels every URL, path, hash, IP and UUID in view so one can
//! be copied (or typed into the prompt) with a key or two, without the mouse
//! (Swift: `QuickSelect.swift`).
//!
//! This file is the pure logic: finding matches in the view's rows, giving
//! them labels and turning typed letters into a pick. [`view`] ties it to a
//! tab and draws it with egui.

pub mod view;

use std::sync::OnceLock;

use boo_term::WIDE_SPACER;
use regex::Regex;

/// One thing to offer, at a view row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub row: usize,
    /// First cell column and width in cells.
    pub column: usize,
    pub width: usize,
    pub text: String,
    pub label: String,
}

/// Ordered by precedence: an earlier pattern wins an overlap, so a URL is
/// never also offered as a path or a hash.
const PATTERNS: [&str; 6] = [
    // URLs, without trailing punctuation.
    r#"\b(?:https?|ftp|file|ssh)://[^\s<>"'`]+[^\s<>"'`.,;:!?)\]}]"#,
    // UUIDs.
    r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b",
    // Paths: absolute, `~/`, `./`, `../`, or relative with a slash.
    r"(?:~|\.{1,2})?(?:/[\w.@+-]+)+/?|\b[\w.@+-]+(?:/[\w.@+-]+)+/?",
    // IPv4, with an optional port.
    r"\b(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?\b",
    // Hex numbers.
    r"\b0x[0-9a-fA-F]{4,}\b",
    // Git hashes.
    r"\b[0-9a-f]{7,40}\b",
];

/// Home row first, so most picks are one easy key.
pub const ALPHABET: &str = "asdfjklghqwertyuiopzxcvbnm";

fn patterns() -> &'static [Regex] {
    static COMPILED: OnceLock<Vec<Regex>> = OnceLock::new();
    COMPILED.get_or_init(|| PATTERNS.iter().map(|p| Regex::new(p).expect("quick select pattern")).collect())
}

/// Labelled matches in the view's rows (one char per cell, [`WIDE_SPACER`]
/// after a wide char). Identical text shares a label; matches nearest the
/// bottom (the latest output) get labels first, and come first.
pub fn matches(rows: &[Vec<char>]) -> Vec<Match> {
    matches_marked(rows, &[])
}

/// [`matches`], with each row's combining marks (`(column, marks)`, as
/// `boo_term::Terminal::screen_row_marks` gives them) kept in the text, so a
/// path written with a combining accent is copied as written.
pub fn matches_marked(rows: &[Vec<char>], marks: &[Vec<(usize, Vec<char>)>]) -> Vec<Match> {
    let mut found = Vec::new();
    for (row, cells) in rows.iter().enumerate() {
        let (line, columns) = line_text(cells, marks.get(row).map_or(&[], Vec::as_slice));
        let column_at = |byte: usize| match columns.binary_search_by_key(&byte, |&(b, _)| b) {
            Ok(index) => columns[index].1,
            Err(_) => cells.len(),
        };
        let mut taken: Vec<(usize, usize)> = Vec::new();
        for regex in patterns() {
            for hit in regex.find_iter(&line) {
                let (start, end) = (hit.start(), hit.end());
                if taken.iter().any(|&(s, e)| start < e && s < end) || !worth_offering(hit.as_str()) {
                    continue;
                }
                taken.push((start, end));
                let column = column_at(start);
                found.push(Match {
                    row,
                    column,
                    width: column_at(end) - column,
                    text: hit.as_str().to_string(),
                    label: String::new(),
                });
            }
        }
    }
    found.sort_by_key(|m| std::cmp::Reverse((m.row, m.column)));

    let mut distinct: Vec<&str> = Vec::new();
    for m in &found {
        if !distinct.contains(&m.text.as_str()) {
            distinct.push(&m.text);
        }
    }
    let labels = labels(distinct.len());
    let label_of = |text: &str| distinct.iter().position(|d| *d == text).and_then(|i| labels.get(i)).cloned();
    let labelled: Vec<Option<String>> = found.iter().map(|m| label_of(&m.text)).collect();
    found.into_iter().zip(labelled).filter_map(|(m, label)| label.map(|label| Match { label, ..m })).collect()
}

/// The URL in row `cells` that covers `column`, for a Cmd+click.
pub fn url_at(cells: &[char], column: usize) -> Option<String> {
    url_span_at(cells, column).map(|(url, _)| url)
}

/// [`url_at`] with the columns the URL covers, for the Cmd+hover underline.
pub fn url_span_at(cells: &[char], column: usize) -> Option<(String, std::ops::Range<usize>)> {
    let (line, columns) = line_text(cells, &[]);
    let column_at = |byte: usize| columns.iter().find(|&&(b, _)| b >= byte).map_or(cells.len(), |&(_, c)| c);
    patterns()[0].find_iter(&line).find_map(|hit| {
        let span = column_at(hit.start())..column_at(hit.end());
        span.contains(&column).then(|| (hit.as_str().to_string(), span))
    })
}

/// A row's text without wide-char spacers, and `(byte offset, column)` of each char.
fn line_text(cells: &[char], marks: &[(usize, Vec<char>)]) -> (String, Vec<(usize, usize)>) {
    let mut text = String::with_capacity(cells.len());
    let mut columns = Vec::with_capacity(cells.len());
    for (column, &c) in cells.iter().enumerate() {
        if c == WIDE_SPACER {
            continue;
        }
        columns.push((text.len(), column));
        text.push(c);
        if let Some((_, extra)) = marks.iter().find(|(col, _)| *col == column) {
            text.extend(extra);
        }
    }
    (text, columns)
}

/// Prefix-free labels: single letters while they last, then pairs.
pub fn labels(count: usize) -> Vec<String> {
    if count <= ALPHABET.len() {
        return ALPHABET.chars().take(count).map(String::from).collect();
    }
    ALPHABET.chars().flat_map(|a| ALPHABET.chars().map(move |b| format!("{a}{b}"))).take(count).collect()
}

/// Drops hits that match but are useless: a bare `/`, plain numbers.
fn worth_offering(text: &str) -> bool {
    text.chars().count() >= 3
        && !text.chars().all(char::is_numeric)
        && !text.chars().all(|c| matches!(c, '/' | '.' | '~'))
}

/// A key as quick select sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Escape,
    Backspace,
    /// A typed letter; `shift` held asks to type the match instead of copying it.
    Letter {
        c: char,
        shift: bool,
    },
}

/// What a key asks of the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Cancel,
    /// Copy `text`, or with `insert` type it into the prompt.
    Pick {
        text: String,
        insert: bool,
    },
}

/// The matches on screen and the label letters typed so far.
#[derive(Clone, Debug)]
pub struct Picker {
    pub matches: Vec<Match>,
    typed: String,
}

impl Picker {
    pub fn new(matches: Vec<Match>) -> Self {
        Picker { matches, typed: String::new() }
    }

    /// Runs one key; keys that are not label letters are swallowed.
    pub fn handle(&mut self, input: Input) -> Outcome {
        let (c, shift) = match input {
            Input::Escape => return Outcome::Cancel,
            Input::Backspace => {
                if self.typed.pop().is_none() {
                    return Outcome::Cancel;
                }
                return Outcome::Stay;
            }
            Input::Letter { c, shift } if c.is_alphabetic() => (c, shift),
            Input::Letter { .. } => return Outcome::Stay,
        };
        self.typed.extend(c.to_lowercase());
        if let Some(exact) = self.matches.iter().find(|m| m.label == self.typed) {
            return Outcome::Pick { text: exact.text.clone(), insert: shift };
        }
        if !self.matches.iter().any(|m| m.label.starts_with(&self.typed)) {
            // No label starts like that: start over.
            self.typed.clear();
        }
        Outcome::Stay
    }

    /// Whether `m` still fits what was typed (the others are dimmed).
    pub fn is_candidate(&self, m: &Match) -> bool {
        m.label.starts_with(&self.typed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(lines: &[&str]) -> Vec<Vec<char>> {
        lines.iter().map(|line| line.chars().collect()).collect()
    }

    fn texts(lines: &[&str]) -> Vec<String> {
        matches(&rows(lines)).into_iter().map(|m| m.text).collect()
    }

    #[test]
    fn url_at_finds_the_link_under_the_column() {
        let cells: Vec<char> = "see https://example.com/a. ok".chars().collect();
        assert_eq!(url_at(&cells, 4).as_deref(), Some("https://example.com/a"));
        assert_eq!(url_at(&cells, 24).as_deref(), Some("https://example.com/a"));
        assert_eq!(url_at(&cells, 25), None);
        assert_eq!(url_at(&cells, 1), None);
    }

    #[test]
    fn url_span_counts_columns_past_wide_chars() {
        // A wide char takes two cells: its spacer is not part of the text.
        let mut cells: Vec<char> = vec!['日', WIDE_SPACER, ' '];
        cells.extend("https://a.io x".chars());
        let (url, span) = url_span_at(&cells, 5).unwrap();
        assert_eq!(url, "https://a.io");
        assert_eq!(span, 3..15);
        assert_eq!(url_span_at(&cells, 15), None);
        // A URL that runs to the end of the row.
        let cells: Vec<char> = "x https://a.io".chars().collect();
        assert_eq!(url_span_at(&cells, 13).map(|(_, span)| span), Some(2..14));
    }

    #[test]
    fn finds_url_without_trailing_punctuation() {
        assert_eq!(texts(&["see https://example.com/a?b=1."]), ["https://example.com/a?b=1"]);
    }

    #[test]
    fn url_is_not_also_a_path() {
        let found = matches(&rows(&["open https://boo.dev/docs/start now"]));
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].column, found[0].width), (5, 26));
    }

    #[test]
    fn finds_paths_hashes_ips_and_uuids() {
        let found = texts(&[
            "M Boo/Ghostty/View.swift ~/dev/boo",
            "commit 279ee82 from 192.168.1.20:8080 at 0xdeadbeef",
            "id 3f2504e0-4f89-11d3-9a0c-0305e82c3301",
        ]);
        for want in [
            "Boo/Ghostty/View.swift",
            "~/dev/boo",
            "279ee82",
            "192.168.1.20:8080",
            "0xdeadbeef",
            "3f2504e0-4f89-11d3-9a0c-0305e82c3301",
        ] {
            assert!(found.iter().any(|t| t == want), "{want} in {found:?}");
        }
    }

    #[test]
    fn ignores_plain_numbers_and_bare_slashes() {
        assert!(texts(&["total 1234567 / // ..."]).is_empty());
    }

    #[test]
    fn identical_text_shares_a_label_and_the_bottom_goes_first() {
        let found = matches(&rows(&["/tmp/a", "/tmp/b", "/tmp/a"]));
        let labels: Vec<&str> = found.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, ["a", "s", "a"]);
        assert_eq!(found.iter().map(|m| m.row).collect::<Vec<_>>(), [2, 1, 0]);
    }

    #[test]
    fn columns_count_wide_characters() {
        let cells = vec!['\u{65e5}', WIDE_SPACER, '\u{672c}', WIDE_SPACER, ' ', '/', 't', 'm', 'p', '/', 'x'];
        let found = matches(&[cells]);
        assert_eq!((found[0].column, found[0].width), (5, 6));
    }

    #[test]
    fn keeps_combining_marks_in_the_copied_text() {
        let cells: Vec<char> = "/tmp/cafe/x".chars().collect();
        let found = matches_marked(&[cells], &[vec![(8, vec!['\u{301}'])]]);
        assert_eq!(found[0].text, "/tmp/cafe\u{301}/x");
        assert_eq!((found[0].column, found[0].width), (0, 11));
    }

    #[test]
    fn labels_are_prefix_free() {
        let labels = labels(40);
        let mut unique = labels.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 40);
        for a in &labels {
            for b in &labels {
                assert!(a == b || !b.starts_with(a.as_str()), "{a} prefixes {b}");
            }
        }
        assert_eq!(super::labels(3), ["a", "s", "d"]);
    }

    #[test]
    fn typing_a_label_picks_and_shift_inserts() {
        let found = matches(&rows(&["/tmp/a /tmp/b"]));
        let letter = |c, shift| Input::Letter { c, shift };
        let mut picker = Picker::new(found.clone());
        assert_eq!(picker.handle(letter('a', false)), Outcome::Pick { text: "/tmp/b".into(), insert: false });
        let mut picker = Picker::new(found);
        assert_eq!(picker.handle(letter('S', true)), Outcome::Pick { text: "/tmp/a".into(), insert: true });
    }

    #[test]
    fn two_letter_labels_narrow_backspace_and_miss() {
        let lines: Vec<String> = (0..30).map(|i| format!("/tmp/file{i}")).collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut picker = Picker::new(matches(&rows(&lines)));
        let letter = |c| Input::Letter { c, shift: false };
        assert_eq!(picker.handle(letter('a')), Outcome::Stay);
        assert!(picker.matches.iter().filter(|m| picker.is_candidate(m)).count() == 26);
        assert_eq!(picker.handle(Input::Backspace), Outcome::Stay);
        assert_eq!(picker.handle(letter('s')), Outcome::Stay);
        assert_eq!(picker.handle(letter('a')), Outcome::Pick { text: "/tmp/file3".into(), insert: false });
        // `ms` has no label: typing starts over.
        assert_eq!(picker.handle(letter('m')), Outcome::Stay);
        assert_eq!(picker.handle(letter('m')), Outcome::Stay);
        assert!(picker.matches.iter().all(|m| picker.is_candidate(m)));
        assert_eq!(picker.handle(letter('1')), Outcome::Stay, "not a letter");
        assert_eq!(picker.handle(Input::Backspace), Outcome::Cancel, "nothing typed: leave");
        assert_eq!(picker.handle(Input::Escape), Outcome::Cancel);
    }
}
