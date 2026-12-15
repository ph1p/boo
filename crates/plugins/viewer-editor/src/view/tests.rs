use super::*;

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
}

fn doc(text: &str) -> Document {
    Document::new(PathBuf::new(), Loaded { text: text.into(), blocked: None, modified: None })
}

#[test]
fn untitled_tabs_are_never_dirty_and_refuse_to_save() {
    let mut tab = EditorTab::new(None, (1, 1));
    tab.doc.as_mut().unwrap().type_text("x", Instant::now());
    assert!(!tab.dirty());
    assert!(tab.save().is_err());
}

#[test]
fn jumps_wait_for_the_text_and_hide_the_cursor_until_applied() {
    let mut tab = EditorTab::new(None, (1, 1));
    tab.doc = Some(doc("ab\ncdef"));
    assert_eq!(tab.saved_cursor(), Some((1, 1)));
    tab.jump(2, 3);
    assert_eq!(tab.select, Some(5..5));
    assert_eq!(tab.saved_cursor(), None);

    let mut pending = EditorTab::new(Some(PathBuf::from("/nowhere")), (4, 2));
    assert_eq!(pending.saved_cursor(), None);
    pending.jump(7, 1);
    assert_eq!(pending.restore, Some((7, 1)));
}

#[test]
fn saved_cursor_maps_to_a_char_offset() {
    let d = doc("ab\ncdé\nf");
    assert_eq!(d.offset_of(1, 1), 0);
    assert_eq!(d.offset_of(2, 3), 5);
    assert_eq!(d.offset_of(2, 99), 6);
    assert_eq!(d.offset_of(9, 1), 7);
}

#[test]
fn runs_expand_tabs_and_follow_the_spans() {
    let text = "\tfn x";
    let spans = highlight::highlight(highlight::language_for("a.rs").unwrap(), text);
    let (runs, columns) = line_runs(text, 0, &spans, Shape::default());
    assert_eq!(runs.iter().map(|(t, _)| t.as_str()).collect::<String>(), "    fn x");
    assert_eq!(columns, vec![0, 4, 5, 6, 7, 8]);
    assert!(runs.iter().any(|(t, k)| t == "fn" && *k == Kind::Keyword));
}

#[test]
fn runs_use_the_lines_byte_base() {
    let text = "let a = 1;\nlet b = 2;";
    let spans = highlight::highlight(highlight::language_for("a.rs").unwrap(), text);
    let (runs, _) = line_runs("let b = 2;", 11, &spans, Shape::default());
    assert!(runs.iter().any(|(t, k)| t == "let" && *k == Kind::Keyword));
    assert!(runs.iter().any(|(t, k)| t == "2" && *k == Kind::Constant));
}

#[test]
fn every_kind_has_a_color_and_plain_is_the_foreground() {
    let theme = Theme::default();
    let colors = Colors::new(&theme);
    assert_eq!(colors.of(Kind::Plain), theme.foreground);
    assert_eq!(colors.of(Kind::Keyword), colors.keyword);
    assert_ne!(colors.of(Kind::Comment), colors.of(Kind::Plain));
}

#[test]
fn typing_and_editing_keys_edit_every_cursor() {
    let mut d = doc("a\nb");
    d.set_sels(vec![Sel::cursor(1), Sel::cursor(3)], 0);
    let now = Instant::now();
    handle_events(&mut d, &[Event::Text("x".into())], 10, now);
    assert_eq!(d.text(), "ax\nbx");
    handle_events(&mut d, &[key(Key::Backspace, Modifiers::NONE)], 10, now);
    assert_eq!(d.text(), "a\nb");
    handle_events(&mut d, &[key(Key::Z, Modifiers::COMMAND)], 10, now);
    assert_eq!(d.text(), "ax\nbx");
    handle_events(&mut d, &[key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT)], 10, now);
    assert_eq!(d.text(), "a\nb");
}

#[test]
fn command_d_adds_the_next_occurrence_and_escape_drops_extra_cursors() {
    let mut d = doc("foo foo foo");
    let now = Instant::now();
    d.set_selection(Sel::cursor(1));
    handle_events(&mut d, &[key(Key::D, Modifiers::COMMAND)], 10, now);
    handle_events(&mut d, &[key(Key::D, Modifiers::COMMAND)], 10, now);
    assert_eq!(d.sels().len(), 2);
    let requests = handle_events(&mut d, &[key(Key::Escape, Modifiers::NONE)], 10, now);
    assert_eq!(d.sels().len(), 1);
    assert!(!requests.escape);
    let requests = handle_events(&mut d, &[key(Key::Escape, Modifiers::NONE)], 10, now);
    assert!(requests.escape);
}

#[test]
fn shortcuts_report_what_the_tab_must_do() {
    let mut d = doc("x");
    let now = Instant::now();
    let r = handle_events(&mut d, &[key(Key::S, Modifiers::COMMAND)], 10, now);
    assert!(r.save);
    let r = handle_events(&mut d, &[key(Key::F, Modifiers::COMMAND)], 10, now);
    assert!(r.find && !r.replace);
    let r = handle_events(&mut d, &[key(Key::F, Modifiers::COMMAND | Modifiers::ALT)], 10, now);
    assert!(r.replace);
    let r = handle_events(&mut d, &[key(Key::H, Modifiers::COMMAND)], 10, now);
    assert!(r.replace);
    // No [ ] shortcuts: they are not on the German layout.
    let r = handle_events(&mut d, &[key(Key::OpenBracket, Modifiers::COMMAND)], 10, now);
    assert_eq!(r, Requests::default());
}

#[test]
fn find_steps_through_matches_and_replaces() {
    let mut tab = EditorTab::new(None, (1, 1));
    tab.doc = Some(doc("foo bar foo"));
    tab.find.query.text = "foo".into();
    tab.step(true, true);
    assert_eq!(tab.doc.as_ref().unwrap().primary().range(), 0..3);
    tab.step(true, false);
    assert_eq!(tab.doc.as_ref().unwrap().primary().range(), 8..11);
    tab.step(true, false);
    assert_eq!(tab.doc.as_ref().unwrap().primary().range(), 0..3);
    tab.step(false, false);
    assert_eq!(tab.doc.as_ref().unwrap().primary().range(), 8..11);

    tab.find.replacement = "quux".into();
    tab.replace_current();
    assert_eq!(tab.doc.as_ref().unwrap().text(), "foo bar quux");
    assert_eq!(tab.doc.as_ref().unwrap().primary().range(), 0..3);
    tab.replace_all();
    assert_eq!(tab.doc.as_ref().unwrap().text(), "quux bar quux");
}

#[test]
fn wrapping_breaks_rows_and_counts_them_the_same_way() {
    let shape = Shape { tab: 4, wrap: Some(4) };
    let (runs, columns) = line_runs("abcdef\tg", 0, &[], shape);
    let shown: String = runs.iter().map(|(t, _)| t.as_str()).collect();
    // "\t" at row column 2 fills to 4, then "g" goes on the next row.
    assert_eq!(shown, "abcd\nef  \ng");
    assert_eq!(columns, vec![0, 1, 2, 3, 5, 6, 7, 10, 11]);
    assert_eq!(shape.rows("abcdef\tg".chars()), 3);
    assert_eq!(Shape { tab: 4, wrap: None }.rows("abcdef".chars()), 1);
    assert_eq!(shape.rows("".chars()), 1);
}

#[test]
fn the_row_map_finds_lines_by_row() {
    let d = doc("abcdefghij\nab\nabcde");
    let mut rows = RowMap::default();
    rows.update(&d, Shape { tab: 4, wrap: Some(4) });
    assert_eq!((rows.start(0), rows.start(1), rows.start(2)), (0, 3, 4));
    assert_eq!(rows.total(3), 6);
    assert_eq!(rows.rows(0), 3);
    assert_eq!([0, 2, 3, 4, 5, 9].map(|r| rows.line_at(r, 3)), [0, 0, 1, 2, 2, 2]);

    rows.update(&d, Shape::default());
    assert_eq!((rows.start(2), rows.total(3), rows.line_at(7, 3)), (2, 3, 2));
}

#[test]
fn blanks_show_by_mode() {
    let text = "  a b  c\t ";
    let shown = |mode| shown_blanks(text, mode, |i| i == 3);
    assert_eq!(shown(Whitespace::None), Vec::<usize>::new());
    assert_eq!(shown(Whitespace::All), vec![0, 1, 3, 5, 6, 8, 9]);
    assert_eq!(shown(Whitespace::Trailing), vec![8, 9]);
    assert_eq!(shown(Whitespace::Selection), vec![3]);
    // The single space between words stays hidden.
    assert_eq!(shown(Whitespace::Boundary), vec![0, 1, 5, 6, 8, 9]);
}

#[test]
fn indent_follows_detection_then_the_settings() {
    let prefs = Prefs { tab_size: 2, ..Prefs::default() };
    assert_eq!(prefs.indent(&doc("fn a() {\n\tb();\n}")), "\t");
    assert_eq!(prefs.indent(&doc("plain")), "  ");
    let no_detect = Prefs { detect_indent: false, insert_spaces: false, ..Prefs::default() };
    assert_eq!(no_detect.indent(&doc("a\n    b")), "\t");
}

#[test]
fn find_scope_follows_replacements_and_history_walks_back() {
    let mut find = Find { query: Query { scope: Some(2..10), ..Query::default() }, ..Find::default() };
    find.shift_scope(4, 1);
    assert_eq!(find.query.scope, Some(2..7));
    find.shift_scope(20, 0);
    assert_eq!(find.query.scope, Some(2..2));

    search::remember("walk-older");
    search::remember("walk-newer");
    let mut find = Find { query: Query { text: "draft".into(), ..Query::default() }, ..Find::default() };
    assert!(!find.walk_history(false));
    assert!(find.walk_history(true));
    assert_eq!(find.query.text, "walk-newer");
    assert!(find.walk_history(true));
    assert_eq!(find.query.text, "walk-older");
    assert!(find.walk_history(false));
    assert!(find.walk_history(false));
    assert_eq!(find.query.text, "draft");
}

#[test]
fn bracket_colors_follow_the_setting() {
    let theme = Theme::default();
    let on = Colors::new(&theme);
    let off = Colors::new(&theme).bracket_pairs(false);
    assert_ne!(on.of(Kind::Bracket(0)), on.of(Kind::Bracket(1)));
    assert_eq!(off.of(Kind::Bracket(1)), off.punctuation);
    assert!(on.italic(Kind::Comment) && !on.italic(Kind::Keyword));
}
