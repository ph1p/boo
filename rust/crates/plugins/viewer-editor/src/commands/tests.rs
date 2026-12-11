use super::*;
use crate::document::{Document, Loaded};
use std::path::PathBuf;
use std::time::Duration;

fn doc(text: &str) -> Document {
    Document::new(PathBuf::from("/nonexistent/t.txt"), Loaded { text: text.into(), blocked: None, modified: None })
}

fn at(doc: &mut Document, positions: &[usize]) {
    doc.set_sels(positions.iter().map(|p| Sel::cursor(*p)).collect(), 0);
}

fn now() -> Instant {
    Instant::now()
}

#[test]
fn typing_and_deleting_at_one_cursor() {
    let mut d = doc("ac");
    at(&mut d, &[1]);
    d.type_text("b", now());
    assert_eq!(d.text(), "abc");
    assert_eq!(d.primary(), Sel::cursor(2));
    d.backspace(now());
    d.delete_forward(now());
    assert_eq!(d.text(), "a");
    d.backspace(now());
    d.backspace(now());
    assert_eq!(d.text(), "");
}

#[test]
fn multi_cursor_typing_inserts_at_every_cursor() {
    let mut d = doc("a\nb\nc");
    at(&mut d, &[1, 3, 5]);
    d.type_text("!", now());
    assert_eq!(d.text(), "a!\nb!\nc!");
    assert_eq!(d.sels().iter().map(|s| s.head).collect::<Vec<_>>(), vec![2, 5, 8]);
    d.backspace(now());
    assert_eq!(d.text(), "a\nb\nc");
    assert_eq!(d.sels().iter().map(|s| s.head).collect::<Vec<_>>(), vec![1, 3, 5]);
}

#[test]
fn multi_cursor_typing_replaces_every_selection() {
    let mut d = doc("foo bar foo");
    d.set_sels(vec![Sel::new(0, 3), Sel::new(8, 11)], 0);
    d.type_text("x", now());
    assert_eq!(d.text(), "x bar x");
    assert_eq!(d.sels().len(), 2);
    d.undo();
    assert_eq!(d.text(), "foo bar foo");
    assert_eq!(d.sels()[1], Sel::new(8, 11));
}

#[test]
fn backspacing_cursors_into_each_other_merges_them() {
    let mut d = doc("ab");
    at(&mut d, &[1, 2]);
    d.backspace(now());
    assert_eq!(d.text(), "");
    assert_eq!(d.sels().len(), 1);
}

#[test]
fn cmd_d_selects_the_word_then_each_next_occurrence_with_wrap() {
    let mut d = doc("foo bar foo baz foo");
    at(&mut d, &[1]);
    d.select_next_occurrence();
    assert_eq!(d.sels(), &[Sel::new(0, 3)]);
    d.select_next_occurrence();
    assert_eq!(d.sels().iter().map(Sel::range).collect::<Vec<_>>(), vec![0..3, 8..11]);
    d.select_next_occurrence();
    assert_eq!(d.sels().len(), 3);
    // Nothing new left.
    d.select_next_occurrence();
    assert_eq!(d.sels().len(), 3);
    d.type_text("x", now());
    assert_eq!(d.text(), "x bar x baz x");
}

#[test]
fn cmd_click_adds_a_cursor_and_escape_drops_it() {
    let mut d = doc("abc\ndef");
    at(&mut d, &[0]);
    d.add_cursor(5);
    assert_eq!(d.sels().len(), 2);
    assert_eq!(d.primary(), Sel::cursor(5));
    d.collapse();
    assert_eq!(d.sels(), &[Sel::cursor(5)]);
    d.add_cursor(0);
    d.add_cursor(0);
    assert_eq!(d.sels().len(), 2);
    d.add_cursor_vertical(true);
    assert_eq!(d.sels().len(), 2, "no line below the last cursor");
}

#[test]
fn select_all_occurrences() {
    let mut d = doc("ab ab\nab");
    at(&mut d, &[0]);
    d.select_all_occurrences();
    assert_eq!(d.sels().len(), 3);
}

#[test]
fn enter_keeps_the_indent_and_opens_blocks() {
    let mut d = doc("    foo");
    at(&mut d, &[7]);
    d.newline(now());
    assert_eq!(d.text(), "    foo\n    ");
    assert_eq!(d.primary(), Sel::cursor(12));

    let mut d = doc("fn x() {");
    at(&mut d, &[8]);
    d.newline(now());
    assert_eq!(d.text(), "fn x() {\n    ");

    let mut d = doc("  {}");
    at(&mut d, &[3]);
    d.newline(now());
    assert_eq!(d.text(), "  {\n    \n  }");
    assert_eq!(d.primary(), Sel::cursor(8));
    d.undo();
    assert_eq!(d.text(), "  {}");
}

#[test]
fn a_closer_on_an_indent_only_line_steps_back() {
    let mut d = doc("{\n    ");
    at(&mut d, &[6]);
    d.type_text("}", now());
    assert_eq!(d.text(), "{\n}");
}

#[test]
fn tab_indents_selected_lines_and_shift_tab_outdents() {
    let mut d = doc("a\nb\n\nc");
    d.set_sels(vec![Sel::new(0, 6)], 0);
    d.indent(now());
    assert_eq!(d.text(), "    a\n    b\n\n    c");
    assert_eq!(d.primary(), Sel::new(4, 18));
    d.outdent(now());
    assert_eq!(d.text(), "a\nb\n\nc");
    d.outdent(now());
    assert_eq!(d.text(), "a\nb\n\nc");
    d.undo();
    d.undo();
    assert_eq!(d.text(), "a\nb\n\nc");
}

#[test]
fn selection_ending_at_a_line_start_leaves_that_line_alone() {
    let mut d = doc("a\nb\nc");
    d.set_sels(vec![Sel::new(0, 4)], 0);
    d.indent(now());
    assert_eq!(d.text(), "    a\n    b\nc");
}

#[test]
fn tab_without_a_selection_types_a_soft_tab_to_the_next_stop() {
    let mut d = doc("ab");
    at(&mut d, &[2]);
    d.indent(now());
    assert_eq!(d.text(), "ab  ");
    d.backspace(now());
    assert_eq!(d.text(), "ab ");
    let mut d = doc("\tx");
    at(&mut d, &[0]);
    assert_eq!(d.indent, "\t");
    d.indent(now());
    assert_eq!(d.text(), "\t\tx");
}

#[test]
fn backspace_in_indent_goes_back_one_stop() {
    let mut d = doc("        x");
    at(&mut d, &[8]);
    d.backspace(now());
    assert_eq!(d.text(), "    x");
}

#[test]
fn moves_by_word_line_and_document() {
    let mut d = doc("foo.bar  baz\n  qux");
    at(&mut d, &[0]);
    d.move_cursors(Move::WordRight, false);
    assert_eq!(d.primary().head, 3);
    d.move_cursors(Move::WordRight, false);
    assert_eq!(d.primary().head, 4);
    d.move_cursors(Move::WordRight, false);
    d.move_cursors(Move::WordRight, false);
    assert_eq!(d.primary().head, 12);
    d.move_cursors(Move::WordRight, false);
    assert_eq!(d.primary().head, 13);
    d.move_cursors(Move::WordLeft, false);
    assert_eq!(d.primary().head, 12);
    d.move_cursors(Move::LineStart, false);
    assert_eq!(d.primary().head, 0);
    d.move_cursors(Move::LineEnd, true);
    assert_eq!(d.primary(), Sel::new(0, 12));
    d.move_cursors(Move::DocEnd, false);
    assert_eq!(d.primary().head, 18);
    d.move_cursors(Move::LineStart, false);
    assert_eq!(d.primary().head, 15, "first non-blank");
    d.move_cursors(Move::LineStart, false);
    assert_eq!(d.primary().head, 13);
    d.move_cursors(Move::DocStart, false);
    assert_eq!(d.primary().head, 0);
}

#[test]
fn vertical_moves_keep_the_goal_column() {
    let mut d = doc("abcdef\nab\nabcdef");
    at(&mut d, &[5]);
    d.move_cursors(Move::Lines(1), false);
    assert_eq!(d.primary().head, 9);
    d.move_cursors(Move::Lines(1), false);
    assert_eq!(d.primary().head, 15);
    d.move_cursors(Move::Lines(1), false);
    assert_eq!(d.primary().head, 16);
    d.move_cursors(Move::Lines(-9), false);
    assert_eq!(d.primary().head, 0);
}

#[test]
fn left_and_right_cross_lines_and_collapse_selections() {
    let mut d = doc("ab\r\ncd");
    at(&mut d, &[2]);
    d.move_cursors(Move::Right, false);
    assert_eq!(d.primary().head, 4);
    d.move_cursors(Move::Left, false);
    assert_eq!(d.primary().head, 2);
    d.set_sels(vec![Sel::new(0, 2)], 0);
    d.move_cursors(Move::Right, false);
    assert_eq!(d.primary(), Sel::cursor(2));
}

#[test]
fn copy_cut_and_paste_across_cursors() {
    let mut d = doc("one two");
    d.set_sels(vec![Sel::new(0, 3), Sel::new(4, 7)], 0);
    assert_eq!(d.copy_text(), "one\ntwo");
    d.paste("a\nb", now());
    assert_eq!(d.text(), "a b");
    d.paste("z", now());
    assert_eq!(d.text(), "az bz");

    let mut d = doc("l1\nl2\nl3");
    at(&mut d, &[4]);
    assert_eq!(d.copy_text(), "l2\n");
    assert_eq!(d.cut(now()), "l2\n");
    assert_eq!(d.text(), "l1\nl3");
    at(&mut d, &[4]);
    d.cut(now());
    assert_eq!(d.text(), "l1");
}

#[test]
fn word_deletion() {
    let mut d = doc("foo bar");
    at(&mut d, &[7]);
    d.delete_word(true, now());
    assert_eq!(d.text(), "foo ");
    at(&mut d, &[0]);
    d.delete_word(false, now());
    assert_eq!(d.text(), " ");
}

#[test]
fn double_and_triple_click_selection() {
    let mut d = doc("foo bar\nbaz");
    d.select_word_at(5);
    assert_eq!(d.primary().range(), 4..7);
    d.select_line_at(2);
    assert_eq!(d.primary().range(), 0..8);
}

#[test]
fn bracket_matching_both_ways_and_nested() {
    let mut d = doc("f(a, [b], (c))");
    at(&mut d, &[1]);
    assert_eq!(d.matching_bracket(), Some((1, 13)));
    at(&mut d, &[14]);
    assert_eq!(d.matching_bracket(), Some((13, 1)));
    at(&mut d, &[5]);
    assert_eq!(d.matching_bracket(), Some((5, 7)));
    at(&mut d, &[0]);
    assert_eq!(d.matching_bracket(), None);
    let mut d = doc("(((");
    at(&mut d, &[0]);
    assert_eq!(d.matching_bracket(), None);
}

#[test]
fn undo_restores_the_cursors_of_a_multi_cursor_burst() {
    let mut d = doc("a\nb");
    at(&mut d, &[1, 3]);
    let t0 = now();
    d.type_text("x", t0);
    d.type_text("y", t0 + Duration::from_millis(100));
    assert_eq!(d.text(), "axy\nbxy");
    d.undo();
    assert_eq!(d.text(), "a\nb");
    assert_eq!(d.sels().iter().map(|s| s.head).collect::<Vec<_>>(), vec![1, 3]);
}

#[test]
fn comments_toggle_on_the_shared_indent() {
    let mut d = doc("fn a() {\n    x();\n\n  y();\n}");
    d.set_sels(vec![Sel::new(9, d.len_chars() - 2)], 0);
    d.toggle_comment("//", now());
    assert_eq!(d.text(), "fn a() {\n  //   x();\n\n  // y();\n}");
    d.toggle_comment("//", now());
    assert_eq!(d.text(), "fn a() {\n    x();\n\n  y();\n}");
    d.toggle_comment("", now());
    assert_eq!(d.text(), "fn a() {\n    x();\n\n  y();\n}");
}

#[test]
fn lines_move_and_take_the_cursor_along() {
    let mut d = doc("a\nbb\nc");
    at(&mut d, &[3]);
    d.move_lines(true, now());
    assert_eq!(d.text(), "a\nc\nbb");
    assert_eq!(d.primary(), Sel::cursor(5));
    d.move_lines(true, now());
    assert_eq!(d.text(), "a\nc\nbb");
    d.move_lines(false, now());
    d.move_lines(false, now());
    assert_eq!(d.text(), "bb\na\nc");
    assert_eq!(d.primary(), Sel::cursor(1));
}

#[test]
fn lines_duplicate_and_delete() {
    let mut d = doc("a\nb");
    at(&mut d, &[0]);
    d.duplicate_lines(true, now());
    assert_eq!(d.text(), "a\na\nb");
    assert_eq!(d.primary(), Sel::cursor(2));
    d.delete_lines(now());
    assert_eq!(d.text(), "a\nb");
    assert_eq!(d.primary(), Sel::cursor(2));
    d.delete_lines(now());
    assert_eq!(d.text(), "a");
    assert_eq!(d.primary(), Sel::cursor(0));
}

#[test]
fn brackets_and_quotes_close_themselves() {
    let mut d = doc("");
    d.type_text("(", now());
    assert_eq!(d.text(), "()");
    d.type_text("\"", now());
    assert_eq!(d.text(), "(\"\")");
    d.type_text("\"", now());
    d.type_text(")", now());
    assert_eq!(d.text(), "(\"\")");
    assert_eq!(d.primary(), Sel::cursor(4));
    let mut d = doc("don");
    at(&mut d, &[3]);
    d.type_text("'", now());
    assert_eq!(d.text(), "don'");
    let mut d = doc("x");
    at(&mut d, &[0]);
    d.type_text("[", now());
    assert_eq!(d.text(), "[x");
    let mut d = doc("");
    d.type_text("{", now());
    d.backspace(now());
    assert_eq!(d.text(), "");
}
