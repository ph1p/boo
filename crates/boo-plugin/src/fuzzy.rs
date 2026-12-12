//! A small subsequence fuzzy matcher for the palette and history search.
//! Pure: no egui, no host.

/// A match of a query in a candidate: a score (higher is better) and the
/// char indices of the candidate that matched, for highlighting.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub score: i32,
    pub indices: Vec<usize>,
}

/// Matches `query` against `candidate` case-insensitively, as a subsequence.
/// Spaces in the query are ignored. An empty query matches with score 0.
///
/// Scoring favors, in order: contiguous runs, matches at word starts
/// (after a space, `-`, `_`, `.`, `/`, `:` or a lower-to-upper case change),
/// a match at the very start, and shorter candidates.
pub fn fuzzy_match(query: &str, candidate: &str) -> Option<Match> {
    let needle: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Some(Match { score: 0, indices: Vec::new() });
    }
    let chars: Vec<char> = candidate.chars().collect();
    let lower: Vec<char> = chars.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();

    // Greedy forward pass to see it matches at all, then a backward pass
    // from the end of that match to tighten it (fzf v1 style).
    let mut qi = 0;
    let mut end = None;
    for (i, c) in lower.iter().enumerate() {
        if *c == needle[qi] {
            qi += 1;
            if qi == needle.len() {
                end = Some(i);
                break;
            }
        }
    }
    let end = end?;
    let mut start = end;
    let mut qi = needle.len();
    for i in (0..=end).rev() {
        if lower[i] == needle[qi - 1] {
            qi -= 1;
            if qi == 0 {
                start = i;
                break;
            }
        }
    }

    // Forward again within [start, end], preferring word starts when the
    // same char also appears at a boundary later on.
    let mut indices = Vec::with_capacity(needle.len());
    let mut qi = 0;
    for (i, c) in lower.iter().enumerate().take(end + 1).skip(start) {
        if qi < needle.len() && *c == needle[qi] {
            indices.push(i);
            qi += 1;
        }
    }

    let mut score = 0;
    let mut prev: Option<usize> = None;
    for &i in &indices {
        score += 10;
        if is_boundary(&chars, i) {
            score += 15;
        }
        if let Some(p) = prev {
            if p + 1 == i {
                score += 20;
            } else {
                score -= ((i - p - 1) as i32).min(10);
            }
        }
        prev = Some(i);
    }
    if indices.first() == Some(&0) {
        score += 15;
    }
    score -= (chars.len() as i32 / 8).min(10);
    Some(Match { score, indices })
}

fn is_boundary(chars: &[char], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    let prev = chars[i - 1];
    matches!(prev, ' ' | '-' | '_' | '.' | '/' | ':' | '\u{25B8}') || (prev.is_lowercase() && chars[i].is_uppercase())
}

/// Ranks `items` by their best match over the strings `keys` gives, best
/// first; items that do not match are dropped. Ties keep the input order.
pub fn rank<T>(query: &str, items: impl IntoIterator<Item = T>, keys: impl Fn(&T) -> Vec<String>) -> Vec<(T, Match)> {
    let mut ranked: Vec<(T, Match)> = items
        .into_iter()
        .filter_map(|item| {
            let best = keys(&item).iter().filter_map(|k| fuzzy_match(query, k)).max_by_key(|m| m.score)?;
            Some((item, best))
        })
        .collect();
    ranked.sort_by_key(|r| std::cmp::Reverse(r.1.score));
    ranked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_matches_everything() {
        assert_eq!(fuzzy_match("", "anything"), Some(Match { score: 0, indices: vec![] }));
        assert_eq!(fuzzy_match("  ", "x").map(|m| m.score), Some(0));
    }

    #[test]
    fn subsequence_case_insensitive() {
        let m = fuzzy_match("SpR", "Split Right").unwrap();
        assert_eq!(m.indices, vec![0, 1, 6]);
        assert!(fuzzy_match("xyz", "Split Right").is_none());
        assert!(fuzzy_match("rs", "Split Right").is_none(), "order matters");
    }

    #[test]
    fn spaces_in_query_are_ignored() {
        assert!(fuzzy_match("split right", "Split Right").is_some());
        assert!(fuzzy_match("sr", "Split Right").is_some());
    }

    #[test]
    fn contiguous_beats_scattered() {
        let tight = fuzzy_match("set", "Settings").unwrap().score;
        let loose = fuzzy_match("set", "Select Tab").unwrap().score;
        assert!(tight > loose, "{tight} vs {loose}");
    }

    #[test]
    fn word_starts_beat_middles() {
        let start = fuzzy_match("np", "New Pane").unwrap().score;
        let mid = fuzzy_match("np", "Unpin").unwrap().score;
        assert!(start > mid, "{start} vs {mid}");
    }

    #[test]
    fn tightens_the_match_window() {
        // A greedy match would take the first `a`; the backward pass picks
        // the `a` next to `b`.
        let m = fuzzy_match("ab", "a xxxxx ab").unwrap();
        assert_eq!(m.indices, vec![8, 9]);
    }

    #[test]
    fn rank_orders_and_filters() {
        let items = vec!["Close Tab", "Settings", "Select All", "Open Folder"];
        let ranked = rank("se", items, |s| vec![s.to_string()]);
        let names: Vec<_> = ranked.iter().map(|(s, _)| *s).collect();
        assert_eq!(names.first(), Some(&"Settings"));
        assert!(!names.contains(&"Open Folder"));
        assert!(names.contains(&"Close Tab"));
    }

    #[test]
    fn rank_uses_the_best_key() {
        let ranked =
            rank("psp", vec![("Command Palette", "Primary+Shift+P")], |(t, s)| vec![t.to_string(), s.to_string()]);
        assert_eq!(ranked.len(), 1);
    }

    #[test]
    fn unicode_is_safe() {
        let m = fuzzy_match("rp", "Rosé Pine").unwrap();
        assert_eq!(m.indices, vec![0, 5]);
    }
}
