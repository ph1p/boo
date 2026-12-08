use super::tabs::last_output;
use super::*;

#[test]
fn last_output_reads_the_tabs_last_command() {
    let tab = Id::new();
    let other = Id::new();
    let log = vec![
        boo_app::CommandRecord { seq: 1, tab, command: "make".into(), end: None },
        boo_app::CommandRecord { seq: 2, tab, command: "make".into(), end: Some((Some(2), 0.5)) },
        boo_app::CommandRecord { seq: 3, tab: other, command: "ls".into(), end: None },
    ];
    let screen = "$ make\nerror: boom\n$";
    let captured = last_output(&log, tab, screen).unwrap();
    assert_eq!(captured.text, "error: boom");
    assert_eq!(captured.command.as_deref(), Some("make"));
    assert_eq!(captured.exit_code, Some(2));
    assert!(captured.finished);
    assert!(last_output(&log, Id::new(), screen).is_none());
}
