use super::*;

fn titles(items: &[Item], hits: &[Hit]) -> Vec<String> {
    hits.iter().map(|hit| items[hit.item].title.clone()).collect()
}

fn sample() -> Vec<Item> {
    vec![
        Item::new("new", "New Tab").section("File").shortcut("\u{2318}T"),
        Item::new("close", "Close Tab").section("File").keywords("\u{2318}W"),
        Item::new("split", "Split Right").section("View"),
        Item::new("theme", "Toggle Theme").section("View").recent(1),
        Item::new("find", "Find").section("Edit").recent(0),
    ]
}

#[test]
fn empty_query_lists_recents_then_sections_in_order() {
    let items = sample();
    let hits = filter(&items, "", None);
    assert_eq!(titles(&items, &hits), ["Find", "Toggle Theme", "New Tab", "Close Tab", "Split Right"]);
    let rows = layout(&items, &hits, true);
    assert_eq!(
        rows,
        [
            Row::Header(RECENT.into()),
            Row::Item(0),
            Row::Item(1),
            Row::Header("File".into()),
            Row::Item(2),
            Row::Item(3),
            Row::Header("View".into()),
            Row::Item(4),
        ]
    );
}

#[test]
fn sections_interleaved_in_input_group_together() {
    let items = vec![
        Item::new("a", "a").section("One"),
        Item::new("b", "b").section("Two"),
        Item::new("c", "c").section("One"),
    ];
    let hits = filter(&items, "", None);
    assert_eq!(titles(&items, &hits), ["a", "c", "b"]);
}

#[test]
fn one_section_has_no_header() {
    let items = vec![Item::new("a", "a").section("Only"), Item::new("b", "b").section("Only")];
    let hits = filter(&items, "", None);
    assert_eq!(layout(&items, &hits, true), [Row::Item(0), Row::Item(1)]);
}

#[test]
fn query_drops_headers_and_ranks_by_score() {
    let items = sample();
    let hits = filter(&items, "tab", None);
    assert_eq!(titles(&items, &hits), ["New Tab", "Close Tab"]);
    assert_eq!(layout(&items, &hits, false), [Row::Item(0), Row::Item(1)]);
    // A prefix match beats a scattered one.
    let items = vec![Item::new("a", "src/main/foo.rs"), Item::new("b", "main.rs")];
    let hits = filter(&items, "main", None);
    assert_eq!(titles(&items, &hits), ["main.rs", "src/main/foo.rs"]);
}

#[test]
fn query_highlights_title_chars() {
    let items = sample();
    let hits = filter(&items, "spr", None);
    assert_eq!(titles(&items, &hits), ["Split Right"]);
    assert_eq!(hits[0].title, [0, 1, 6]);
}

#[test]
fn keywords_match_without_highlight_below_titles() {
    let items = sample();
    let hits = filter(&items, "\u{2318}W", None);
    assert_eq!(titles(&items, &hits), ["Close Tab"]);
    assert!(hits[0].title.is_empty());
}

#[test]
fn recent_breaks_ties() {
    let items = vec![Item::new("a", "Open"), Item::new("b", "Open").recent(3)];
    let hits = filter(&items, "open", None);
    assert_eq!(hits.iter().map(|h| h.item).collect::<Vec<_>>(), [1, 0]);
}

#[test]
fn boost_lifts_an_item() {
    let items = vec![Item::new("a", "make test"), Item::new("b", "make test --all").boost(40)];
    let hits = filter(&items, "make", None);
    assert_eq!(hits[0].item, 1);
}

#[test]
fn subtitle_matches_split_indices() {
    let items = vec![
        Item::new("a", "main.rs").subtitle("src").match_subtitle(),
        Item::new("b", "lib.rs").subtitle("crates/core").match_subtitle(),
    ];
    let hits = filter(&items, "srcmain", None);
    assert_eq!(titles(&items, &hits), ["main.rs"]);
    assert_eq!(hits[0].subtitle, [0, 1, 2]);
    assert_eq!(hits[0].title, [0, 1, 2, 3]);
    // The title alone still matches and wins over the joined path.
    let hits = filter(&items, "lib", None);
    assert_eq!(titles(&items, &hits), ["lib.rs"]);
    assert_eq!(hits[0].title, [0, 1, 2]);
    assert!(hits[0].subtitle.is_empty());
}

#[test]
fn subtitle_is_not_matched_unless_asked() {
    let items = vec![Item::new("a", "main.rs").subtitle("src")];
    assert!(filter(&items, "src", None).is_empty());
}

#[test]
fn narrowing_reuses_hits() {
    assert!(narrows("ma", "mak"));
    assert!(!narrows("mak", "ma"));
    assert!(!narrows("", "a"));
    assert!(!narrows("ab", "ac"));
    let items = sample();
    let all = filter(&items, "t", None);
    let within: Vec<usize> = all.iter().map(|h| h.item).collect();
    assert_eq!(filter(&items, "ta", Some(&within)), filter(&items, "ta", None));
}

#[test]
fn picker_filters_incrementally_and_keeps_selection_by_key() {
    let mut picker = Picker::new("test");
    picker.set_items(sample());
    assert_eq!(picker.listed().len(), 5);
    picker.set_query("t");
    let narrowed = picker.listed().len();
    picker.set_query("ta");
    assert!(picker.listed().len() <= narrowed);
    assert_eq!(picker.selected_item().map(|i| i.key.as_str()), Some("new"));
    picker.move_by(1, true);
    assert_eq!(picker.selected_item().map(|i| i.key.as_str()), Some("close"));
    // New items (a background load) keep the selected one.
    let mut more = sample();
    more.insert(0, Item::new("tab2", "Tab Two"));
    picker.set_items(more);
    assert_eq!(picker.selected_item().map(|i| i.key.as_str()), Some("close"));
    // Back to a shorter query: a full rescan.
    picker.set_query("");
    assert_eq!(picker.listed().len(), 6);
}

#[test]
fn moves_wrap_or_clamp() {
    let mut picker = Picker::new("test");
    picker.set_items(sample());
    picker.move_by(-1, true);
    assert_eq!(picker.selection(), 4);
    picker.move_by(1, true);
    assert_eq!(picker.selection(), 0);
    picker.move_by(10, false);
    assert_eq!(picker.selection(), 4);
    picker.move_by(-10, false);
    assert_eq!(picker.selection(), 0);
    let mut empty = Picker::new("empty");
    empty.move_by(1, true);
    assert_eq!(empty.selected_index(), None);
}

#[test]
fn visible_rows_cover_the_viewport_only() {
    let mut picker = Picker::new("test");
    picker.set_items((0..1000).map(|i| Item::new(i.to_string(), format!("item {i}"))).collect());
    let range = picker.visible(0.0, 5.0 * ROW_HEIGHT);
    assert_eq!(range, 0..5);
    let range = picker.visible(100.0 * ROW_HEIGHT + 4.0, 5.0 * ROW_HEIGHT);
    assert_eq!(range.start, 99);
    assert!(range.end <= 106);
}

#[test]
fn keycaps_split_labels() {
    assert_eq!(keycaps("\u{21E7}\u{2318}P"), ["\u{21E7}", "\u{2318}", "P"]);
    assert_eq!(keycaps("\u{2318}F5"), ["\u{2318}", "F5"]);
    assert_eq!(keycaps("Ctrl+Shift+P"), ["Ctrl", "Shift", "P"]);
    assert_eq!(keycaps("Ctrl++"), ["Ctrl", "+"]);
    assert_eq!(keycaps("Esc"), ["Esc"]);
    assert_eq!(keycaps("\u{21B5}"), ["\u{21B5}"]);
    assert!(keycaps("").is_empty());
}
