use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use boo_plugin::serde_json::Map;
use boo_plugin::serde_json::Value;
type Message = Map<String, Value>;
use boo_plugin::{ContentType, Host, RecordingHost, TerminalContext, Theme};
use boo_update::feed::Asset;
use boo_update::ChecksumSource;

use super::*;

/// A [`RecordingHost`] that also records toasts, confirms and quit.
#[derive(Default)]
struct TestHost {
    inner: RecordingHost,
    toasts: Vec<String>,
    confirms: Vec<Confirm>,
    quits: usize,
}

impl Host for TestHost {
    fn control(&mut self, cmd: &str, args: Value) -> Message {
        self.inner.control(cmd, args)
    }
    fn copy(&mut self, text: &str) {
        self.inner.copy(text)
    }
    fn open_tab(&mut self, kind: ContentType, target: &str) {
        self.inner.open_tab(kind, target)
    }
    fn open_external(&mut self, target: &str) {
        self.inner.open_external(target)
    }
    fn reveal(&mut self, path: &str) {
        self.inner.reveal(path)
    }
    fn open_in_editor(&mut self, path: &str) {
        self.inner.open_in_editor(path)
    }
    fn notify(&mut self, title: &str, body: &str) {
        self.inner.notify(title, body)
    }
    fn plugin_setting(&self, plugin: &str, key: &str) -> Option<Value> {
        self.inner.plugin_setting(plugin, key)
    }
    fn set_plugin_setting(&mut self, plugin: &str, key: &str, value: Value) {
        self.inner.set_plugin_setting(plugin, key, value)
    }
    fn app_setting(&self, key: &str) -> Option<Value> {
        self.inner.app_setting(key)
    }
    fn set_app_setting(&mut self, key: &str, value: Value) {
        self.inner.set_app_setting(key, value)
    }
    fn plugins(&self) -> Vec<Manifest> {
        self.inner.plugins()
    }
    fn is_plugin_enabled(&self, id: &str) -> bool {
        self.inner.is_plugin_enabled(id)
    }
    fn set_plugin_enabled(&mut self, id: &str, enabled: bool) {
        self.inner.set_plugin_enabled(id, enabled)
    }
    fn open_window(&mut self, id: &str) {
        self.inner.open_window(id)
    }
    fn show_sidebar_panel(&mut self, id: &str) {
        self.inner.show_sidebar_panel(id)
    }
    fn run_command(&mut self, id: &str) {
        Host::run_command(&mut self.inner, id)
    }
    fn commands(&self) -> Vec<Command> {
        self.inner.commands()
    }
    fn toast(&mut self, text: &str) {
        self.toasts.push(text.to_string());
    }
    fn confirm(&mut self, confirm: Confirm) {
        self.confirms.push(confirm);
    }
    fn quit(&mut self) {
        self.quits += 1;
    }
}

fn update(version: &str) -> Update {
    let name = format!("boo-{version}-{}.tar.gz", boo_update::TARGET);
    Update {
        version: Version::parse(version).unwrap(),
        tag: format!("v{version}"),
        notes: "- faster\n- fixes".into(),
        page_url: format!("https://example.invalid/releases/v{version}"),
        asset: Asset {
            name: name.clone(),
            url: format!("https://example.invalid/{name}"),
            size: 2_000_000,
            digest: None,
        },
        checksum: ChecksumSource::None,
    }
}

fn installed(version: &str) -> Installed {
    Installed {
        version: Version::parse(version).unwrap(),
        exe: "/nonexistent/boo-gui".into(),
        replaced: vec!["/nonexistent/boo-gui".into()],
        verified: "not verified".into(),
    }
}

fn checker(result: Result<CheckResult, String>, calls: Arc<AtomicUsize>) -> Checker {
    Arc::new(move |_feed, _pre| {
        calls.fetch_add(1, Ordering::SeqCst);
        result.clone()
    })
}

fn installer(result: Result<Installed, String>) -> Installer {
    Arc::new(move |_update, _unverified, progress| {
        progress.store(1_000_000, Ordering::Relaxed);
        result.clone()
    })
}

fn never_installs() -> Installer {
    installer(Err("not in tests".into()))
}

fn plugin(automatic: bool, check: Checker, install: Installer) -> UpdaterPlugin {
    UpdaterPlugin::with(Version::new(1, 0, 0), automatic, check, install)
}

/// Runs `update` until the background task settles.
fn settle(plugin: &mut UpdaterPlugin, host: &mut TestHost) {
    let terminal = TerminalContext::local("/");
    let theme = Theme::default();
    let start = Instant::now();
    loop {
        let mut cx = PluginContext::new(ID, &terminal, &theme, host);
        plugin.update(&mut cx);
        if !plugin.is_busy() {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "task never finished");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn run(plugin: &mut UpdaterPlugin, host: &mut TestHost, command: &str) -> bool {
    let terminal = TerminalContext::local("/");
    let theme = Theme::default();
    let mut cx = PluginContext::new(ID, &terminal, &theme, host);
    plugin.run_command(command, &mut cx)
}

fn status(plugin: &mut UpdaterPlugin, host: &mut TestHost) -> Vec<StatusItem> {
    let terminal = TerminalContext::local("/");
    let theme = Theme::default();
    let mut cx = PluginContext::new(ID, &terminal, &theme, host);
    plugin.status(&mut cx)
}

#[test]
fn manifest_and_menu_command() {
    let p = plugin(false, checker(Ok(CheckResult::UpToDate), Default::default()), never_installs());
    let manifest = p.manifest();
    assert_eq!(manifest.id, ID);
    let commands = p.commands();
    let check = commands.iter().find(|c| c.id == CMD_CHECK).expect("check command");
    assert_eq!(check.title, "Check for Updates...");
    assert_eq!(check.menu.as_deref(), Some("Boo"));
}

#[test]
fn manual_check_up_to_date_toasts() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut p = plugin(false, checker(Ok(CheckResult::UpToDate), calls.clone()), never_installs());
    let mut host = TestHost::default();
    assert!(run(&mut p, &mut host, CMD_CHECK));
    settle(&mut p, &mut host);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(host.toasts, vec!["Boo 1.0.0 is up to date"]);
    assert!(host.confirms.is_empty());
    assert!(host.inner.plugin_setting(ID, LAST_CHECK).is_some());
    assert!(status(&mut p, &mut host).is_empty());
}

#[test]
fn manual_check_reports_errors_and_missing_builds() {
    let mut p = plugin(false, checker(Err("offline".into()), Default::default()), never_installs());
    let mut host = TestHost::default();
    run(&mut p, &mut host, CMD_CHECK);
    settle(&mut p, &mut host);
    assert_eq!(host.toasts, vec!["Update check failed: offline"]);
    assert_eq!(p.last_error.as_deref(), Some("offline"));

    let missing = Ok(CheckResult::NoBuildForTarget(Version::new(2, 0, 0)));
    let mut p = plugin(false, checker(missing, Default::default()), never_installs());
    let mut host = TestHost::default();
    run(&mut p, &mut host, CMD_CHECK);
    settle(&mut p, &mut host);
    assert!(host.toasts[0].starts_with("Boo 2.0.0 is out, but has no build for"));
}

#[test]
fn manual_check_finds_update_and_installs_then_relaunches() {
    let found = Ok(CheckResult::Available(update("1.2.0")));
    let mut p = plugin(false, checker(found, Default::default()), installer(Ok(installed("1.2.0"))));
    let mut host = TestHost::default();
    run(&mut p, &mut host, CMD_CHECK);
    settle(&mut p, &mut host);

    // Asked to install, with the notes and how it is verified.
    let ask = host.confirms.last().expect("install confirm");
    assert_eq!(ask.title, "Boo 1.2.0 is available");
    assert_eq!(ask.command, CMD_INSTALL);
    assert!(ask.notes.contains("faster"));
    assert_eq!(ask.alternate.as_ref().map(|(_, command)| command.as_str()), Some(CMD_SKIP));
    assert!(ask.message.contains("2.0 MB"));
    assert_eq!(p.available().map(|u| u.version.to_string()), Some("1.2.0".into()));
    let items = status(&mut p, &mut host);
    assert_eq!(items.len(), 1);
    assert!(items[0].text.contains("1.2.0"));
    assert_eq!(items[0].command.as_deref(), Some(CMD_SHOW));

    // Yes: installs in the background, then asks to relaunch.
    run(&mut p, &mut host, CMD_INSTALL);
    assert!(p.is_busy());
    settle(&mut p, &mut host);
    let ask = host.confirms.last().unwrap();
    assert_eq!(ask.title, "Boo 1.2.0 is ready");
    assert_eq!(ask.command, CMD_RELAUNCH);
    assert!(status(&mut p, &mut host)[0].text.contains("Relaunch"));

    // Relaunch quits; the exe starts when the plugin drops (not here).
    run(&mut p, &mut host, CMD_RELAUNCH);
    assert_eq!(host.quits, 1);
    assert!(p.relaunch.is_some());
    p.relaunch = None;
}

#[test]
fn failed_install_offers_the_update_again() {
    let found = Ok(CheckResult::Available(update("1.2.0")));
    let mut p = plugin(false, checker(found, Default::default()), installer(Err("checksum mismatch".into())));
    let mut host = TestHost::default();
    run(&mut p, &mut host, CMD_CHECK);
    settle(&mut p, &mut host);
    run(&mut p, &mut host, CMD_INSTALL);
    settle(&mut p, &mut host);
    assert!(host.toasts.iter().any(|t| t == "Update failed: checksum mismatch"));
    assert!(p.available().is_some());
    assert_eq!(host.quits, 0);
}

#[test]
fn automatic_checks_only_when_allowed_and_due() {
    let calls = Arc::new(AtomicUsize::new(0));
    let found = Ok(CheckResult::Available(update("1.2.0")));

    // Dev builds never check on their own.
    let mut p = plugin(false, checker(found.clone(), calls.clone()), never_installs());
    let mut host = TestHost::default();
    settle(&mut p, &mut host);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Switched off.
    let mut p = plugin(true, checker(found.clone(), calls.clone()), never_installs());
    let mut host = TestHost::default();
    host.inner.set_plugin_setting(ID, AUTOMATIC, Value::Bool(false));
    settle(&mut p, &mut host);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Checked a minute ago: not due.
    let mut host = TestHost::default();
    host.inner.set_plugin_setting(ID, LAST_CHECK, (now() - 60).into());
    settle(&mut p, &mut host);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Never checked: checks once, toasts, no dialog.
    let mut host = TestHost::default();
    settle(&mut p, &mut host);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(host.toasts, vec!["Boo 1.2.0 is available"]);
    assert!(host.confirms.is_empty());
    // The found update holds the phase: no second check.
    settle(&mut p, &mut host);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn skipped_version_stays_quiet() {
    let found = Ok(CheckResult::Available(update("1.2.0")));
    let mut p = plugin(true, checker(found, Default::default()), never_installs());
    let mut host = TestHost::default();
    host.inner.set_plugin_setting(ID, SKIPPED, "1.2.0".into());
    settle(&mut p, &mut host);
    assert!(host.toasts.is_empty());
    assert!(status(&mut p, &mut host).is_empty());

    // Skipping from the found state stores the version.
    let found = Ok(CheckResult::Available(update("1.3.0")));
    let mut p = plugin(false, checker(found, Default::default()), never_installs());
    let mut host = TestHost::default();
    run(&mut p, &mut host, CMD_CHECK);
    settle(&mut p, &mut host);
    run(&mut p, &mut host, CMD_SKIP);
    assert_eq!(host.inner.plugin_setting(ID, SKIPPED), Some("1.3.0".into()));
}

#[test]
fn release_notes_open_the_release_page() {
    let mut p = plugin(false, checker(Ok(CheckResult::UpToDate), Default::default()), never_installs());
    let mut host = TestHost::default();
    run(&mut p, &mut host, CMD_NOTES);
    assert_eq!(host.inner.calls, vec!["open_external https://github.com/ph1p/boo/releases"]);
    assert!(!run(&mut p, &mut host, "other.command"));
}
