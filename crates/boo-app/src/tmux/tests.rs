use super::client::{label_for_test, quote_for_test, split_for_test, to_open_for_test};
use super::{Client, HostAction};
use boo_core::tmux::WindowInfo;
use boo_core::Id;
use std::sync::{Arc, Mutex};

/// A client whose commands land in the returned buffer.
fn client() -> (Arc<Mutex<Client>>, Arc<Mutex<String>>) {
    let written = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&written);
    let write = Box::new(move |bytes: &[u8]| sink.lock().unwrap().push_str(&String::from_utf8_lossy(bytes)));
    let client = Client::new(Id::new(), write, Box::new(|_: &str| {}), None, None);
    (client, written)
}

/// What the client reports, without the menu refreshes.
fn feed(client: &Arc<Mutex<Client>>, lines: &[&str]) -> Vec<HostAction> {
    lines
        .iter()
        .flat_map(|line| Client::line(client, line.as_bytes()))
        .filter(|action| !matches!(action, HostAction::Refresh))
        .collect()
}

/// The reply to the oldest command still waiting.
fn reply(client: &Arc<Mutex<Client>>, number: u32, lines: &[&str]) -> Vec<HostAction> {
    let begin = format!("%begin 1700000000 {number} 1");
    let end = format!("%end 1700000000 {number} 1");
    let mut all = vec![begin.as_str()];
    all.extend_from_slice(lines);
    all.push(end.as_str());
    feed(client, &all)
}

fn take(written: &Arc<Mutex<String>>) -> String {
    std::mem::take(&mut *written.lock().unwrap())
}

#[test]
fn attach_asks_the_version_then_lists_windows() {
    let (client, written) = client();
    // The reply to the command that started tmux waits for nobody.
    feed(&client, &["%begin 1700000000 1 0", "%end 1700000000 1 0"]);
    feed(&client, &["%session-changed $1 main"]);
    assert_eq!(take(&written), "display -p '#{version}'\n");

    reply(&client, 2, &["3.6b"]);
    let sent = take(&written);
    assert!(sent.contains("refresh-client -B 'boo-cwd:%*:#{pane_current_path}'"), "{sent}");
    assert!(sent.contains("refresh-client -B 'boo-cmd:%*:#{pane_current_command}'"), "{sent}");
    assert!(sent.ends_with("list-sessions -F '#{session_name}'\nlist-windows -F '#{window_id} #{window_active} #{window_layout} #{pane_id} #{window_zoomed_flag} #{window_name}'\n"), "{sent}");

    // Two subscriptions, the session list, then the window list.
    reply(&client, 3, &[]);
    reply(&client, 4, &[]);
    reply(&client, 5, &["main"]);
    let actions = reply(&client, 6, &["@1 1 b25d,80x24,0,0,0 %0 0 editor"]);
    let [HostAction::OpenWindow { window, name, panes, focus, zoomed, .. }] = actions.as_slice() else {
        panic!("one window opens");
    };
    assert_eq!((window.as_str(), name.as_str(), panes.len(), *focus, *zoomed), ("@1", "editor", 1, true, None));
    assert!(lock_owns(&client, panes[0].tab));
    let sent = take(&written);
    assert_eq!(sent, "capture-pane -p -e -J -t %0 -S -1000 ; display -p -t %0 '#{cursor_x} #{cursor_y}'\n");
}

fn lock_owns(client: &Arc<Mutex<Client>>, tab: Id) -> bool {
    client.lock().unwrap().owns_tab(tab)
}

#[test]
fn an_error_reply_still_answers_its_command() {
    let (client, written) = client();
    feed(&client, &["%session-changed $1 main"]);
    take(&written);
    // An old tmux without `#{version}`: no subscriptions, only the lists.
    feed(&client, &["%begin 1700000000 2 1", "unknown format", "%error 1700000000 2 1"]);
    assert_eq!(take(&written), "list-sessions -F '#{session_name}'\nlist-windows -F '#{window_id} #{window_active} #{window_layout} #{pane_id} #{window_zoomed_flag} #{window_name}'\n");
}

#[test]
fn notifications_inside_a_reply_are_data() {
    let (client, written) = client();
    feed(&client, &["%session-changed $1 main"]);
    take(&written);
    let actions = reply(&client, 2, &["%window-add @9"]);
    assert!(actions.is_empty());
    assert!(!take(&written).contains("@9"));
}

#[test]
fn layout_changes_split_and_close_panes() {
    let (client, written) = client();
    feed(&client, &["%session-changed $1 main"]);
    feed(&client, &["%begin 1 2 1", "%error 1 2 1"]);
    reply(&client, 3, &["main"]);
    reply(&client, 4, &["@1 1 b25d,80x24,0,0,0 %0 0 shell"]);
    take(&written);

    let actions = feed(
        &client,
        &["%layout-change @1 1a2b,80x24,0,0{40x24,0,0,0,39x24,41,0,1} 1a2b,80x24,0,0{40x24,0,0,0,39x24,41,0,1} *"],
    );
    let [HostAction::Layout { window, panes, zoomed, .. }] = actions.as_slice() else { panic!("a new layout") };
    assert_eq!((window.as_str(), panes.len(), *zoomed), ("@1", 1, None));
    assert!(take(&written).contains("capture-pane -p -e -J -t %1"));

    let actions = feed(&client, &["%window-renamed @1 logs", "%window-close @1", "%window-renamed @1 gone"]);
    assert!(
        matches!(actions.as_slice(), [HostAction::Rename { name, .. }, HostAction::CloseWindow { .. }] if name == "logs")
    );
}

#[test]
fn ending_reports_once() {
    let (client, _) = client();
    let mut client = client.lock().unwrap();
    assert!(matches!(client.ended().as_slice(), [HostAction::Ended]));
    assert!(client.ended().is_empty());
}

#[test]
fn quoting_keeps_tmux_arguments_whole() {
    assert_eq!(quote_for_test("it's"), "'it'\\''s'");
    assert_eq!(quote_for_test("a\nb;c"), "'ab;c'");
}

fn window(id: &str, active: bool) -> WindowInfo {
    WindowInfo {
        id: id.into(),
        active,
        layout: String::new(),
        active_pane: "%0".into(),
        zoomed: false,
        name: id.into(),
    }
}

#[test]
fn to_open_picks_the_chosen_windows() {
    let ids = |windows: Vec<WindowInfo>| windows.into_iter().map(|window| window.id).collect::<Vec<_>>().join(" ");
    let all = || vec![window("@1", false), window("@2", false), window("@3", true)];
    let (open, rest) = to_open_for_test(all(), None);
    assert_eq!((ids(open), ids(rest)), ("@1 @2 @3".into(), String::new()));
    let (open, rest) = to_open_for_test(all(), Some(&[]));
    assert_eq!((ids(open), ids(rest)), ("@3".into(), "@1 @2".into()));
    let (open, rest) = to_open_for_test(all(), Some(&["@2".to_string()]));
    assert_eq!((ids(open), ids(rest)), ("@2".into(), "@1 @3".into()));
}

#[test]
fn sessions_get_readable_labels() {
    assert_eq!(label_for_test(""), "tmux");
    assert_eq!(label_for_test("0"), "session 0");
    assert_eq!(label_for_test("work"), "work");
}

#[test]
fn more_windows_than_the_limit_wait_for_a_choice() {
    let (client, written) = client();
    client.lock().unwrap().options.window_limit = 2;
    feed(&client, &["%session-changed $1 main"]);
    feed(&client, &["%begin 1 2 1", "%error 1 2 1"]);
    reply(&client, 3, &["main", "other"]);
    let windows =
        ["@1 0 b25d,80x24,0,0,0 %0 0 one", "@2 1 b25d,80x24,0,0,1 %1 0 two", "@3 0 b25d,80x24,0,0,2 %2 0 three"];
    assert!(reply(&client, 4, &windows).is_empty());
    take(&written);
    let view = client.lock().unwrap().view();
    assert_eq!(view.label, "main");
    assert_eq!(view.sessions, ["other"]);
    let choices = view.choosing.expect("the chooser shows");
    assert_eq!(
        choices.iter().map(|choice| (choice.id.as_str(), choice.active)).collect::<Vec<_>>(),
        [("@1", false), ("@2", true), ("@3", false)]
    );

    let actions = {
        let mut client = client.lock().unwrap();
        client.choose(Some(Vec::new()));
        client.take_actions()
    };
    let opened: Vec<&str> = actions
        .iter()
        .filter_map(|action| match action {
            HostAction::OpenWindow { window, .. } => Some(window.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(opened, ["@2"]);
    let view = client.lock().unwrap().view();
    assert!(view.choosing.is_none());
    assert_eq!(view.unopened, [("@1".to_string(), "one".to_string()), ("@3".to_string(), "three".to_string())]);

    client.lock().unwrap().open_unopened("@3");
    assert_eq!(take(&written).lines().last(), Some("display -p -t @3 '#{window_id} #{window_active} #{window_layout} #{pane_id} #{window_zoomed_flag} #{window_name}'"));
    assert_eq!(client.lock().unwrap().view().unopened.len(), 1);
}

/// A real `tmux -CC` in a real terminal: its window opens with a live pane
/// that types and shows, and Esc in the gateway detaches. Skipped without tmux.
#[cfg(unix)]
#[test]
fn a_real_tmux_attaches_through_the_gateway() {
    use boo_term::{Session, SpawnOptions, TermSize};
    use std::time::{Duration, Instant};

    if boo_core::process::command("tmux").arg("-V").output().is_err() {
        return;
    }
    let socket = format!("boo-test-{}", std::process::id());
    let args = ["-u", "TMUX", "tmux", "-L", &socket, "-f", "/dev/null", "-CC", "new-session", "-x", "80", "-y", "24"];
    let mut args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    args.push("printf boo-ready; exec cat".into());
    let options = SpawnOptions {
        program: Some("/usr/bin/env".into()),
        args,
        size: TermSize::new(80, 24),
        ..SpawnOptions::default()
    };
    let gateway = Arc::new(Session::spawn(options, 100).expect("tmux starts"));
    let tab = Id::new();
    super::GatewaySink::install(tab, &gateway, None);

    let wait = |what: &str, found: &mut dyn FnMut(HostAction) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if super::take_actions().into_iter().any(|(_, action)| found(action)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = boo_core::process::command("tmux").args(["-L", &socket, "kill-server"]).status();
        panic!("no {what}");
    };
    let mut pane = None;
    wait("window", &mut |action| match action {
        HostAction::OpenWindow { mut panes, .. } => {
            pane = panes.pop().map(|pane| pane.session);
            true
        }
        _ => false,
    });
    assert!(super::is_gateway(tab));
    let pane = pane.expect("a pane");
    assert!(pane.wait_for_text(Duration::from_secs(10), |text| text.contains("boo-ready")), "{}", pane.read_text());
    pane.write_input(b"typed\r").unwrap();
    assert!(pane.wait_for_text(Duration::from_secs(10), |text| text.contains("typed")), "{}", pane.read_text());

    gateway.write_input(b"\x1b").unwrap();
    wait("end", &mut |action| matches!(action, HostAction::Ended));
    assert!(!super::is_gateway(tab));
    let _ = boo_core::process::command("tmux").args(["-L", &socket, "kill-server"]).status();
}

#[test]
fn a_command_list_splits_where_tmux_does() {
    assert_eq!(split_for_test("new-window ; split-window -h"), ["new-window", "split-window -h"]);
    assert_eq!(split_for_test(r"bind x send-keys \; ; list-keys;"), [r"bind x send-keys \;", "list-keys"]);
    assert_eq!(split_for_test("display 'a ; b'; display \"c ; d\""), ["display 'a ; b'", "display \"c ; d\""]);
    assert_eq!(split_for_test("display a;b"), ["display a;b"]);
    assert!(split_for_test(" ; ").is_empty());
}

#[test]
fn a_command_runs_each_part_on_its_own_line() {
    let (client, written) = client();
    feed(&client, &["%session-changed $1 main"]);
    feed(&client, &["%begin 1 2 1", "%error 1 2 1"]);
    take(&written);
    client.lock().unwrap().run("list-keys ; show -g");
    assert!(take(&written).ends_with("list-keys\nshow -g\n"));
    client.lock().unwrap().rename_session("it's");
    assert_eq!(take(&written), "rename-session -- 'it'\\''s'\n");
}

#[test]
fn killing_a_window_targets_the_one_its_workspace_shows() {
    let (client, written) = client();
    feed(&client, &["%session-changed $1 main"]);
    feed(&client, &["%begin 1 2 1", "%error 1 2 1"]);
    reply(&client, 3, &["main"]);
    reply(&client, 4, &["@1 1 b25d,80x24,0,0,0 %0 0 one", "@2 0 b25d,80x24,0,0,1 %1 0 two"]);
    take(&written);
    let (shown, other) = (Id::new(), Id::new());
    let mut locked = client.lock().unwrap();
    locked.shown_as("@2", shown);
    assert_eq!(locked.window_of(shown), Some(("@2", "two")));
    assert_eq!(locked.window_of(other), None);

    locked.kill_window(other);
    assert_eq!(take(&written), "");
    locked.kill_window(shown);
    assert_eq!(take(&written), "kill-window -t @2\n");
}
