use super::osc::{clipboard_query, osc_hit, parse_file_url};
use super::*;

fn term() -> Terminal {
    Terminal::new(TermSize::new(20, 5), 100)
}

#[test]
fn visible_text_joins_rows() {
    let mut t = term();
    t.feed(b"hello\r\nworld");
    assert_eq!(t.visible_text(), "hello\nworld");
    assert_eq!(t.cursor(), (1, 5));
}

#[test]
fn title_from_osc_0_and_2() {
    let mut t = term();
    t.feed(b"\x1b]0;first\x07");
    assert_eq!(t.title().as_deref(), Some("first"));
    t.feed(b"\x1b]2;second\x1b\\");
    assert_eq!(t.title().as_deref(), Some("second"));
    let events = t.drain_events();
    assert!(
        matches!(events.as_slice(), [TermEvent::Title(Some(a)), TermEvent::Title(Some(b))] if a == "first" && b == "second")
    );
    assert!(t.drain_events().is_empty());
}

#[test]
fn resize_rewraps_grid() {
    let mut t = term();
    t.feed(b"abc");
    t.resize(TermSize::new(40, 10));
    assert_eq!(t.size(), TermSize::new(40, 10));
    assert_eq!(t.screen_row(0).len(), 40);
    assert_eq!(t.screen_rows(), 10);
    assert_eq!(t.cells().count(), 400);
    assert_eq!(t.visible_text(), "abc");
}

#[test]
fn cwd_from_osc_7_split_across_feeds() {
    let mut t = term();
    t.feed(b"\x1b]7;file://host/Users/me/My%20");
    assert_eq!(t.cwd(), None);
    t.feed(b"Dir\x07");
    assert_eq!(t.cwd().as_deref(), Some("/Users/me/My Dir"));
    assert!(t.drain_events().iter().any(|e| matches!(e, TermEvent::Cwd(c) if c == "/Users/me/My Dir")));
    assert_eq!(parse_file_url(b"file:///C:/x").as_deref(), Some("C:/x"));
}

#[test]
fn program_status_osc_7501() {
    let mut t = term();
    let states = |t: &mut Terminal| {
        t.drain_events()
            .into_iter()
            .filter_map(|e| match e {
                TermEvent::ProgramStatus(s) => Some(s.map(|s| (s.state.as_str(), s.app))),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    t.feed(b"\x1b]7501;state=working:app=my-agent\x1b\\");
    t.feed(b"\x1b]7501;state=working:app=my-agent\x07\x1b]7501;app=x\x07");
    t.feed(b"\x1b]7501;state=blocked:id=sub\x07");
    assert_eq!(
        states(&mut t),
        [Some(("working", Some("my-agent".into()))), Some(("blocked", Some("my-agent".into())))],
        "repeats and invalid reports change nothing; children inherit app"
    );
    t.feed(b"\x1b]133;A\x07");
    assert_eq!(states(&mut t), [None], "a prompt ends working and blocked records");
    t.feed(b"\x1b]7501;state=done\x07\x1bc");
    assert!(states(&mut t).is_empty(), "RIS clears within the same feed");

    t.feed(b"\x1b]7501;?\x07\x1b]7501;?\x1b\\");
    let replies: Vec<_> = t
        .drain_events()
        .into_iter()
        .filter_map(|e| if let TermEvent::PtyWrite(s) = e { Some(s) } else { None })
        .collect();
    let reply = "\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth";
    assert_eq!(replies, [format!("{reply}\x07"), format!("{reply}\x1b\\")]);

    t.feed(b"\x1b]7577;pid=1:time=2:clear=1:mac=00\x07");
    assert!(t.drain_events().iter().any(|e| matches!(e, TermEvent::ProgramResume(b) if b.starts_with("pid=1:"))));
}

#[test]
fn queries_become_pty_writes() {
    let mut t = term();
    t.feed(b"\x07\x1b[6n");
    let events = t.drain_events();
    assert!(matches!(events[0], TermEvent::Bell));
    assert!(matches!(&events[1], TermEvent::PtyWrite(s) if s == "\x1b[1;1R"));
}

fn row_text(t: &Terminal, row: usize) -> String {
    t.cells().filter(|c| c.row == row).map(|c| c.c).collect::<String>().trim_end().to_string()
}

#[test]
fn scrolls_through_history() {
    let mut t = term();
    for i in 0..10 {
        t.feed(format!("line{i}\r\n").as_bytes());
    }
    // 5 rows: line6..line9 and the empty prompt row; 6 lines of history.
    assert_eq!(t.history_size(), 6);
    assert_eq!(row_text(&t, 0), "line6");
    t.scroll_lines(2);
    assert_eq!(t.display_offset(), 2);
    assert_eq!(row_text(&t, 0), "line4");
    // The live screen is unaffected.
    assert!(t.visible_text().starts_with("line6"));
    t.scroll_lines(100);
    assert_eq!(t.display_offset(), 6);
    assert_eq!(row_text(&t, 0), "line0");
    t.scroll_pages(-1);
    assert_eq!(t.display_offset(), 1);
    t.scroll_to_bottom();
    assert_eq!(t.display_offset(), 0);
    assert_eq!(row_text(&t, 0), "line6");
}

#[test]
fn screen_rows_span_history_and_screen() {
    let mut t = term();
    for i in 0..10 {
        t.feed(format!("line{i}\r\n").as_bytes());
    }
    t.feed("ab\u{4e2d}c".as_bytes());
    assert_eq!(t.screen_rows(), 11);
    assert_eq!(t.viewport_top(), 6);
    assert_eq!(t.cursor_screen_point(), (10, 5));
    let row = |r: usize| t.screen_row(r).into_iter().collect::<String>();
    assert!(row(0).starts_with("line0 "));
    assert!(row(10).starts_with("ab\u{4e2d}\0c"));
    assert_eq!(t.screen_text((1, 0), (2, 19)), "line1\nline2");
    assert_eq!(t.screen_text((0, 2), (0, 3)), "ne");
    t.scroll_to_row(2);
    assert_eq!(t.viewport_top(), 2);
    assert_eq!(row_text(&t, 0), "line2");
    t.scroll_to_row(100);
    assert_eq!(t.display_offset(), 0);
}

#[test]
fn simple_semantic_and_line_selection() {
    let mut t = term();
    t.feed(b"hello big world\r\nsecond");
    assert_eq!(t.selection_text(), None);
    t.start_selection(SelectionKind::Simple, 0, 6, Side::Left);
    assert!(!t.has_selection());
    t.update_selection(0, 8, Side::Right);
    assert_eq!(t.selection_text().as_deref(), Some("big"));
    let selected: Vec<usize> = t.cells().filter(|c| c.selected).map(|c| c.col).collect();
    assert_eq!(selected, vec![6, 7, 8]);

    t.start_selection(SelectionKind::Semantic, 0, 12, Side::Left);
    assert_eq!(t.selection_text().as_deref(), Some("world"));

    t.start_selection(SelectionKind::Lines, 1, 2, Side::Left);
    assert_eq!(t.selection_text().as_deref(), Some("second\n"));

    t.start_selection(SelectionKind::Simple, 0, 0, Side::Left);
    t.update_selection(1, 1, Side::Right);
    assert_eq!(t.selection_text().as_deref(), Some("hello big world\nse"));
    t.clear_selection();
    assert_eq!(t.selection_text(), None);
    assert!(t.cells().all(|c| !c.selected));
}

/// The grid line of the selected match (0 is the top of the screen).
fn found_line(t: &Terminal) -> i32 {
    t.selection_range().map(|(start, _)| start.0 as i32 - t.history_size() as i32).unwrap()
}

#[test]
fn find_walks_matches_through_history_and_wraps() {
    let mut t = term();
    for i in 0..10 {
        t.feed(format!("item{i} a.b\r\n").as_bytes());
    }
    // The screen shows item6..item9 on lines 0..3; item0 is line -6.
    assert!(t.find("item9", true));
    assert_eq!(t.selection_text().as_deref(), Some("item9"));
    t.clear_selection();
    // Up from the bottom: the newest match first, then older ones.
    assert!(t.find("item", true));
    assert_eq!(found_line(&t), 3);
    assert!(t.find("item", true));
    assert_eq!(found_line(&t), 2);
    // item0 is in history: the view scrolls to it.
    for _ in 0..8 {
        assert!(t.find("item", true));
    }
    assert_eq!(found_line(&t), -6);
    assert!(t.display_offset() > 0);
    // Past the oldest it wraps to the newest; down goes back.
    assert!(t.find("item", true));
    assert_eq!(found_line(&t), 3);
    assert!(t.find("item", false));
    assert_eq!(found_line(&t), -6);
    // Literal text: dots are dots; a capital makes it case-sensitive.
    assert!(t.find("a.b", true));
    assert!(!t.find("a.c", true));
    assert!(!t.find("Item", true));
    assert!(!t.find("", true));
}

#[test]
fn selection_in_scrolled_view_uses_history() {
    let mut t = term();
    for i in 0..10 {
        t.feed(format!("line{i}\r\n").as_bytes());
    }
    t.scroll_lines(6);
    t.start_selection(SelectionKind::Lines, 0, 0, Side::Left);
    assert_eq!(t.selection_text().as_deref(), Some("line0\n"));
}

#[test]
fn combining_chars_ride_on_their_cell() {
    let mut t = term();
    t.feed("e\u{301}x".as_bytes());
    let cells: Vec<CellView> = t.cells().take(2).collect();
    assert_eq!(cells[0].c, 'e');
    assert_eq!(cells[0].zerowidth, vec!['\u{301}']);
    assert!(cells[1].zerowidth.is_empty());
    assert_eq!(t.visible_text(), "e\u{301}x");
}

// libghostty-vt ignores the title stack (CSI 22/23 t).
#[cfg(not(ghostty_core))]
#[test]
fn title_reset() {
    let mut t = term();
    // Push the (unset) title, set one, pop: the title resets.
    t.feed(b"\x1b[22;0t\x1b]2;y\x07\x1b[23;0t");
    assert_eq!(t.title(), None);
    let events = t.drain_events();
    assert!(matches!(events.as_slice(), [TermEvent::Title(Some(y)), TermEvent::Title(None)] if y == "y"));
}

#[test]
fn shell_integration_commands_are_not_titles() {
    let mut t = term();
    t.feed(b"\x1b]2;BOO_CMD:cmd_start;ls -la; echo\x07\x1b]2;BOO_CMD:cmd_end;2\x07\x1b]2;BOO_CMD:other;x\x07");
    assert_eq!(t.title(), None);
    let events = t.drain_events();
    assert!(matches!(
        events.as_slice(),
        [TermEvent::CommandStart(c), TermEvent::CommandEnd(Some(2))] if c == "ls -la; echo"
    ));
}

#[test]
fn cells_carry_attributes() {
    let mut t = term();
    t.feed(b"\x1b[1;31mX");
    let cell = t.cells().next().unwrap();
    assert_eq!(cell.c, 'X');
    assert!(cell.flags.contains(Flags::BOLD));
    assert_eq!(cell.fg, Color::Indexed(1));
}

#[test]
fn osc_hits_cover_133_boo_cmd_and_cwd() {
    assert_eq!(osc_hit(b"133;A;cl=m"), Some(OscHit::Marks(vec![MarkKind::Prompt])));
    assert_eq!(osc_hit(b"133;B"), Some(OscHit::Marks(vec![MarkKind::Input])));
    assert_eq!(osc_hit(b"133;C"), Some(OscHit::Marks(vec![MarkKind::Output])));
    assert_eq!(osc_hit(b"133;D;2;aid=7"), Some(OscHit::Marks(vec![MarkKind::End(Some(2))])));
    assert_eq!(osc_hit(b"133;D"), Some(OscHit::Marks(vec![MarkKind::End(None)])));
    assert_eq!(osc_hit(b"133;Z"), None);
    assert_eq!(osc_hit(b"2;BOO_CMD:cmd_start;ls"), Some(OscHit::Start("ls".into())));
    assert_eq!(osc_hit(b"2;BOO_CMD:cmd_end;1"), Some(OscHit::Marks(vec![MarkKind::End(Some(1)), MarkKind::Prompt])));
    assert_eq!(osc_hit(b"2;BOO_CMD:other;x"), None);
    assert_eq!(osc_hit(b"2;plain title"), None);
    assert_eq!(osc_hit(b"7;file://h/tmp"), Some(OscHit::Cwd("/tmp".into())));
}

#[test]
fn clipboard_queries_name_their_selector() {
    assert_eq!(clipboard_query(b"52;c;?"), Some('c'));
    assert_eq!(clipboard_query(b"52;;?"), Some('c'));
    assert_eq!(clipboard_query(b"52;p;?"), Some('p'));
    assert_eq!(clipboard_query(b"52;c;aGk="), None);
    assert_eq!(clipboard_query(b"52;;;?"), None);
}

#[test]
fn a_clipboard_read_asks_the_host_once() {
    let mut t = term();
    t.feed(b"\x1b]52;c;?\x1b\\");
    let loads: Vec<_> = t
        .drain_events()
        .into_iter()
        .filter_map(|event| match event {
            TermEvent::ClipboardLoad(target, reply) => Some((target, reply("hi"))),
            _ => None,
        })
        .collect();
    assert_eq!(loads, [(Clipboard::Clipboard, "\x1b]52;c;aGk=\x1b\\".to_string())]);
}

/// One zsh round as Boo's own integration reports it.
fn boo_round(t: &mut Terminal, command: &str, output: &str) {
    t.feed(format!("{command}\r\n\x1b]2;BOO_CMD:cmd_start;{command}\x07{output}").as_bytes());
    t.feed(b"\x1b]2;BOO_CMD:cmd_end;0\x07$ ");
}

#[test]
fn last_output_from_boo_cmd_reports() {
    let mut t = term();
    t.feed(b"\x1b]2;BOO_CMD:cmd_end;0\x07$ ");
    assert_eq!(t.last_command_output(), None);
    boo_round(&mut t, "ls", "a\r\nb\r\n");
    assert_eq!(t.last_command_output().as_deref(), Some("a\nb"));
    // A command without output leaves the last output in place.
    boo_round(&mut t, "true", "");
    assert_eq!(t.last_command_output().as_deref(), Some("a\nb"));
    // Output without a final newline ends at the cursor.
    boo_round(&mut t, "printf x", "x");
    assert_eq!(t.last_command_output().as_deref(), Some("x"));
    assert_eq!(t.prompt_rows(), vec![0, 3, 4, 5]);
}

#[test]
fn failed_blocks_from_boo_cmd_reports() {
    let mut t = term();
    t.feed(b"\x1b]2;BOO_CMD:cmd_end;0\x07$ ");
    boo_round(&mut t, "ls", "a\r\n");
    t.feed(b"make\r\n\x1b]2;BOO_CMD:cmd_start;make\x07error: x\r\nstop\r\n\x1b]2;BOO_CMD:cmd_end;2\x07$ ");
    // Rows: 0 "$ ls", 1 "a", 2 "$ make", 3 "error: x", 4 "stop", 5 "$ ".
    assert_eq!(t.failed_block_at(0), None);
    assert_eq!(t.failed_block_at(1), None);
    let block = FailedBlock { prompt_row: 2, command: "make".into(), output: "error: x\nstop".into(), exit_code: 2 };
    for row in 2..=4 {
        assert_eq!(t.failed_block_at(row).as_ref(), Some(&block), "row {row}");
    }
    // The next prompt is not part of the block.
    assert_eq!(t.failed_block_at(5), None);
    // Enter on an empty prompt reports the code again, with no command.
    t.feed(b"\r\n\x1b]2;BOO_CMD:cmd_end;2\x07$ ");
    assert_eq!(t.failed_block_at(5), None);
}

#[test]
fn failed_blocks_from_osc_133() {
    let mut t = Terminal::new(TermSize::new(20, 10), 100);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07false  x\r\n\x1b]133;C\x07no\r\n\x1b]133;D;1\x07");
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07true\r\n\x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;A\x07$ ");
    let block = t.failed_block_at(1).unwrap();
    assert_eq!((block.prompt_row, block.command.as_str(), block.output.as_str()), (0, "false x", "no"));
    assert_eq!(block.exit_code, 1);
    assert_eq!(t.failed_block_at(2), None);
    // A running command has no code yet.
    t.feed(b"\x1b]133;B\x07sleep\r\n\x1b]133;C\x07");
    assert_eq!(t.failed_block_at(4), None);
}

#[test]
fn commands_above_the_view_and_failed_rows() {
    let mut t = term();
    t.feed(b"\x1b]2;BOO_CMD:cmd_end;0\x07$ ");
    boo_round(&mut t, "ls", "a\r\nb\r\n");
    t.feed(b"make\r\n\x1b]2;BOO_CMD:cmd_start;make\x07x\r\ny\r\n\x1b]2;BOO_CMD:cmd_end;2\x07$ ");
    // Enter on an empty prompt reports the code again, but nothing ran.
    t.feed(b"\r\n\x1b]2;BOO_CMD:cmd_end;2\x07$ ");
    t.feed(b"top\r\n\x1b]2;BOO_CMD:cmd_start;top\x07z\r\n");
    // Rows: 0 "$ ls", 1 "a", 2 "b", 3 "$ make", 4 "x", 5 "y", 6 "$ ", 7 "$ top", 8 "z".
    assert_eq!(t.failed_rows(), vec![3]);
    let above = |row| t.command_above(row).map(|c| (c.prompt_row, c.command, c.exit_code, c.running));
    for row in [0, 3, 6, 7] {
        assert_eq!(above(row), None, "row {row}");
    }
    for row in [1, 2] {
        assert_eq!(above(row), Some((0, "ls".into(), Some(0), false)), "row {row}");
    }
    assert_eq!(above(5), Some((3, "make".into(), Some(2), false)));
    assert_eq!(above(8), Some((7, "top".into(), None, true)));
    t.feed(b"\x1b[?1049h");
    assert!(t.failed_rows().is_empty() && t.command_above(5).is_none());
}

#[test]
fn last_output_from_osc_133_split_across_feeds() {
    let mut t = Terminal::new(TermSize::new(20, 10), 100);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07echo hi\r\n\x1b]1");
    t.feed(b"33;C\x07hi\r\nthere\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ");
    assert_eq!(t.last_command_output().as_deref(), Some("hi\nthere"));
    assert_eq!(t.prompt_rows(), vec![0, 3]);
    // A running command (C without D) is not finished yet.
    t.feed(b"sleep\r\n\x1b]133;C\x07zzz");
    assert_eq!(t.last_command_output().as_deref(), Some("hi\nthere"));
}

#[test]
fn prompts_scroll_into_view() {
    let mut t = term();
    for i in 0..4 {
        boo_round(&mut t, &format!("c{i}"), "1\r\n2\r\n3\r\n");
    }
    let prompts = t.prompt_rows();
    assert_eq!(prompts.len(), 4);
    let bottom = t.viewport_top();
    assert!(t.scroll_to_prompt(true));
    let first = t.viewport_top();
    assert!(first < bottom && prompts.contains(&first));
    assert!(t.scroll_to_prompt(true));
    assert!(t.viewport_top() < first);
    assert!(t.scroll_to_prompt(false));
    assert_eq!(t.viewport_top(), first);
    while t.scroll_to_prompt(false) {}
    assert_eq!(t.display_offset(), 0);
}

#[test]
fn marks_follow_a_full_history() {
    let mut t = Terminal::new(TermSize::new(20, 5), 3);
    t.feed(b"\x1b]133;A\x07$ one\r\n1\r\n2\r\n3\r\n");
    assert_eq!((t.history_size(), t.prompt_rows()), (0, vec![0]));
    t.feed(b"4\r\n5\r\n");
    // Two lines scrolled into history; the prompt keeps its row.
    assert_eq!((t.history_size(), t.prompt_rows()), (2, vec![0]));
    assert_eq!(t.screen_row(0).iter().collect::<String>().trim_end(), "$ one");
    t.feed(b"6\r\n");
    assert_eq!((t.history_size(), t.prompt_rows()), (3, vec![0]));
    t.feed(b"7\r\n");
    // History is full: the prompt line scrolled out.
    assert!(t.prompt_rows().is_empty());
    t.feed(b"\x1b]133;A\x07$ two");
    assert_eq!(t.prompt_rows(), vec![7]);
    t.feed(b"\r\n9\r\n10\r\n");
    assert_eq!(t.prompt_rows(), vec![4]);
    assert_eq!(t.screen_row(4).iter().collect::<String>().trim_end(), "$ two");
}

/// Wrapped lines and `CSI S` scroll without line feeds; the marks still
/// stay on their prompt once the history is full.
#[test]
fn marks_do_not_drift_on_wraps_in_a_full_history() {
    let mut t = Terminal::new(TermSize::new(10, 6), 5);
    for n in 0..12 {
        t.feed(format!("{n}\r\n").as_bytes());
    }
    assert_eq!(t.history_size(), 5);
    t.feed(b"\x1b]133;A\x07$ one\r\n");
    let text = |t: &Terminal, row: usize| t.screen_row(row).iter().collect::<String>().trim_end().to_string();
    let prompt = |t: &Terminal| t.prompt_rows().first().map(|&row| text(t, row));
    assert_eq!(prompt(&t), Some("$ one".into()));
    // 25 characters wrap over three rows with one line feed.
    t.feed(&[b'x'; 25]);
    t.feed(b"\r\n");
    assert_eq!(prompt(&t), Some("$ one".into()));
    // Scroll up two lines with no line feed at all.
    t.feed(b"\x1b[2S");
    assert_eq!(prompt(&t), Some("$ one".into()));
    // A large burst in one feed, all of it wrapping.
    t.feed(&[b'y'; 15]);
    assert_eq!(prompt(&t), Some("$ one".into()));
    t.feed(b"\r\n\x1b]133;A\x07$ two\r\n");
    assert_eq!(t.prompt_rows().iter().map(|&row| text(&t, row)).collect::<Vec<_>>(), ["$ one", "$ two"]);
    // 30 wrapped rows in one feed push both prompts out of the 11 rows kept.
    t.feed(&[b'z'; 300]);
    assert!(t.prompt_rows().is_empty());
    t.feed(b"\r\n\x1b]133;A\x07$ three");
    assert_eq!(prompt(&t), Some("$ three".into()));
}

#[test]
fn clear_scrollback_keeps_the_prompt_on_top() {
    let mut t = term();
    t.feed(b"\x1b]2;BOO_CMD:cmd_end;0\x07$ ");
    for i in 0..5 {
        boo_round(&mut t, &format!("c{i}"), "out\r\n");
    }
    assert!(t.history_size() > 0);
    t.feed(b"partial");
    assert!(t.clear_scrollback());
    assert_eq!(t.history_size(), 0);
    assert_eq!(t.visible_text(), "$ partial");
    assert_eq!(t.cursor(), (0, 9));
    assert_eq!(t.prompt_rows(), vec![0]);
    assert_eq!(t.last_command_output(), None);
    // Output after the clear lands below the prompt.
    t.feed(b"\r\nnext");
    assert_eq!(t.visible_text(), "$ partial\nnext");
}

#[test]
fn clear_scrollback_without_marks_keeps_the_cursor_line() {
    let mut t = term();
    t.feed(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n> x");
    assert!(t.clear_scrollback());
    assert_eq!(t.visible_text(), "> x");
    assert_eq!(t.cursor(), (0, 3));
    t.feed(b"\x1b[?1049h");
    assert!(!t.clear_scrollback());
}

#[test]
fn osc_8_hyperlinks_ride_on_cells() {
    let mut t = term();
    t.feed(b"\x1b]8;;https://x.y/\x1b\\link\x1b]8;;\x1b\\ no");
    assert_eq!(t.hyperlink_at(0, 0).as_deref(), Some("https://x.y/"));
    assert_eq!(t.hyperlink_at(0, 3).as_deref(), Some("https://x.y/"));
    assert_eq!(t.hyperlink_at(0, 5), None);
    assert_eq!(t.hyperlink_at(9, 0), None);
    assert_eq!(t.hyperlink_runs(0, 1), vec![(0, 0, 4)]);
    assert!(t.hyperlink_runs(0, 6).is_empty());
}

/// A prompt `$ ` with `typed` on the command line, the cursor at its end.
fn at_prompt(typed: &str) -> Terminal {
    let mut t = term();
    t.feed(b"out\r\n\x1b]133;A\x07$ ");
    t.note_input();
    t.feed(typed.as_bytes());
    t
}

fn moves(moves: isize) -> Option<PromptEdit> {
    Some(PromptEdit { moves, deletes: 0 })
}

#[test]
fn click_moves_the_cursor_within_the_command_line() {
    let t = at_prompt("echo hello");
    assert_eq!(t.click_to_move(1, 7, false), moves(-5));
    assert_eq!(t.click_to_move(1, 7, true), moves(-4));
    // On the prompt: to the line's start; past the text: to its end.
    assert_eq!(t.click_to_move(1, 0, false), moves(-10));
    assert_eq!(t.click_to_move(1, 18, false), None);
    // Rows below the command line clamp to its end, rows above to its start.
    assert_eq!(t.click_to_move(3, 4, false), None);
    assert_eq!(t.click_to_move(0, 1, false), moves(-10));
}

#[test]
fn click_follows_wrapped_lines_and_wide_characters() {
    // 20 columns: `$ ` and 25 characters wrap onto a second row.
    let t = at_prompt("aaaaaaaaaaaaaaaaaabbbbbbb");
    assert_eq!(t.cursor_screen_point(), (2, 7));
    assert_eq!(t.click_to_move(1, 2, false), moves(-25));
    assert_eq!(t.click_to_move(2, 0, false), moves(-7));
    let t = at_prompt("a\u{4f60}\u{597d}b");
    // `a` at 2, wide characters at 3-4 and 5-6, `b` at 7.
    assert_eq!(t.click_to_move(1, 4, false), moves(-2));
    assert_eq!(t.click_to_move(1, 3, false), moves(-3));
}

#[test]
fn no_click_moves_without_a_waiting_prompt() {
    let mut t = term();
    t.feed(b"$ echo");
    assert_eq!(t.click_to_move(0, 2, false), None);
    let mut t = at_prompt("ls");
    t.feed(b"\x1b]133;C\x07\r\n");
    assert_eq!(t.click_to_move(1, 2, false), None);
}

#[test]
fn at_prompt_only_while_the_shell_waits() {
    let mut t = term();
    t.feed(b"$ echo");
    assert!(!t.at_prompt(), "no shell integration");
    let mut t = at_prompt("ls");
    assert!(t.at_prompt());
    t.feed(b"\x1b]133;C\x07\r\n");
    assert!(!t.at_prompt(), "a command runs");
}

#[test]
fn input_starts_at_the_cursor_before_anything_is_typed() {
    let mut t = term();
    t.feed(b"\x1b]133;A\x07$ ");
    assert_eq!(t.click_to_move(0, 0, false), None);
    t.note_input();
    t.feed(b"ab");
    assert_eq!(t.click_to_move(0, 0, false), moves(-2));
}

#[test]
fn selection_on_the_command_line_deletes() {
    let mut t = at_prompt("echo hello");
    t.start_selection(SelectionKind::Simple, 1, 7, Side::Left);
    t.update_selection(1, 11, Side::Right);
    assert_eq!(t.selection_edit(), Some(PromptEdit { moves: 0, deletes: 5 }));
    t.start_selection(SelectionKind::Simple, 1, 2, Side::Left);
    t.update_selection(1, 5, Side::Right);
    assert_eq!(t.selection_edit(), Some(PromptEdit { moves: -6, deletes: 4 }));
    // A whole-line selection keeps to the command line.
    t.start_selection(SelectionKind::Lines, 1, 0, Side::Left);
    assert_eq!(t.selection_edit(), Some(PromptEdit { moves: 0, deletes: 10 }));
    // Output alone is no edit.
    t.start_selection(SelectionKind::Simple, 0, 0, Side::Left);
    t.update_selection(0, 2, Side::Right);
    assert_eq!(t.selection_edit(), None);
}

// Rough backend comparison: `cargo test --release -p boo-term bench_ -- --ignored --nocapture`.
#[test]
#[ignore]
fn bench_feed_and_cells() {
    use std::time::Instant;
    let mut t = Terminal::new(TermSize::new(200, 50), 10_000);
    let mut chunk = Vec::new();
    for i in 0..2000 {
        chunk.extend_from_slice(format!("\x1b[3{}mline {i} ", i % 8).as_bytes());
        chunk.extend_from_slice("plain ascii text with some ünïcödé 日本語 ".repeat(3).as_bytes());
        chunk.extend_from_slice(b"\x1b[0m\r\n");
    }
    let start = Instant::now();
    let mut bytes = 0;
    for _ in 0..50 {
        t.feed(&chunk);
        bytes += chunk.len();
    }
    let feed = start.elapsed();
    let start = Instant::now();
    let mut n = 0;
    for _ in 0..200 {
        n += t.cells().count();
    }
    let cells = start.elapsed();
    // A line of output per frame: the screen scrolls, every row redraws.
    let start = Instant::now();
    for i in 0..200 {
        t.feed(format!("\x1b[1mframe {i}\x1b[0m {}\r\n", "日本語 text ".repeat(10)).as_bytes());
        n += t.cells().count();
    }
    let scrolled = start.elapsed();
    eprintln!(
        "feed: {} MB in {feed:?} ({:.0} MB/s); cells: 200 frames x {} in {cells:?} ({:?}/frame); line + cells: {:?}/frame",
        bytes / 1_000_000,
        bytes as f64 / 1e6 / feed.as_secs_f64(),
        n / 400,
        cells / 200,
        scrolled / 200
    );
}

// Ghostty clusters graphemes (mode 2027): a ZWJ sequence and a flag are one wide cell each.
#[cfg(ghostty_core)]
#[test]
fn emoji_sequences_take_one_wide_cell() {
    let mut t = term();
    t.feed("👨\u{200d}👩\u{200d}👧🇩🇪x".as_bytes());
    let cells: Vec<CellView> = t.cells().take(5).collect();
    assert_eq!(cells[0].c, '👨');
    assert_eq!(cells[0].zerowidth, vec!['\u{200d}', '👩', '\u{200d}', '👧']);
    assert_eq!(cells[2].c, '🇩');
    assert_eq!(cells[2].zerowidth, vec!['🇪']);
    assert_eq!(cells[4].c, 'x');
}

#[test]
fn prompt_marks_follow_a_reflow() {
    // A wrapped output line above the prompt moves it up when widened and
    // down when narrowed.
    let mut t = Terminal::new(TermSize::new(10, 8), 100);
    t.feed(b"\x1b]133;A\x07$ ");
    t.note_input();
    t.feed(b"ls\r\n\x1b]133;C\x07");
    t.feed(&[b'x'; 25]);
    t.feed(b"\r\n\x1b]133;A\x07$ ");
    t.note_input();
    t.feed(b"echo hi");
    assert_eq!(t.cursor(), (4, 9));
    assert_eq!(t.click_to_move(4, 4, false), moves(-5));

    t.resize(TermSize::new(40, 8));
    assert!(t.at_prompt());
    assert_eq!(t.cursor(), (2, 9));
    assert_eq!(t.click_to_move(2, 4, false), moves(-5));
    assert_eq!(t.click_to_move(1, 0, false), moves(-7), "above the command line");

    t.resize(TermSize::new(6, 8));
    assert!(t.at_prompt());
    // `$ echo hi` wraps after `$ echo`; the cores differ in how much
    // history the reflow takes, so go by the cursor row.
    let (row, col) = t.cursor();
    assert_eq!(col, 3);
    assert_eq!(t.click_to_move(row - 1, 4, false), moves(-5));
    assert_eq!(t.click_to_move(row, 0, false), moves(-3));
}

/// The rows of `t` that changed since `before` was read.
fn changed_rows(t: &mut Terminal, before: &[u64]) -> Vec<usize> {
    let now = t.row_generations();
    (0..now.len()).filter(|&row| before.get(row) != Some(&now[row])).collect()
}

#[test]
fn one_read_sees_the_rows_of_every_feed_since_the_last() {
    let mut t = Terminal::new(TermSize::new(20, 6), 100);
    t.feed(b"start");
    let before = t.row_generations().to_vec();
    assert_eq!(changed_rows(&mut t, &before), Vec::<usize>::new());
    let generation = t.generation();
    t.feed(b"\x1b[3;1Hthree");
    t.feed(b"\x1b[5;1Hfive");
    assert!(t.generation() > generation);
    // The text is right before anyone reads the changed rows.
    assert_eq!(row_text(&t, 2), "three");
    let changed = changed_rows(&mut t, &before);
    assert!(changed.contains(&2) && changed.contains(&4), "{changed:?}");
    assert!(!changed.contains(&5), "{changed:?}");
    assert_eq!(row_text(&t, 2), "three");
    assert_eq!(row_text(&t, 4), "five");
}

#[test]
fn a_resize_there_and_back_and_a_selection_change_every_row() {
    let mut t = Terminal::new(TermSize::new(20, 6), 100);
    t.feed(b"start");
    let before = t.row_generations().to_vec();
    t.resize(TermSize::new(30, 8));
    t.resize(TermSize::new(20, 6));
    assert_eq!(changed_rows(&mut t, &before).len(), 6);
    let before = t.row_generations().to_vec();
    t.start_selection(SelectionKind::Simple, 0, 0, Side::Left);
    t.feed(b"x");
    assert_eq!(changed_rows(&mut t, &before).len(), 6);
    t.resize(TermSize::new(20, 9));
    assert_eq!(t.row_generations().len(), 9);
}

#[test]
fn the_cursor_style_is_the_one_of_the_last_feed() {
    let mut t = term();
    t.feed(b"\x1b[6 q");
    assert_eq!(t.cursor_style().map(|style| style.shape), Some(CursorShape::Beam));
    t.feed(b"\x1b[4 q");
    assert_eq!(t.cursor_style().map(|style| style.shape), Some(CursorShape::Underline));
}
