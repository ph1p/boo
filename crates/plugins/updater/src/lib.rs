//! Updater: checks GitHub Releases for a newer Boo, installs it on yes and
//! offers a relaunch. The update logic lives in the `boo-update` crate; this
//! plugin is the UI and the schedule.
//!
//! - **Boo → Check for Updates...** checks now and reports the result.
//! - Automatic checks run in the background once per interval, only in
//!   release builds (stamped with `BOO_VERSION`).
//! - A found update shows as a status item and a toast; installing asks
//!   through [`boo_plugin::Confirm`], then asks again to relaunch.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use boo_plugin::egui::{self, RichText};
use boo_plugin::style::{Button, Icon};
use boo_plugin::{
    ui, Command, Confirm, Manifest, Plugin, PluginContext, Registry, SettingField, StatusItem, Task, Tone,
};
use boo_update::{CheckResult, Schedule, Update, Version};

pub use boo_update::install::cleanup;
pub use boo_update::Installed;

pub const ID: &str = "updater";

// Settings under `pluginSettings.updater`. Sparkle's equivalents live in the
// Swift app's user defaults (`SUEnableAutomaticChecks`,
// `SUScheduledCheckInterval`), not in settings.json, so these are new keys.
pub const AUTOMATIC: &str = "automaticChecks";
pub const INTERVAL_HOURS: &str = "checkIntervalHours";
pub const PRERELEASES: &str = "includePrereleases";
pub const ALLOW_UNVERIFIED: &str = "allowUnverified";
pub const FEED_URL: &str = "feedUrl";
/// Unix seconds of the last automatic or manual check.
pub const LAST_CHECK: &str = "lastCheck";
/// A version the user chose to skip; automatic checks stay quiet about it.
pub const SKIPPED: &str = "skippedVersion";

pub const CMD_CHECK: &str = "updater.check";
pub const CMD_SHOW: &str = "updater.show";
pub const CMD_INSTALL: &str = "updater.install";
pub const CMD_SKIP: &str = "updater.skip";
pub const CMD_RELAUNCH: &str = "updater.relaunch";
pub const CMD_NOTES: &str = "updater.notes";

const SETTINGS: &[SettingField] = &[
    SettingField::bool(AUTOMATIC, "Check for updates automatically", true)
        .with_help("Only release builds check on their own."),
    SettingField::number(INTERVAL_HOURS, "Check interval (hours)", 24.0, 1.0, 720.0),
    SettingField::bool(PRERELEASES, "Include pre-releases", false),
    SettingField::bool(ALLOW_UNVERIFIED, "Install updates without a published checksum", false)
        .with_help("Off: an archive installs only when its SHA-256 matches the release."),
    SettingField::text(FEED_URL, "Feed URL", boo_update::DEFAULT_FEED).with_help("A GitHub Releases API URL."),
];

/// Reads the feed: `(feed url, include pre-releases)`. Swappable for tests.
pub type Checker = Arc<dyn Fn(&str, bool) -> Result<CheckResult, String> + Send + Sync>;
/// Downloads and installs: `(update, allow unverified, progress bytes)`.
pub type Installer = Arc<dyn Fn(&Update, bool, &AtomicU64) -> Result<Installed, String> + Send + Sync>;

/// Adds the plugin to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_plugin(UpdaterPlugin::new());
}

enum Phase {
    Idle,
    Checking { manual: bool, task: Task<Result<CheckResult, String>> },
    Available(Update),
    Installing { update: Update, progress: Arc<AtomicU64>, task: Task<Result<Installed, String>> },
    Installed(Installed),
}

pub struct UpdaterPlugin {
    phase: Phase,
    current: Version,
    /// Whether automatic checks may run at all (release builds only).
    automatic_allowed: bool,
    checker: Checker,
    installer: Installer,
    /// The last error, for the settings page.
    last_error: Option<String>,
    /// The exe to start once the app exits, after the user chose Relaunch.
    relaunch: Option<std::path::PathBuf>,
}

impl Default for UpdaterPlugin {
    fn default() -> Self {
        Self::new()
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

impl UpdaterPlugin {
    /// The plugin over the real feed and installer.
    pub fn new() -> Self {
        Self::with(
            boo_update::current_version(),
            boo_update::is_release_build() && !cfg!(debug_assertions),
            Arc::new(boo_update::check_for_update),
            Arc::new(boo_update::install_update),
        )
    }

    /// The plugin for version `current` over a custom checker and installer.
    pub fn with(current: Version, automatic_allowed: bool, checker: Checker, installer: Installer) -> Self {
        Self { phase: Phase::Idle, current, automatic_allowed, checker, installer, last_error: None, relaunch: None }
    }

    /// The update found, if one waits for install.
    pub fn available(&self) -> Option<&Update> {
        match &self.phase {
            Phase::Available(update) => Some(update),
            _ => None,
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.phase, Phase::Checking { .. } | Phase::Installing { .. })
    }

    fn schedule(cx: &PluginContext) -> Schedule {
        Schedule::hours(cx.setting_bool(AUTOMATIC, true), cx.setting_f64(INTERVAL_HOURS, 24.0))
    }

    fn last_check(cx: &PluginContext) -> Option<u64> {
        cx.setting(LAST_CHECK).and_then(|v| v.as_u64())
    }

    fn start_check(&mut self, manual: bool, cx: &mut PluginContext) {
        if self.is_busy() {
            return;
        }
        let feed = cx.setting_string(FEED_URL, boo_update::DEFAULT_FEED);
        let feed = if feed.trim().is_empty() { boo_update::DEFAULT_FEED.to_string() } else { feed };
        let prereleases = cx.setting_bool(PRERELEASES, false);
        // Recorded at the start, so a failing feed waits a full interval.
        cx.set_setting(LAST_CHECK, now());
        let checker = self.checker.clone();
        let task = Task::spawn(cx.host.waker(), move || checker(&feed, prereleases));
        self.phase = Phase::Checking { manual, task };
    }

    /// Applies a finished check.
    fn checked(&mut self, manual: bool, result: Result<CheckResult, String>, cx: &mut PluginContext) {
        self.phase = Phase::Idle;
        match result {
            Ok(CheckResult::Available(update)) => {
                self.last_error = None;
                let skipped = cx.setting_string(SKIPPED, "") == update.version.to_string();
                let version = update.version.clone();
                self.phase = Phase::Available(update);
                if manual {
                    self.prompt(cx);
                } else if !skipped {
                    cx.host.toast(&format!("Boo {version} is available"));
                }
            }
            Ok(CheckResult::UpToDate) => {
                self.last_error = None;
                if manual {
                    cx.host.toast_kind(&format!("Boo {} is up to date", self.current), boo_plugin::ToastKind::Success);
                }
            }
            Ok(CheckResult::NoBuildForTarget(version)) => {
                self.last_error = None;
                if manual {
                    cx.host.toast_kind(
                        &format!("Boo {version} is out, but has no build for {} yet", boo_update::TARGET),
                        boo_plugin::ToastKind::Warning,
                    );
                }
            }
            Err(e) => {
                if manual {
                    cx.host.toast_kind(&format!("Update check failed: {e}"), boo_plugin::ToastKind::Error);
                }
                self.last_error = Some(e);
            }
        }
    }

    /// Shows the dialog for the current phase: install, or relaunch.
    fn prompt(&mut self, cx: &mut PluginContext) {
        match &self.phase {
            Phase::Available(update) => {
                let message = format!(
                    "You have {}. Download: {}, {}.",
                    self.current,
                    megabytes(update.asset.size),
                    update.checksum.describe()
                );
                cx.host.confirm(
                    Confirm::new(format!("Boo {} is available", update.version), "Install", CMD_INSTALL)
                        .icon(Icon::CircleArrowDown)
                        .message(message)
                        .notes(update.notes_markdown())
                        .alternate("Skip This Version", CMD_SKIP)
                        .cancel("Later"),
                );
            }
            Phase::Installed(installed) => {
                cx.host.confirm(
                    Confirm::new(format!("Boo {} is ready", installed.version), "Relaunch Now", CMD_RELAUNCH)
                        .icon(Icon::CircleCheck)
                        .message(format!("Boo quits and opens the new version. Archive check: {}.", installed.verified))
                        .cancel("Later"),
                );
            }
            Phase::Installing { update, .. } => cx.host.toast(&format!("Installing Boo {}...", update.version)),
            Phase::Checking { .. } => cx.host.toast("Checking for updates..."),
            Phase::Idle => {
                cx.host.toast_kind(&format!("Boo {} is up to date", self.current), boo_plugin::ToastKind::Success)
            }
        }
    }

    fn start_install(&mut self, cx: &mut PluginContext) {
        let Phase::Available(update) = std::mem::replace(&mut self.phase, Phase::Idle) else { return };
        let allow_unverified = cx.setting_bool(ALLOW_UNVERIFIED, false);
        let progress = Arc::new(AtomicU64::new(0));
        let installer = self.installer.clone();
        let (job_update, job_progress) = (update.clone(), progress.clone());
        let task = Task::spawn(cx.host.waker(), move || installer(&job_update, allow_unverified, &job_progress));
        cx.host.toast(&format!("Downloading Boo {}...", update.version));
        self.phase = Phase::Installing { update, progress, task };
    }

    fn installed(&mut self, update: Update, result: Result<Installed, String>, cx: &mut PluginContext) {
        match result {
            Ok(installed) => {
                self.last_error = None;
                self.phase = Phase::Installed(installed);
                self.prompt(cx);
            }
            Err(e) => {
                cx.host.toast_kind(&format!("Update failed: {e}"), boo_plugin::ToastKind::Error);
                self.last_error = Some(e);
                // Offer it again: the failure may be passing (network).
                self.phase = Phase::Available(update);
            }
        }
    }

    fn poll_tasks(&mut self, cx: &mut PluginContext) {
        match &mut self.phase {
            Phase::Checking { manual, task } => {
                let manual = *manual;
                if let Some(result) = task.take() {
                    self.checked(manual, result, cx);
                }
            }
            Phase::Installing { task, update, .. } => {
                if let Some(result) = task.take() {
                    let update = update.clone();
                    self.installed(update, result, cx);
                }
            }
            _ => {}
        }
    }
}

impl Drop for UpdaterPlugin {
    fn drop(&mut self) {
        // The app is going away after the user chose Relaunch.
        if let Some(exe) = self.relaunch.take() {
            let _ = boo_update::install::relaunch(&exe);
        }
    }
}

impl Plugin for UpdaterPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Updates", "arrow.down.circle")
            .description("Checks GitHub Releases for a newer Boo and installs it")
            .order(950)
            .no_sidebar()
            .settings(SETTINGS)
    }

    fn activate(&mut self, cx: &mut PluginContext) {
        // Old exes a past update on Windows could not delete while running.
        let _ = Task::spawn(cx.host.waker(), || {
            if let Ok((_, dir)) = boo_update::install::current_exe() {
                cleanup(&dir);
            }
        });
    }

    fn update(&mut self, cx: &mut PluginContext) {
        self.poll_tasks(cx);
        if self.automatic_allowed
            && matches!(self.phase, Phase::Idle)
            && Self::schedule(cx).is_due(Self::last_check(cx), now())
        {
            self.start_check(false, cx);
        }
    }

    fn status(&mut self, cx: &mut PluginContext) -> Vec<StatusItem> {
        let item = match &self.phase {
            Phase::Available(update) => {
                if cx.setting_string(SKIPPED, "") == update.version.to_string() {
                    return Vec::new();
                }
                StatusItem::new(format!("{} Boo {}", Icon::CircleArrowDown, update.version))
                    .tooltip("An update is available: click to install")
                    .tone(Tone::Accent)
            }
            Phase::Installing { update, progress, .. } => {
                let done = progress.load(Ordering::Relaxed);
                let text = match update.asset.size {
                    0 => format!("{} Updating {}", Icon::CircleArrowDown, megabytes(done)),
                    size => format!("{} Updating {}%", Icon::CircleArrowDown, (done * 100 / size).min(100)),
                };
                StatusItem::new(text).tooltip(format!("Installing Boo {}", update.version))
            }
            Phase::Installed(installed) => StatusItem::new(format!("{} Relaunch to update", Icon::RefreshCw))
                .tooltip(format!("Boo {} is installed", installed.version))
                .tone(Tone::Success),
            Phase::Idle | Phase::Checking { .. } => return Vec::new(),
        };
        vec![item.named("update", "Boo Update").right().order(950).on_click(CMD_SHOW)]
    }

    fn commands(&self) -> Vec<Command> {
        vec![
            Command::new(CMD_CHECK, "Check for Updates...").menu("Boo"),
            Command::new(CMD_SHOW, "Updates: Show Available Update"),
            Command::new(CMD_SKIP, "Updates: Skip This Version"),
            Command::new(CMD_NOTES, "Updates: Open Release Notes"),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        match id {
            CMD_CHECK => {
                if matches!(self.phase, Phase::Idle | Phase::Available(_)) {
                    self.phase = Phase::Idle;
                    self.start_check(true, cx);
                } else {
                    self.prompt(cx);
                }
            }
            CMD_SHOW => self.prompt(cx),
            CMD_INSTALL => self.start_install(cx),
            CMD_SKIP => {
                if let Phase::Available(update) = &self.phase {
                    let version = update.version.to_string();
                    cx.host.toast(&format!("Skipping Boo {version}"));
                    cx.set_setting(SKIPPED, version);
                }
            }
            CMD_NOTES => {
                let url = match &self.phase {
                    Phase::Available(update) | Phase::Installing { update, .. } => update.page_url.clone(),
                    _ => String::new(),
                };
                let url = if url.is_empty() {
                    format!("https://github.com/{}/releases", boo_update::feed::REPOSITORY)
                } else {
                    url
                };
                cx.host.open_external(&url);
            }
            CMD_RELAUNCH => {
                if let Phase::Installed(installed) = &self.phase {
                    self.relaunch = Some(installed.exe.clone());
                    cx.host.quit();
                }
            }
            _ => return false,
        }
        true
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        let theme = cx.theme;
        ui::section(ui, theme, "Status");
        ui.label(RichText::new(format!("Boo {} ({})", self.current, boo_update::TARGET)).small());
        if !boo_update::is_release_build() {
            ui::empty(ui, theme, "Development build: no automatic checks.");
        }
        let state = match &self.phase {
            Phase::Idle => match Self::last_check(cx) {
                Some(at) => format!("Last checked {} minutes ago", now().saturating_sub(at) / 60),
                None => "Never checked".into(),
            },
            Phase::Checking { .. } => "Checking...".into(),
            Phase::Available(update) => format!("Boo {} is available", update.version),
            Phase::Installing { update, .. } => format!("Installing Boo {}...", update.version),
            Phase::Installed(installed) => format!("Boo {} is installed; relaunch to use it", installed.version),
        };
        ui::empty(ui, theme, &state);
        if let Some(error) = &self.last_error {
            ui::error(ui, theme, error);
        }
        if ui.add(Button::secondary("Check Now").enabled(!self.is_busy())).clicked() {
            self.run_command(CMD_CHECK, cx);
        }
    }
}

#[cfg(test)]
mod tests;
