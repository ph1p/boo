use super::*;
use boo_term::{CellView, Color, Flags};
use std::time::{Duration, Instant};

/// Polls until the terminal a worker opens for `tab` is registered.
fn wait_opened(frontend: &mut PtyFrontend, tab: Id) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        frontend.poll();
        if frontend.has_terminal(tab) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn wait_for(frontend: &PtyFrontend, tab: Id, pred: impl Fn(&str) -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if frontend.read_screen(tab, None).is_some_and(|screen| pred(&screen)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn entry(id: &str, alive: bool, clients: u16) -> boo_server::proto::Entry {
    boo_server::proto::Entry {
        id: id.into(),
        pid: 1,
        cwd: None,
        alive,
        cols: 80,
        rows: 24,
        exit_code: None,
        clients,
        fg_pid: 0,
        fg_name: String::new(),
        fg_cmd: String::new(),
    }
}

#[test]
#[cfg(unix)]
fn a_remote_foreground_has_a_name_and_no_local_pid() {
    use crate::remote_hosts::Foreground;
    let found = remote_foreground("t1", |id| {
        assert_eq!(id, "t1");
        Some(Foreground { shell_pid: 10, pid: 77, name: "claude".into(), cmd: "claude --resume".into() })
    })
    .unwrap();
    assert_eq!(found.pid, None);
    assert_eq!(found.name, "claude");
    assert_eq!(found.agent_kind(), Some(boo_core::agents::kind::AgentKind::ClaudeCode));
    assert_eq!(remote_foreground("gone", |_| None), None);
}

#[test]
fn only_alive_unreferenced_unattached_terminals_are_orphans() {
    let entries = [
        entry("orphan", true, 0),
        entry("used", true, 0),
        entry("attached", true, 1),
        entry("dead", false, 0),
        entry("old-daemon", true, boo_server::proto::CLIENTS_UNKNOWN),
    ];
    let referenced: HashSet<String> = ["used".to_string()].into();
    assert_eq!(orphans(&entries, &referenced), vec!["orphan".to_string()]);
}

#[test]
fn the_lost_notice_is_dim_and_names_the_host() {
    let notice = lost_notice("devbox");
    assert!(notice.contains("devbox"));
    assert!(notice.contains("\x1b[2m") && notice.ends_with("\x1b[0m\r\n"));
}

#[test]
fn command_output_shows_on_screen() {
    let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
    let tab = Id::new();
    assert!(frontend.open_terminal_in(tab, Id::new(), "/tmp", Some("printf 'h%s\\n' i")));
    assert!(frontend.has_terminal(tab));
    let shown = wait_for(&frontend, tab, |screen| {
        // A prompt drawn late can share the line (root gets "# hi" on Linux).
        screen.lines().any(|line| line.trim_end().ends_with("hi"))
    });
    assert!(shown, "screen: {:?}", frontend.read_screen(tab, None));
    assert!(frontend.shell_pid(tab).is_some());
    frontend.close_terminal(tab);
    assert!(!frontend.has_terminal(tab));
}

#[test]
fn terminals_get_boo_variables() {
    let mut frontend = PtyFrontend::new(Some("/tmp/boo-test.sock".into())).with_shell("/bin/sh");
    let tab = Id::new();
    let pane = Id::new();
    frontend.open_terminal_in(tab, pane, "/tmp", None);
    frontend.send_text(tab, "echo \"[$BOO_TERM|$BOO_TAB_ID|$BOO_PANE_ID|$BOO_SOCK]\"", true);
    let expected = format!("[1|{tab}|{pane}|/tmp/boo-test.sock]");
    // The line is longer than the 80 columns, so it wraps.
    let shown = wait_for(&frontend, tab, |screen| screen.replace('\n', "").contains(&expected));
    assert!(shown, "screen: {:?}", frontend.read_screen(tab, None));
    let token = frontend.terminals[&tab].token.clone();
    assert_eq!(frontend.tab_for_token(&token), Some(tab));
    assert_eq!(frontend.spawn_pane(tab), Some(pane));
}

#[test]
fn shell_integration_reports_commands_not_titles() {
    let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
    let tab = Id::new();
    let script = r"printf '\033]2;BOO_CMD:cmd_start;make\007\033]2;BOO_CMD:cmd_end;1\007'; exit 0";
    frontend.open_terminal_in(tab, Id::new(), "/tmp", Some(script));
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut events = Vec::new();
    while Instant::now() < deadline && !events.contains(&TerminalEvent::Exited { tab }) {
        events.extend(frontend.poll());
        std::thread::sleep(Duration::from_millis(20));
    }
    let started = TerminalEvent::CommandStarted { tab, command: "make".into() };
    let ended = TerminalEvent::CommandEnded { tab, exit_code: Some(1) };
    assert!(events.contains(&started) && events.contains(&ended), "{events:?}");
    assert!(!events.iter().any(|event| matches!(event, TerminalEvent::Title { .. })));
}

#[test]
fn an_exited_shell_is_reported_once() {
    let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
    let tab = Id::new();
    frontend.open_terminal_in(tab, Id::new(), "/tmp", Some("exit 0"));
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut events = Vec::new();
    while Instant::now() < deadline && !events.contains(&TerminalEvent::Exited { tab }) {
        events.extend(frontend.poll());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(events.contains(&TerminalEvent::Exited { tab }));
    assert!(!frontend.has_terminal(tab));
    assert!(frontend.poll().is_empty());
}

#[test]
fn a_closed_terminal_lives_on_until_revived_or_reaped() {
    let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
    frontend.set_close_retention(Duration::from_secs(60));
    let (kept, expired) = (Id::new(), Id::new());
    assert!(frontend.open_terminal_in(kept, Id::new(), "/tmp", Some("printf kept")));
    assert!(frontend.open_terminal_in(expired, Id::new(), "/tmp", None));
    let pid = frontend.shell_pid(kept).unwrap();
    frontend.keep_for_undo(&[kept, expired]);
    frontend.close_terminal(kept);
    // Retired: hidden from every lookup, so a sync does not close it again.
    assert!(!frontend.has_terminal(kept));
    assert!(!frontend.terminals().contains(&kept));
    assert!(frontend.session(kept).is_none());
    assert!(frontend.poll().is_empty());
    assert!(frontend.revive_terminal(kept));
    assert_eq!(frontend.shell_pid(kept), Some(pid), "the same process");
    assert!(wait_for(&frontend, kept, |screen| screen.contains("kept")));
    assert!(!frontend.revive_terminal(Id::new()));

    // A zero window drops the terminal at once; an elapsed one reaps it.
    frontend.set_close_retention(Duration::from_millis(1));
    frontend.close_terminal(expired);
    std::thread::sleep(Duration::from_millis(20));
    frontend.poll();
    assert!(!frontend.revive_terminal(expired));
    frontend.set_close_retention(Duration::ZERO);
    frontend.keep_for_undo(&[kept]);
    frontend.close_terminal(kept);
    assert!(!frontend.revive_terminal(kept));
}

#[test]
fn discarding_retired_terminals_forgets_them() {
    let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
    frontend.set_close_retention(Duration::from_secs(60));
    let tab = Id::new();
    assert!(frontend.open_terminal_in(tab, Id::new(), "/tmp", None));
    frontend.keep_for_undo(&[tab]);
    frontend.close_terminal(tab);
    frontend.discard_retired();
    assert!(!frontend.revive_terminal(tab));
}

fn cell(row: usize, col: usize, c: char, fg: Color, flags: Flags) -> CellView {
    CellView { row, col, c, fg, bg: Color::Background, flags, zerowidth: Vec::new(), selected: false }
}

#[test]
fn styled_screen_writes_sgr_on_style_changes() {
    let plain = Color::Foreground;
    let cells = vec![
        cell(0, 0, 'a', plain, Flags::empty()),
        cell(0, 1, 'b', Color::Indexed(1), Flags::BOLD),
        cell(0, 2, ' ', plain, Flags::empty()),
        cell(1, 0, 'c', Color::Rgb(boo_term::Rgb { r: 1, g: 2, b: 3 }), Flags::empty()),
        cell(1, 1, 'd', Color::Indexed(200), Flags::empty()),
        cell(2, 0, ' ', plain, Flags::empty()),
    ];
    assert_eq!(styled_screen(cells.into_iter()), "a\x1b[0;1;31mb\r\n\x1b[0;38;2;1;2;3mc\x1b[0;38;5;200md\x1b[0m");
}

#[test]
fn daemon_socket_follows_the_control_socket() {
    if std::env::var_os("BOO_SERVER_SOCK").is_some() {
        return;
    }
    let derive = |path: &str| daemon_socket_for(std::path::Path::new(path));
    assert_eq!(derive("/h/.boo/run/boo.sock"), PathBuf::from("/h/.boo/run/server.sock"));
    assert_eq!(derive("/h/.boo/run/boo-dev.sock"), PathBuf::from("/h/.boo/run/server-dev.sock"));
    assert_eq!(derive("/tmp/x.sock"), PathBuf::from("/tmp/server-x.sock"));
}

/// Terminals in the daemon outlive the frontend: a new one reattaches by the saved id and a
/// closed tab ends its terminal.
#[cfg(unix)]
#[test]
fn persistent_terminals_survive_the_frontend_and_end_on_close() {
    use boo_server::server::{Config, Server};
    let dir = std::env::temp_dir().join(format!("ba-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("s");
    let server = Server::bind(Config::new(&socket)).unwrap();
    let handle = std::thread::spawn(move || server.run().unwrap());
    let client = DaemonClient::connect(&socket).unwrap();

    let tab = Id::new();
    let mut first = PtyFrontend::new(None).with_shell("/bin/sh");
    first.daemon = Some(client.clone());
    assert!(first.open_terminal(tab, "/tmp", None));
    assert!(!first.has_terminal(tab), "a daemon terminal opens off the calling thread");
    // Sent before the shell is up, typed once it is.
    assert!(first.send_text(tab, "echo persisted-mark", true));
    assert!(wait_opened(&mut first, tab));
    assert!(wait_for(&first, tab, |screen| screen.contains("persisted-mark")));
    let id = terminal_ids().get(&tab).cloned().expect("tab registered");
    let token = first.terminals.get(&tab).unwrap().token.clone();
    assert_eq!(token, id, "the id doubles as the token");
    drop(first);
    assert!(client.list().unwrap().iter().any(|entry| entry.id == id && entry.alive));

    let mut second = PtyFrontend::new(None).with_shell("/bin/sh");
    second.daemon = Some(client.clone());
    assert!(second.open_terminal(tab, "/tmp", None));
    assert!(wait_opened(&mut second, tab));
    assert!(wait_for(&second, tab, |screen| screen.contains("persisted-mark")));
    assert_eq!(second.tab_for_token(&id), Some(tab));

    // Closed while its worker still opens it: the terminal ends once it is up.
    let closed = Id::new();
    assert!(second.open_terminal(closed, "/tmp", None));
    second.close_terminal(closed);
    second.close_terminal(tab);
    assert!(!terminal_ids().contains_key(&tab));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !client.list().unwrap().is_empty() && Instant::now() < deadline {
        second.poll();
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(client.list().unwrap().is_empty());
    client.shutdown().unwrap();
    handle.join().unwrap();
}

/// Runs a program that reads the clipboard (OSC 52), answers it with
/// `answer` and returns what the program printed of the reply.
fn clipboard_reply(answer: Option<&str>, reply_len: usize) -> String {
    let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
    let tab = Id::new();
    // Raw mode, so the reply reaches `dd` without a newline; `tr` keeps the
    // escape bytes off the screen.
    let script = format!(
        "stty raw -echo; printf '\\033]52;c;?\\007'; r=$(dd bs=1 count={reply_len} 2>/dev/null); stty sane; \
         printf '[%s]\\n' \"$r\" | tr -d '\\033\\007'; sleep 10"
    );
    frontend.open_terminal_in(tab, Id::new(), "/tmp", Some(&script));
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut asked = false;
    while Instant::now() < deadline && !asked {
        asked = frontend.poll().contains(&TerminalEvent::ClipboardRead { tab });
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(asked, "screen: {:?}", frontend.read_screen(tab, None));
    frontend.answer_clipboard_read(tab, answer);
    // The reply may follow a shell prompt on the same line (Linux).
    let printed =
        |screen: &str| screen.lines().find_map(|line| line.find("[]52").map(|at| line[at..].trim_end().to_string()));
    let shown = wait_for(&frontend, tab, |screen| printed(screen).is_some());
    let screen = frontend.read_screen(tab, None).unwrap_or_default();
    assert!(shown, "no reply printed; screen: {screen:?}");
    let line = printed(&screen).unwrap_or_default();
    frontend.close_terminal(tab);
    line
}

#[test]
fn a_clipboard_read_gets_the_allowed_text_or_nothing() {
    assert_eq!(clipboard_reply(Some("hi"), 12), "[]52;c;aGk=]");
    assert_eq!(clipboard_reply(None, 8), "[]52;c;]");
}

#[test]
#[cfg(unix)]
fn a_multi_line_message_is_pasted_then_submitted() {
    let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
    let tab = Id::new();
    let program = r"stty -echo; printf '\033[?2004hready\n'; cat -v";
    frontend.open_terminal_in(tab, Id::new(), "/tmp", Some(program));
    assert!(wait_for(&frontend, tab, |screen| screen.lines().any(|line| line.trim_end() == "ready")));
    assert!(frontend.send_text(tab, "one\ntwo", true));
    // The return comes after the paste's end marker, not inside it.
    let shown = wait_for(&frontend, tab, |screen| screen.contains("^[[200~one") && screen.contains("two^[[201~"));
    assert!(shown, "screen: {:?}", frontend.read_screen(tab, None));
}

#[test]
fn a_second_message_waits_for_the_first_ones_return() {
    let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
    let tab = Id::new();
    let program = r"stty -echo; printf '\033[?2004hready\n'; cat -v";
    frontend.open_terminal_in(tab, Id::new(), "/tmp", Some(program));
    assert!(wait_for(&frontend, tab, |screen| screen.lines().any(|line| line.trim_end() == "ready")));
    assert!(frontend.send_text(tab, "one\ntwo", true));
    assert!(frontend.send_text(tab, "three\nfour", true));
    // Each paste ends its own line: the first one's return came before the
    // second paste, not after both.
    let ended = |screen: &str, end: &str| screen.lines().any(|line| line.trim_end() == end);
    let shown = wait_for(&frontend, tab, |screen| ended(screen, "two^[[201~") && ended(screen, "four^[[201~"));
    assert!(shown, "screen: {:?}", frontend.read_screen(tab, None));
}

/// A reattach replays long output in pieces; a resize asked meanwhile waits
/// until the old screen is rebuilt, then lands.
#[cfg(unix)]
#[test]
fn a_resize_during_a_long_replay_lands_after_it() {
    use boo_server::server::{Config, Server};
    let dir = std::env::temp_dir().join(format!("bl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("s");
    let server = Server::bind(Config::new(&socket)).unwrap();
    let handle = std::thread::spawn(move || server.run().unwrap());
    let client = DaemonClient::connect(&socket).unwrap();

    let size = TermSize { cols: 80, rows: 24 };
    let options = SpawnOptions {
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), "seq 1 30000; echo replay-end; sleep 30".into()],
        cwd: None,
        env: Vec::new(),
        size,
    };
    let first = Session::spawn_in_daemon(&client, "long", options, SCROLLBACK, || {}).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !first.read_text().contains("replay-end") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(first);

    let second = Session::attach_daemon(&client, "long", size, SCROLLBACK, || {}).unwrap();
    let wider = TermSize { cols: 120, rows: 40 };
    second.resize(wider).unwrap();
    let settled =
        |session: &Session| session.read_text().contains("replay-end") && lock(&session.terminal()).size() == wider;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !settled(&second) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(settled(&second), "screen: {:?}", second.read_text());
    second.terminate();
    client.shutdown().unwrap();
    handle.join().unwrap();
}

/// Keys typed while a launch command waits for the shell go after it.
#[test]
fn keys_typed_during_the_launch_wait_follow_it() {
    let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
    let tab = Id::new();
    // sh has no line editor and keeps echoing, so the launch waits its
    // whole time and the keys below arrive first.
    assert!(frontend.open_terminal_in(tab, Id::new(), "/tmp", Some("echo launched")));
    let session = frontend.session(tab).expect("session");
    session.write_input(b"echo typed\n").unwrap();
    // Output can land after a prompt (`$ typed`).
    let line =
        |screen: &str, text: &str| screen.lines().position(|line| line.trim_end().trim_start_matches("$ ") == text);
    let shown = wait_for(&frontend, tab, |screen| line(screen, "typed").and(line(screen, "launched")).is_some());
    let screen = frontend.read_screen(tab, None).unwrap_or_default();
    assert!(shown, "screen: {screen:?}");
    assert!(line(&screen, "launched") < line(&screen, "typed"), "screen: {screen:?}");
}
