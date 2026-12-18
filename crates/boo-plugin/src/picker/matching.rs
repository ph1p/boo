use super::*;

/// An item that matched a query: which, its score and the matched chars of
/// its title and subtitle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hit {
    pub item: usize,
    pub score: i32,
    pub title: Vec<usize>,
    pub subtitle: Vec<usize>,
}

impl Hit {
    fn plain(item: usize) -> Self {
        Self { item, ..Self::default() }
    }
}

/// How well `query` matches `item`: the best of its title, its subtitle
/// (when [`Item::match_subtitle`]) and its keywords, plus its boost.
pub fn score(query: &str, index: usize, item: &Item) -> Option<Hit> {
    let mut best: Option<Hit> = fuzzy_match(query, &item.title).map(|m| Hit {
        item: index,
        score: m.score + TITLE_BONUS,
        title: m.indices,
        subtitle: Vec::new(),
    });
    if item.match_subtitle && !item.subtitle.is_empty() {
        // The folder and the name as one path, so `src/app` finds
        // `app.rs` in `src`.
        let split = item.subtitle.chars().count();
        let joined = format!("{}/{}", item.subtitle, item.title);
        if let Some(m) = fuzzy_match(query, &joined) {
            if best.as_ref().is_none_or(|b| m.score > b.score) {
                let (subtitle, title): (Vec<usize>, Vec<usize>) = m.indices.iter().partition(|i| **i < split);
                let title = title.into_iter().filter(|i| *i > split).map(|i| i - split - 1).collect();
                best = Some(Hit { item: index, score: m.score, title, subtitle });
            }
        }
    }
    if !item.keywords.is_empty() {
        if let Some(m) = fuzzy_match(query, &item.keywords) {
            let score = m.score - KEYWORD_PENALTY;
            if best.as_ref().is_none_or(|b| score > b.score) {
                best = Some(Hit { item: index, score, ..Hit::default() });
            }
        }
    }
    best.map(|mut hit| {
        hit.score += item.boost;
        hit
    })
}

/// The items to list for `query`, in order.
///
/// An empty query keeps every item: the recent ones first (by rank), then
/// the rest grouped by section in the order each section first appears.
/// A query keeps the matches, best first; equal scores go to the more
/// recent item, then keep the given order. `within` limits the scan to
/// earlier hits (see [`Picker`]'s incremental filtering).
pub fn filter(items: &[Item], query: &str, within: Option<&[usize]>) -> Vec<Hit> {
    if is_blank(query) {
        let mut recent: Vec<usize> = (0..items.len()).filter(|&i| items[i].recent.is_some()).collect();
        recent.sort_by_key(|&i| items[i].recent);
        let mut sections: Vec<&str> = Vec::new();
        for item in items.iter().filter(|item| item.recent.is_none()) {
            if !sections.contains(&item.section.as_str()) {
                sections.push(&item.section);
            }
        }
        let mut rest: Vec<usize> = (0..items.len()).filter(|&i| items[i].recent.is_none()).collect();
        rest.sort_by_key(|&i| sections.iter().position(|s| *s == items[i].section));
        return recent.into_iter().chain(rest).map(Hit::plain).collect();
    }
    let mut hits: Vec<Hit> = match within {
        Some(indices) => indices.iter().filter_map(|&i| score(query, i, items.get(i)?)).collect(),
        None => items.iter().enumerate().filter_map(|(i, item)| score(query, i, item)).collect(),
    };
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| {
                let ra = items[a.item].recent.unwrap_or(usize::MAX);
                let rb = items[b.item].recent.unwrap_or(usize::MAX);
                ra.cmp(&rb)
            })
            .then_with(|| a.item.cmp(&b.item))
    });
    hits
}

pub(super) fn is_blank(query: &str) -> bool {
    query.chars().all(char::is_whitespace)
}

/// Whether hits for `new` can be found among the hits for `old`: `new` adds
/// to `old`, so whatever matches `new` matched `old` (the matcher looks for
/// a subsequence and ignores spaces).
pub fn narrows(old: &str, new: &str) -> bool {
    !is_blank(old) && new.starts_with(old)
}
