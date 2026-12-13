use super::*;
use crate::control::sync_terminals;
use crate::frontend::HeadlessFrontend;
use crate::paths::BooPaths;
use crate::state::{LoadOptions, Window};
use boo_core::pane::ProfileSource;
use boo_core::workspace::{SidebarWorkspaceState, Workspace};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("boo-rules-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home/.boo")).unwrap();
        std::fs::create_dir_all(dir.join("srv/app")).unwrap();
        Fixture { dir }
    }

    fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    fn folder(&self) -> String {
        self.dir.join("srv/app").to_string_lossy().into_owned()
    }

    /// [`Fixture::folder`] escaped for a JSON string (Windows paths hold `\`).
    fn folder_json(&self) -> String {
        self.folder().replace('\\', "\\\\")
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.home().join(".boo").join(name), text).unwrap();
    }

    /// A model with one window and one workspace in [`Fixture::folder`].
    fn state(&self) -> AppState {
        let options = LoadOptions { save: false, session_file: Some(self.dir.join("none.json")) };
        let mut state = AppState::load(BooPaths::new(self.home()), &options);
        state.windows =
            vec![Window::new(vec![Workspace::new(self.folder(), SidebarWorkspaceState::default())], Some(0))];
        state.active_window = 0;
        state
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn first_tab(state: &AppState) -> Id {
    state.tab_ids()[0]
}

fn tab_state(state: &AppState, tab: Id) -> boo_core::pane::TabState {
    let at = state.locate_tab(tab).unwrap();
    state.windows[at.window].workspaces[at.workspace].pane(at.pane).unwrap().tabs()[at.tab_index].state.clone()
}

/// Adds a second tab beside the first, which leaves the first unfocused.
fn add_focused_tab(state: &mut AppState) -> Id {
    let workspace = state.active_workspace_mut().unwrap();
    let pane = workspace.active_pane_id();
    let folder = workspace.folder_path.clone();
    let pane = workspace.pane_mut(pane).unwrap();
    let index = pane.add_tab(&folder, None);
    pane.set_active_tab(index);
    pane.tabs()[index].id
}

const PROFILES: &str = r#"{"profiles": [
  {"name": "Base", "env": {"BASE": "1", "BOO_TAB_ID": "no"}},
  {"name": "Prod", "basedOn": "Base", "env": {"STAGE": "prod"}, "cwd": "~/"},
  {"name": "Plain"}
]}"#;

#[test]
fn a_new_tab_starts_with_its_rule_profile() {
    let fixture = Fixture::new();
    fixture.write("profiles.json", PROFILES);
    fixture.write(
        "rules.json",
        &format!(
            r#"{{"rules": [{{"id": "prod", "when": {{"cwd": "{}"}}, "then": {{"profile": "Prod"}}}}]}}"#,
            fixture.folder_json()
        ),
    );
    let mut state = fixture.state();
    let frontend = HeadlessFrontend::new();
    let launches = frontend.launches();
    let mut frontend: Box<dyn Frontend> = Box::new(frontend);
    sync_terminals(&mut state, frontend.as_mut());

    let tab = first_tab(&state);
    let tab_state = tab_state(&state, tab);
    assert_eq!(tab_state.profile.as_deref(), Some("Prod"));
    assert_eq!(tab_state.profile_source, Some(ProfileSource::Rule("prod".into())));
    let launches = launches.lock().unwrap();
    let spec = launches.get(&tab).expect("launch prepared");
    assert_eq!(spec.env.get("STAGE").map(String::as_str), Some("prod"));
    assert_eq!(spec.env.get("BASE").map(String::as_str), Some("1"), "inherited from Base");
    assert_eq!(spec.cwd.as_deref(), Some(format!("{}/", fixture.home().to_string_lossy()).as_str()));
}

#[test]
fn the_global_default_profile_applies_without_rules() {
    let fixture = Fixture::new();
    fixture.write("profiles.json", PROFILES);
    let mut state = fixture.state();
    state.settings.set_default_profile(Some("Plain"));
    let mut frontend = HeadlessFrontend::new();
    let launches = frontend.launches();
    sync_terminals(&mut state, &mut frontend);
    let tab = first_tab(&state);
    assert_eq!(tab_state(&state, tab).profile.as_deref(), Some("Plain"));
    assert_eq!(tab_state(&state, tab).profile_source, Some(ProfileSource::GlobalDefault));
    // A profile without shell, folder or variables changes nothing about the launch.
    assert!(launches.lock().unwrap().get(&tab).is_none());
}

#[test]
fn a_context_rule_switches_a_running_tab_and_files_reload() {
    let fixture = Fixture::new();
    fixture.write("profiles.json", PROFILES);
    let mut state = fixture.state();
    let mut frontend = HeadlessFrontend::new();
    sync_terminals(&mut state, &mut frontend);
    let tab = first_tab(&state);
    assert_eq!(tab_state(&state, tab).profile, None);

    let mut runtime = RulesRuntime::new();
    runtime.tick_at(&mut state, &mut frontend, 0.0);
    // The rules appear on disk: the next ticks read them and the tab switches
    // once its context held still.
    fixture.write(
        "rules.json",
        &format!(
            r#"{{"rules": [{{"id": "prod", "when": {{"cwd": "{}"}}, "then": {{"profile": "Prod"}}}}]}}"#,
            fixture.folder_json()
        ),
    );
    assert!(runtime.tick_at(&mut state, &mut frontend, 1.0), "reloaded");
    runtime.tick_at(&mut state, &mut frontend, 1.2);
    assert_eq!(tab_state(&state, tab).profile, None, "still debouncing");
    runtime.tick_at(&mut state, &mut frontend, 1.5);
    assert_eq!(tab_state(&state, tab).profile.as_deref(), Some("Prod"));
}

const OUTPUT_RULES: &str = r#"{"rules": [
  {"id": "fail", "when": {"output": "FAIL (\\w+)"}, "then": [{"notify": {"title": "Failed: $1"}}, {"markTab": {}}]},
  {"id": "link", "when": {"output": "^see (.*)$"}, "then": [{"openLink": "$1"}]},
  {"id": "pw", "when": {"output": "^Continue\\? $"}, "then": [{"sendText": "y\n"}], "cooldown": 0}
]}"#;

fn output_fixture() -> (Fixture, AppState, HeadlessFrontend, Id, Id) {
    let fixture = Fixture::new();
    fixture.write("rules.json", OUTPUT_RULES);
    let mut state = fixture.state();
    let background = first_tab(&state);
    let focused = add_focused_tab(&mut state);
    let mut frontend = HeadlessFrontend::new();
    sync_terminals(&mut state, &mut frontend);
    (fixture, state, frontend, background, focused)
}

#[test]
fn output_rules_notify_and_mark_only_unfocused_tabs() {
    let (_fixture, mut state, mut frontend, background, focused) = output_fixture();
    let feed = frontend.output_feed();
    let mut runtime = RulesRuntime::new();
    feed.lock().unwrap().push((background, b"ok\nFAIL login\n".to_vec()));
    feed.lock().unwrap().push((focused, b"FAIL auth\n".to_vec()));
    assert!(runtime.tick_at(&mut state, &mut frontend, 0.0), "the background tab got marked");

    let marked = tab_state(&state, background);
    assert_eq!(marked.trigger_mark.as_deref(), Some("fail"));
    assert!(marked.has_activity);
    assert_eq!(tab_state(&state, focused).trigger_mark, None, "the focused tab is not marked");
    let effects = runtime.take_effects();
    assert!(effects.contains(&RuleEffect::Notify {
        tab: background,
        title: "Failed: login".into(),
        body: "FAIL login".into()
    }));
    assert!(effects.contains(&RuleEffect::Notify {
        tab: focused,
        title: "Failed: auth".into(),
        body: "FAIL auth".into()
    }));
    assert!(runtime.take_effects().is_empty(), "drained");
}

#[test]
fn open_link_hands_the_first_link_to_the_window() {
    let (fixture, mut state, mut frontend, background, _) = output_fixture();
    let feed = frontend.output_feed();
    let mut runtime = RulesRuntime::new();
    feed.lock().unwrap().push((background, b"see https://example.com/x.\n".to_vec()));
    runtime.tick_at(&mut state, &mut frontend, 0.0);
    assert_eq!(
        runtime.take_effects(),
        [RuleEffect::OpenLink { tab: background, link: "https://example.com/x".into(), cwd: Some(fixture.folder()) }]
    );
}

#[test]
fn send_text_asks_once_then_types_after_approval() {
    let (fixture, mut state, mut frontend, _, focused) = output_fixture();
    let feed = frontend.output_feed();
    let mut runtime = RulesRuntime::new();
    // The prompt has no newline: it matches once output stops.
    feed.lock().unwrap().push((focused, b"Continue? ".to_vec()));
    runtime.tick_at(&mut state, &mut frontend, 0.0);
    runtime.tick_at(&mut state, &mut frontend, 0.3);
    let effects = runtime.take_effects();
    let [RuleEffect::Approve { rule_id, fingerprint }] = effects.as_slice() else { panic!("{effects:?}") };
    assert_eq!(rule_id, "pw");
    assert_eq!(frontend.read_screen(focused, None).as_deref(), Some(""), "nothing typed yet");

    runtime.allow(fingerprint, &state, &mut frontend);
    assert_eq!(frontend.read_screen(focused, None).as_deref(), Some("y\n"));
    let saved = std::fs::read_to_string(fixture.home().join(".boo").join(APPROVALS_FILE)).unwrap();
    assert!(saved.contains(fingerprint.as_str()));

    // Approved: the next command's prompt is answered at once.
    state.report_command_started(focused, "next".into(), &crate::events::Events::default());
    feed.lock().unwrap().push((focused, b"\nContinue? ".to_vec()));
    runtime.tick_at(&mut state, &mut frontend, 1.0);
    runtime.tick_at(&mut state, &mut frontend, 1.3);
    assert_eq!(frontend.read_screen(focused, None).as_deref(), Some("y\ny\n"));
    assert!(runtime.take_effects().is_empty());

    // Reset: it asks again.
    runtime.reset_approvals(&state);
    assert!(!fixture.home().join(".boo").join(APPROVALS_FILE).exists());
    assert!(!runtime.is_approved(fingerprint));
}

#[test]
fn send_text_skips_hidden_input_and_blocked_programs() {
    let (_fixture, mut state, mut frontend, _, focused) = output_fixture();
    let feed = frontend.output_feed();
    let echo_off = frontend.echo_switch();
    let mut runtime = RulesRuntime::new();
    *echo_off.lock().unwrap() = true;
    feed.lock().unwrap().push((focused, b"Continue? ".to_vec()));
    runtime.tick_at(&mut state, &mut frontend, 0.0);
    runtime.tick_at(&mut state, &mut frontend, 0.3);
    assert!(runtime.take_effects().is_empty(), "echo off: no approval asked");

    *echo_off.lock().unwrap() = false;
    state
        .with_tab(focused, |pane, index| pane.update_foreground_process(index, "sudo", None, None, Default::default()));
    state.report_command_started(focused, "next".into(), &crate::events::Events::default());
    feed.lock().unwrap().push((focused, b"\nContinue? ".to_vec()));
    runtime.tick_at(&mut state, &mut frontend, 1.0);
    runtime.tick_at(&mut state, &mut frontend, 1.3);
    assert!(runtime.take_effects().is_empty(), "sudo: no approval asked");
}

#[test]
fn output_is_watched_only_with_output_rules() {
    let fixture = Fixture::new();
    let mut state = fixture.state();
    let mut frontend = HeadlessFrontend::new();
    sync_terminals(&mut state, &mut frontend);
    let feed = frontend.output_feed();
    feed.lock().unwrap().push((first_tab(&state), b"FAIL x\n".to_vec()));
    let mut runtime = RulesRuntime::new();
    runtime.tick_at(&mut state, &mut frontend, 0.0);
    assert!(runtime.take_effects().is_empty());
    assert_eq!(feed.lock().unwrap().len(), 1, "not drained without output rules");
}

#[test]
fn run_captures_output_and_times_out() {
    let (print_and_fail, wait) = if cfg!(windows) {
        ("echo %BOO_MATCH_1%& exit 3", "ping -n 6 127.0.0.1 >NUL")
    } else {
        ("echo \"$BOO_MATCH_1\"; exit 3", "sleep 5")
    };
    let mut command = shell_command(print_and_fail);
    command.env("BOO_MATCH_1", "hi").stdout(Stdio::piped()).stderr(Stdio::piped());
    assert_eq!(run_capturing(command, Duration::from_secs(5)), Some((3, "hi".into())));

    let mut command = shell_command(wait);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let started = Instant::now();
    assert_eq!(run_capturing(command, Duration::from_millis(200)), None);
    assert!(started.elapsed() < Duration::from_secs(3));
}
