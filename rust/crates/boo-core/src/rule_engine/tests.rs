use super::*;
use crate::rules::RuleSet;

fn set(text: &str) -> RuleSet {
    let (set, problems) = RuleSet::parse(text).expect("parses");
    assert!(problems.is_empty(), "{problems:?}");
    set
}

fn split(bytes: &[u8]) -> (Vec<OutputLine>, LineSplitter) {
    let mut splitter = LineSplitter::default();
    let mut lines = Vec::new();
    splitter.feed(bytes, &mut lines);
    (lines, splitter)
}

fn texts(bytes: &[u8]) -> Vec<String> {
    split(bytes).0.into_iter().map(|line| line.text).collect()
}

fn ctx(process: &str, cwd: &str) -> RuleContext {
    RuleContext { cwd: cwd.into(), process: process.into(), ..RuleContext::default() }
}

fn fired(events: &[RuleEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            RuleEvent::Fire(firing) => Some(firing.rule_id.as_str()),
            RuleEvent::Suspended(_) => None,
        })
        .collect()
}

// MARK: - LineSplitter

#[test]
fn splits_on_newlines_and_strips_escapes() {
    assert_eq!(texts(b"one\r\ntwo\n\x1b[31mred\x1b[0m\n"), ["one", "two", "red"]);
    assert_eq!(texts(b"\x1b]0;title\x07after\n"), ["after"]);
    assert_eq!(texts(b"\x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\\n"), ["link"]);
    assert_eq!(texts(b"\x1bP1$r\x1b\\dcs gone\n"), ["dcs gone"]);
    assert_eq!(texts(b"\x1b(Bcharset\n"), ["charset"]);
    assert_eq!(texts(b"a\x0bb\x0cc\n"), ["a", "b", "c"]);
}

#[test]
fn empty_lines_are_not_emitted() {
    assert_eq!(texts(b"\n\n\x1b[0m\nx\n"), ["x"]);
}

#[test]
fn carriage_return_overwrites_the_line() {
    assert_eq!(texts(b"10%\r50%\r100%\n"), ["100%"]);
    // A CR right before LF keeps the text.
    assert_eq!(texts(b"done\r\n"), ["done"]);
}

#[test]
fn backspace_removes_a_whole_character() {
    assert_eq!(texts(b"abc\x08\x08d\n"), ["ad"]);
    assert_eq!(texts("aé\x08b\n".as_bytes()), ["ab"]);
    assert_eq!(texts(b"\x08\x08x\n"), ["x"]);
}

#[test]
fn tab_is_a_space_and_controls_are_dropped() {
    assert_eq!(texts(b"a\tb\x07\x00c\x7f\n"), ["a bc"]);
}

#[test]
fn cursor_moves_end_the_line() {
    assert_eq!(texts(b"first\x1b[2;1Hsecond\n"), ["first", "second"]);
    assert_eq!(texts(b"a\x1b[Ab\n"), ["a", "b"]);
    assert_eq!(texts(b"a\x1b[3Cb\n"), ["a b"]);
    assert_eq!(texts(b"junk\x1b[2Jclean\n"), ["clean"]);
    assert_eq!(texts(b"keep\x1b[Kmore\n"), ["keepmore"]);
}

#[test]
fn controls_inside_csi_still_run() {
    assert_eq!(texts(b"a\x1b[1\n2Hb\n"), ["a", "b"]);
}

#[test]
fn tracks_the_alternate_screen() {
    let (lines, splitter) = split(b"before\x1b[?1049hfull\nscreen\x1b[?1049lafter\n");
    let tagged: Vec<(&str, bool)> = lines.iter().map(|l| (l.text.as_str(), l.alt_screen)).collect();
    assert_eq!(tagged, [("before", false), ("full", true), ("screen", true), ("after", false)]);
    assert!(!splitter.alt_screen());
    assert!(split(b"\x1b[?47h").1.alt_screen());
    assert!(split(b"\x1b[?25;1047h").1.alt_screen());
    // Not a private mode: ignored.
    assert!(!split(b"\x1b[1049h").1.alt_screen());
}

#[test]
fn partial_line_and_discard() {
    let (lines, mut splitter) = split(b"done\nPassword: ");
    assert_eq!(lines.len(), 1);
    assert_eq!(splitter.partial_line().as_deref(), Some("Password: "));
    splitter.discard_line();
    assert_eq!(splitter.partial_line(), None);
}

#[test]
fn caps_long_lines() {
    let long = vec![b'x'; LineSplitter::MAX_LINE_BYTES + 100];
    let (_, splitter) = split(&long);
    assert_eq!(splitter.partial_line().unwrap().len(), LineSplitter::MAX_LINE_BYTES);
}

#[test]
fn split_across_feeds() {
    let mut splitter = LineSplitter::default();
    let mut lines = Vec::new();
    splitter.feed(b"hel\x1b[3", &mut lines);
    splitter.feed(b"1mlo\r", &mut lines);
    splitter.feed(b"\n", &mut lines);
    assert_eq!(lines, [OutputLine { text: "hello".into(), alt_screen: false }]);
}

// MARK: - OutputBuffer

#[test]
fn output_buffer_keeps_bytes_within_budget() {
    let mut buffer = OutputBuffer::default();
    assert!(buffer.is_empty());
    buffer.push(b"abc");
    buffer.push(b"def");
    assert_eq!(buffer.take(), (b"abcdef".to_vec(), false));
    assert!(buffer.is_empty());
}

#[test]
fn output_buffer_drops_through_the_next_newline() {
    let mut buffer = OutputBuffer::default();
    buffer.push(&vec![b'a'; OUTPUT_BUDGET - 6]);
    buffer.push(b"overflow");
    buffer.push(b"still dropped");
    buffer.push(b"x\nkept");
    let (bytes, dropped) = buffer.take();
    assert!(dropped);
    assert_eq!(bytes.len(), OUTPUT_BUDGET - 6 + 4);
    assert!(bytes.ends_with(b"kept"));
    // Dropping ended: the next push is kept.
    buffer.push(b"next");
    assert_eq!(buffer.take(), (b"next".to_vec(), false));
}

// MARK: - Helpers

#[test]
fn expands_capture_templates() {
    let caps = vec!["FAIL x".to_string(), "x".to_string()];
    assert_eq!(expand("$1 failed ($0)", &caps), "x failed (FAIL x)");
    assert_eq!(expand("$5 missing", &caps), " missing");
    assert_eq!(expand("cost $$1 and $x and $", &caps), "cost $1 and $x and $");
    assert_eq!(expand("plain", &[]), "plain");
    assert_eq!(expand("ünï $1", &caps), "ünï x");
}

#[test]
fn run_env_lists_ten_matches_and_ids() {
    let env = run_env(&["a".into(), "b".into()], "r", "T");
    assert_eq!(env.len(), 12);
    assert_eq!(env[0], ("BOO_MATCH_0".into(), "a".into()));
    assert_eq!(env[1], ("BOO_MATCH_1".into(), "b".into()));
    assert_eq!(env[9], ("BOO_MATCH_9".into(), String::new()));
    assert_eq!(env[10], ("BOO_RULE_ID".into(), "r".into()));
    assert_eq!(env[11], ("BOO_TAB_ID".into(), "T".into()));
}

#[test]
fn send_text_blocklist_uses_the_basename() {
    assert!(send_text_blocked("sudo"));
    assert!(send_text_blocked("/usr/bin/ssh"));
    assert!(send_text_blocked("pinentry"));
    assert!(!send_text_blocked("zsh"));
    assert!(!send_text_blocked("sshd-helper"));
}

#[test]
fn finds_the_first_link() {
    assert_eq!(first_link("see https://x.dev/a, then").as_deref(), Some("https://x.dev/a"));
    assert_eq!(first_link("open (file:///tmp/a.md).").as_deref(), Some("file:///tmp/a.md"));
    assert_eq!(first_link("log at /var/log/x.log").as_deref(), Some("/var/log/x.log"));
    assert_eq!(first_link("~/notes.md").as_deref(), Some("~/notes.md"));
    assert_eq!(first_link("nothing / here http://"), None);
}

#[test]
fn reads_the_kube_current_context() {
    let text = "apiVersion: v1\nclusters: []\ncurrent-context: \"prod-eu\"\n  current-context: nested\n";
    assert_eq!(kube_current_context(text).as_deref(), Some("prod-eu"));
    assert_eq!(kube_current_context("current-context: dev\n").as_deref(), Some("dev"));
    assert_eq!(kube_current_context("  current-context: nested\n"), None);
    assert_eq!(kube_current_context("current-context:\n"), None);
}

#[test]
fn kubeconfig_path_prefers_the_env() {
    assert_eq!(kubeconfig_path(None, "/h"), "/h/.kube/config");
    assert_eq!(kubeconfig_path(Some(""), "/h"), "/h/.kube/config");
    assert_eq!(kubeconfig_path(Some("/a/cfg:/b/cfg"), "/h"), "/a/cfg");
}

#[test]
fn user_comes_from_the_session() {
    assert_eq!(user_of(None, "phil").as_deref(), Some("phil"));
    assert_eq!(user_of(None, ""), None);
    let ssh = RemoteSessionType::Ssh { host: "root@db".into(), alias: None };
    assert_eq!(user_of(Some(&ssh), "phil").as_deref(), Some("root"));
    let bare = RemoteSessionType::Mosh { host: "db".into() };
    assert_eq!(user_of(Some(&bare), "phil"), None);
    let container = RemoteSessionType::Container { target: "web".into(), tool: crate::remote::ContainerTool::ALL[0] };
    assert_eq!(user_of(Some(&container), "phil"), None);
}

#[test]
fn file_stamp_notices_changes() {
    let dir = std::env::temp_dir().join(format!("boo-stamp-{}", Id::new()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("rules.json");
    let mut stamp = FileStamp::of(&path);
    assert!(!stamp.refresh(&path));
    std::fs::write(&path, "[]").unwrap();
    assert!(stamp.refresh(&path));
    assert!(!stamp.refresh(&path));
    std::fs::write(&path, "[1]").unwrap();
    assert!(stamp.refresh(&path));
    std::fs::remove_file(&path).unwrap();
    assert!(stamp.refresh(&path));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn approvals_round_trip() {
    let mut approvals = Approvals::parse("not json");
    assert!(approvals.is_empty());
    assert!(approvals.approve("abc"));
    assert!(!approvals.approve("abc"));
    let again = Approvals::parse(&approvals.to_text());
    assert!(again.is_approved("abc"));
    assert!(!again.is_approved("def"));
    approvals.reset();
    assert!(approvals.is_empty());
    assert!(Approvals::parse(r#"["a", 1, "b"]"#).is_approved("b"));
}

#[test]
fn notification_defaults() {
    let firing = Firing {
        tab: Id::new(),
        rule_id: "fail".into(),
        fingerprint: String::new(),
        actions: Vec::new(),
        captures: vec!["FAIL x".into(), "x".into()],
        line: Some("FAIL x".into()),
    };
    assert_eq!(firing.notification(None, None), ("fail".into(), "FAIL x".into()));
    assert_eq!(firing.notification(Some("T $1"), Some("B")), ("T x".into(), "B".into()));
    let context = Firing { line: None, ..firing };
    assert_eq!(context.notification(None, None).1, "");
}

// MARK: - Context rules

const CONTEXT_RULES: &str = r#"{"rules": [
  {"id": "prod", "when": {"cwd": "/srv/**"}, "then": {"profile": "Production"}},
  {"id": "vim", "when": {"process": "vim"}, "then": [{"markTab": {}}]}
]}"#;

#[test]
fn context_waits_for_the_debounce() {
    let rules = set(CONTEXT_RULES);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    let context = ctx("vim", "/srv/app");
    assert_eq!(engine.observe_context(tab, context.clone(), &rules, 0.0, &mut events), None);
    assert_eq!(engine.observe_context(tab, context.clone(), &rules, 0.1, &mut events), None);
    let change = engine.observe_context(tab, context.clone(), &rules, 0.35, &mut events).expect("evaluated");
    assert_eq!(change.profile_matches.len(), 1);
    assert_eq!(change.profile_matches[0].name, "Production");
    assert_eq!(fired(&events), ["vim"]);
    // Unchanged: nothing more.
    events.clear();
    assert_eq!(engine.observe_context(tab, context, &rules, 5.0, &mut events), None);
    assert!(events.is_empty());
}

#[test]
fn a_changing_context_restarts_the_debounce() {
    let rules = set(CONTEXT_RULES);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    engine.observe_context(tab, ctx("zsh", "/"), &rules, 0.0, &mut events);
    engine.observe_context(tab, ctx("vim", "/"), &rules, 0.2, &mut events);
    assert_eq!(engine.observe_context(tab, ctx("vim", "/"), &rules, 0.4, &mut events), None);
    assert!(engine.observe_context(tab, ctx("vim", "/"), &rules, 0.6, &mut events).is_some());
}

#[test]
fn action_rules_fire_on_entering_only() {
    let rules = set(CONTEXT_RULES);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    let settle = |engine: &mut RuleEngine, process: &str, at: f64, events: &mut Vec<RuleEvent>| {
        engine.observe_context(tab, ctx(process, "/a"), &rules, at, events);
        engine.observe_context(tab, ctx(process, "/a"), &rules, at + 0.5, events)
    };
    settle(&mut engine, "vim", 0.0, &mut events);
    assert_eq!(fired(&events), ["vim"]);
    // Still in vim with another cwd: no new firing.
    events.clear();
    engine.observe_context(tab, ctx("vim", "/b"), &rules, 1.0, &mut events);
    engine.observe_context(tab, ctx("vim", "/b"), &rules, 1.5, &mut events);
    assert!(events.is_empty());
    // Leave, then enter again.
    settle(&mut engine, "zsh", 2.0, &mut events);
    assert!(events.is_empty());
    settle(&mut engine, "vim", 3.0, &mut events);
    assert_eq!(fired(&events), ["vim"]);
}

#[test]
fn reload_reevaluates_without_refiring_active_rules() {
    let rules = set(CONTEXT_RULES);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    engine.observe_context(tab, ctx("vim", "/srv/x"), &rules, 0.0, &mut events);
    engine.observe_context(tab, ctx("vim", "/srv/x"), &rules, 0.5, &mut events);
    events.clear();
    engine.rules_reloaded();
    engine.observe_context(tab, ctx("vim", "/srv/x"), &rules, 1.0, &mut events);
    let change = engine.observe_context(tab, ctx("vim", "/srv/x"), &rules, 1.5, &mut events);
    assert_eq!(change.unwrap().profile_matches.len(), 1);
    assert!(events.is_empty());
}

#[test]
fn forget_tab_drops_its_state() {
    let rules = set(CONTEXT_RULES);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    engine.observe_context(tab, ctx("vim", "/"), &rules, 0.0, &mut events);
    assert_eq!(engine.tabs().count(), 1);
    engine.forget_tab(tab);
    assert_eq!(engine.tabs().count(), 0);
}

// MARK: - Output rules

const OUTPUT_RULES: &str = r#"{"rules": [
  {"id": "fail", "when": {"output": "FAIL (\\w+)"}, "then": [{"notify": {"title": "$1"}}]},
  {"id": "pw", "when": {"output": "^Password: $"}, "then": [{"sendText": "secret\n"}], "cooldown": 0},
  {"id": "vimish", "when": {"output": "INSERT"}, "then": [{"markTab": {}}], "altScreen": true},
  {"id": "quiet", "when": {"output": "NORMAL"}, "then": [{"markTab": {}}]}
]}"#;

#[test]
fn output_lines_fire_with_captures() {
    let rules = set(OUTPUT_RULES);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    engine.output(tab, b"ok\n\x1b[31mFAIL login\x1b[0m\n", false, &rules, 0.0, 1, &mut events);
    let [RuleEvent::Fire(firing)] = events.as_slice() else { panic!("{events:?}") };
    assert_eq!(firing.rule_id, "fail");
    assert_eq!(firing.captures, ["FAIL login", "login"]);
    assert_eq!(firing.line.as_deref(), Some("FAIL login"));
    assert_eq!(firing.tab, tab);
}

#[test]
fn output_rules_respect_the_cooldown() {
    let rules = set(OUTPUT_RULES);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    engine.output(tab, b"FAIL a\n", false, &rules, 0.0, 1, &mut events);
    engine.output(tab, b"FAIL b\n", false, &rules, 4.0, 1, &mut events);
    assert_eq!(fired(&events), ["fail"]);
    engine.output(tab, b"FAIL c\n", false, &rules, 5.5, 1, &mut events);
    assert_eq!(fired(&events), ["fail", "fail"]);
    // The cooldown is per tab.
    engine.output(Id::new(), b"FAIL d\n", false, &rules, 5.6, 1, &mut events);
    assert_eq!(fired(&events).len(), 3);
}

#[test]
fn alt_screen_lines_need_opt_in() {
    let rules = set(OUTPUT_RULES);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    engine.output(tab, b"\x1b[?1049h-- INSERT --\n-- NORMAL --\n", false, &rules, 0.0, 1, &mut events);
    assert_eq!(fired(&events), ["vimish"]);
}

#[test]
fn prompts_match_after_a_pause_once() {
    let rules = set(OUTPUT_RULES);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    engine.output(tab, b"Password: ", false, &rules, 0.0, 1, &mut events);
    assert!(events.is_empty());
    engine.idle(tab, &rules, 0.1, 1, &mut events);
    assert!(events.is_empty());
    engine.idle(tab, &rules, 0.2, 1, &mut events);
    assert_eq!(fired(&events), ["pw"]);
    engine.idle(tab, &rules, 0.5, 1, &mut events);
    assert_eq!(fired(&events).len(), 1);
    // The line finishing does not fire the rule again.
    engine.output(tab, b"\n", false, &rules, 0.6, 1, &mut events);
    assert_eq!(fired(&events).len(), 1);
}

#[test]
fn send_text_types_once_per_command() {
    let rules = set(OUTPUT_RULES);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    engine.output(tab, b"Password: \n", false, &rules, 0.0, 7, &mut events);
    engine.output(tab, b"Password: \n", false, &rules, 1.0, 7, &mut events);
    assert_eq!(fired(&events), ["pw"]);
    engine.output(tab, b"Password: \n", false, &rules, 2.0, 8, &mut events);
    assert_eq!(fired(&events), ["pw", "pw"]);
}

#[test]
fn send_text_dedup_keeps_other_actions() {
    let rules = set(r#"{"rules": [{"id": "both", "when": {"output": "go"}, "cooldown": 0,
            "then": [{"sendText": "y"}, {"markTab": {}}]}]}"#);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    engine.output(tab, b"go\ngo\n", false, &rules, 0.0, 1, &mut events);
    let actions: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            RuleEvent::Fire(firing) => Some(firing.actions.clone()),
            RuleEvent::Suspended(_) => None,
        })
        .collect();
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0].len(), 2);
    assert_eq!(actions[1], [TriggerAction::MarkTab]);
}

#[test]
fn dropped_output_discards_the_partial_line() {
    let rules = set(OUTPUT_RULES);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    engine.output(tab, b"FAI", false, &rules, 0.0, 1, &mut events);
    engine.output(tab, b"L x\n", true, &rules, 0.1, 1, &mut events);
    assert!(events.is_empty());
}

#[test]
fn the_loop_guard_suspends_and_resume_restores() {
    let rules =
        set(r#"{"rules": [{"id": "loop", "when": {"output": "x"}, "then": [{"markTab": {}}], "cooldown": 0}]}"#);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    for i in 0..12 {
        engine.output(tab, b"x\n", false, &rules, f64::from(i) * 0.1, 1, &mut events);
    }
    assert_eq!(fired(&events).len(), LOOP_LIMIT);
    assert!(events.contains(&RuleEvent::Suspended("loop".into())));
    assert!(engine.is_suspended("loop"));
    engine.resume("loop");
    events.clear();
    engine.output(tab, b"x\n", false, &rules, 2.0, 1, &mut events);
    assert_eq!(fired(&events), ["loop"]);
    // A reload clears suspensions too.
    for i in 0..20 {
        engine.output(tab, b"x\n", false, &rules, 3.0 + f64::from(i) * 0.1, 1, &mut events);
    }
    assert!(engine.is_suspended("loop"));
    engine.rules_reloaded();
    assert!(!engine.is_suspended("loop"));
}

#[test]
fn firings_spread_over_time_are_not_a_loop() {
    let rules =
        set(r#"{"rules": [{"id": "slow", "when": {"output": "x"}, "then": [{"markTab": {}}], "cooldown": 0}]}"#);
    let mut engine = RuleEngine::new();
    let tab = Id::new();
    let mut events = Vec::new();
    for i in 0..30 {
        engine.output(tab, b"x\n", false, &rules, f64::from(i) * 2.0, 1, &mut events);
    }
    assert_eq!(fired(&events).len(), 30);
}

fn tab_state(cwd: &str) -> TabState {
    let mut state = TabState::new(crate::content::ContentState::default(), cwd, "t");
    state.foreground_process = "vim".into();
    state
}

fn ambient() -> Ambient {
    Ambient {
        kube_context: Some("prod".into()),
        git_branch: Some("main".into()),
        minute_of_day: Some(60),
        user: "me".into(),
    }
}

#[test]
fn local_tab_context_has_branch_process_and_user() {
    let workspace = WorkspaceInfo { name: "web", folder: "/src/web" };
    let context = tab_context(&tab_state("/src/web/app"), Some(workspace), &ambient());
    assert_eq!(context.cwd, "/src/web/app");
    assert_eq!(context.process, "vim");
    assert_eq!(context.git_branch.as_deref(), Some("main"));
    assert_eq!(context.user.as_deref(), Some("me"));
    assert_eq!(context.workspace.as_deref(), Some("web"));
    assert_eq!(context.workspace_folder.as_deref(), Some("/src/web"));
    assert_eq!(context.kube_context.as_deref(), Some("prod"));
    assert_eq!(context.minute_of_day, Some(60));
    assert_eq!(context.host, None);
}

#[test]
fn remote_tab_context_uses_the_host_and_remote_folder() {
    let mut state = tab_state("/local");
    state.remote_session = Some(RemoteSessionType::Ssh { host: "root@db1".into(), alias: Some("db".into()) });
    state.remote_working_directory = Some("/var/log".into());
    let context = tab_context(&state, None, &ambient());
    assert_eq!(context.host.as_deref(), Some("root@db1"));
    assert_eq!(context.host_alias.as_deref(), Some("db"));
    assert_eq!(context.cwd, "/var/log");
    assert_eq!(context.git_branch, None);
    assert_eq!(context.user.as_deref(), Some("root"));

    state.remote_session =
        Some(RemoteSessionType::Container { target: "api".into(), tool: crate::remote::ContainerTool::Docker });
    let context = tab_context(&state, None, &ambient());
    assert_eq!(context.container.as_deref(), Some("api"));
    assert_eq!(context.user, None);
}

#[test]
fn launch_context_has_no_process() {
    let context = launch_context("/src", None, None, &ambient());
    assert_eq!(context.cwd, "/src");
    assert_eq!(context.process, "");
    assert_eq!(context.user.as_deref(), Some("me"));
    assert_eq!(context.git_branch.as_deref(), Some("main"));

    let mut state = tab_state("/local");
    state.remote_session = Some(RemoteSessionType::Mosh { host: "box".into() });
    let context = launch_context("/src", Some(&state), None, &ambient());
    assert_eq!(context.host.as_deref(), Some("box"));
    assert_eq!(context.process, "");
    // A local tab ignores its own process too.
    let context = launch_context("/src", Some(&tab_state("/x")), None, &ambient());
    assert_eq!(context.cwd, "/src");
    assert_eq!(context.process, "");
}
