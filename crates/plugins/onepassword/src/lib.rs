//! 1Password: search items through the `op` CLI and copy, type or insert
//! their secrets. Item lists carry no secrets; a value is read with
//! `--reveal` only for the action that needs it, used once and dropped. Nothing here logs a value.

pub mod cli;
pub mod model;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use boo_plugin::egui::{self, Ui};
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::poll::{self, Waker};
use boo_plugin::process::{self, Output};
use boo_plugin::serde_json::Value;
use boo_plugin::style::{Button, ButtonSize, Icon, Select, Space, Type};
use boo_plugin::{
    ui, ui::EmptyState, Command, ContentType, Host, Manifest, Plugin, PluginContext, Registry, SettingField, Task,
    TerminalContext,
};

use crate::cli::Loaded;
use crate::model::{Field, Item, Secret};

pub const ID: &str = "1password";
const VAULT_KEY: &str = "onePasswordVaultID";
const ACCOUNT_KEY: &str = "onePasswordAccountID";
const RECENT_KEY: &str = "onePasswordRecentIDs";
const LINK_MODE_KEY: &str = "linkOpenMode";
const RECENT_LIMIT: usize = 5;
/// Items older than this reload when the panel shows.
const STALE_AFTER: Duration = Duration::from_secs(15 * 60);
/// A copied secret is wiped from the clipboard after this long.
const CLIPBOARD_CLEAR_AFTER: Duration = Duration::from_secs(90);
/// The signed-out empty state.
const SIGN_IN_TITLE: &str = "Sign in to 1Password";
const SIGN_IN_HELP: &str =
    "Turn on 1Password \u{203A} Settings \u{203A} Developer \u{203A} Integrate with 1Password CLI, then retry.";
const RUN_PREFIX: &str = "op run --env-file=.env -- ";
const SETTINGS: &[SettingField] =
    &[SettingField::choice(LINK_MODE_KEY, "Open item websites in", "browserTab", &["browserTab", "externalBrowser"])];

pub fn register(registry: &mut Registry) {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    registry.add_plugin(OnePasswordPlugin::new(home));
}

/// Runs `op` with the given arguments (the real CLI, or a fake in tests).
pub type OpRunner = Arc<dyn Fn(&[&str]) -> Result<Output, String> + Send + Sync>;

/// What an item action does with the field it resolves to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Copy,
    /// Types the value; `true` presses return after it.
    Type(bool),
    /// Types the `op://` reference.
    Reference,
    /// Types `op read <reference>`.
    ReadCommand,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Secret(Secret),
    /// A field by id, from the item's Fields submenu.
    Field(String),
}

#[derive(Clone, Debug)]
pub struct Job {
    pub act: Act,
    pub target: Target,
    pub item: Item,
}

impl Job {
    /// Whether the action needs the field's value (`--reveal`).
    fn needs_value(&self) -> bool {
        matches!(self.act, Act::Copy | Act::Type(_))
    }
}

/// What a finished action did.
#[derive(Debug, PartialEq)]
pub struct Outcome {
    pub message: String,
    /// A secret went to the clipboard.
    pub copied: bool,
    /// The action worked (the item counts as recently used).
    pub done: bool,
}

/// Carries out `job` on `fields` (already fetched, revealed when the action
/// needs a value).
pub fn perform(job: &Job, fields: &[Field], host: &mut dyn Host) -> Outcome {
    let (field, label) = match &job.target {
        Target::Secret(secret) => (secret.field(fields), secret.title().to_lowercase()),
        Target::Field(id) => {
            let field = fields.iter().find(|f| f.id == *id);
            (field, field.map(|f| f.display_label().to_string()).unwrap_or_else(|| id.clone()))
        }
    };
    let fail = |message: String| Outcome { message, copied: false, done: false };
    let title = &job.item.title;
    match job.act {
        Act::Copy | Act::Type(_) => {
            let Some(value) = field.and_then(Field::secret) else { return fail(format!("{title} has no {label}")) };
            if job.act == Act::Copy {
                host.copy(value);
                return Outcome { message: format!("Copied {label} of {title}"), copied: true, done: true };
            }
            let enter = if job.act == Act::Type(true) { "\r" } else { "" };
            host.send_text(&format!("{value}{enter}"));
            Outcome { message: format!("Typed {label} of {title}"), copied: false, done: true }
        }
        Act::Reference | Act::ReadCommand => {
            let Some(reference) = field.and_then(|f| f.reference.as_deref()).filter(|r| !r.is_empty()) else {
                return fail(format!("{label} has no op:// reference"));
            };
            let text = if job.act == Act::ReadCommand {
                format!("op read {}", model::shell_escape(reference))
            } else {
                reference.to_string()
            };
            host.send_text(&text);
            Outcome { message: format!("Inserted {label} reference"), copied: false, done: true }
        }
    }
}

/// An `op item get` running in the background.
type FieldsTask = Task<Result<Vec<Field>, String>>;

/// A pick from the header's More menu.
#[derive(Clone)]
enum MoreAction {
    InsertPrefix,
    OpenApp,
}

/// What the panel asked for this frame.
#[derive(Clone)]
enum Request {
    Job(Job),
    OpenUrl(String),
    Details(Item),
}

pub struct OnePasswordPlugin {
    home: Option<PathBuf>,
    /// Overrides the real `op` (tests).
    fake: Option<OpRunner>,
    /// `find_op`'s answer and when it was asked; `is_available` runs per frame.
    op_cache: Mutex<Option<(Instant, bool)>>,
    load: Option<Task<Result<Loaded, String>>>,
    loaded: Option<Loaded>,
    loaded_at: Option<Instant>,
    error: Option<String>,
    /// The raw `op` error is shown under the signed-out state.
    error_details: bool,
    query: String,
    /// Fields without values, per item id, for the Fields submenu.
    details: HashMap<String, Vec<Field>>,
    detail_tasks: Vec<(String, FieldsTask)>,
    jobs: Vec<(Job, FieldsTask)>,
    app_task: Option<Task<Option<String>>>,
    clears_at: Option<Instant>,
    waker: Option<Waker>,
}

impl OnePasswordPlugin {
    pub fn new(home: Option<PathBuf>) -> Self {
        Self {
            home,
            fake: None,
            op_cache: Mutex::new(None),
            load: None,
            loaded: None,
            loaded_at: None,
            error: None,
            error_details: false,
            query: String::new(),
            details: HashMap::new(),
            detail_tasks: Vec::new(),
            jobs: Vec::new(),
            app_task: None,
            clears_at: None,
            waker: None,
        }
    }

    /// A plugin that runs `op` through `runner` instead of the CLI.
    pub fn with_runner(runner: OpRunner) -> Self {
        Self { fake: Some(runner), ..Self::new(None) }
    }

    fn runner(&self) -> Option<OpRunner> {
        if let Some(fake) = &self.fake {
            return Some(fake.clone());
        }
        let op = cli::find_op(self.home.as_deref())?;
        Some(Arc::new(cli::runner(op)))
    }

    fn account(cx: &PluginContext) -> Option<String> {
        Some(cx.setting_string(ACCOUNT_KEY, "")).filter(|a| !a.is_empty())
    }

    fn vault(cx: &PluginContext) -> Option<String> {
        Some(cx.setting_string(VAULT_KEY, "")).filter(|v| !v.is_empty())
    }

    fn recent(cx: &PluginContext) -> Vec<String> {
        match cx.setting(RECENT_KEY) {
            Some(Value::Array(ids)) => ids.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
            _ => Vec::new(),
        }
    }

    fn waker(&self, cx: &PluginContext) -> Option<Waker> {
        cx.host.waker().or_else(|| self.waker.clone())
    }

    pub fn reload(&mut self, cx: &PluginContext) {
        let Some(op) = self.runner() else {
            self.error = Some("op CLI not found".into());
            self.loaded_at = Some(Instant::now());
            return;
        };
        let account = Self::account(cx);
        self.load = Some(Task::spawn(self.waker(cx), move || cli::load(&*op, account.as_deref())));
    }

    fn loading(&self) -> bool {
        self.load.as_ref().is_some_and(Task::running)
    }

    /// Starts `job`: fetches the item's fields (revealed when the action
    /// needs a value), unless a plain field's value is already at hand.
    pub fn start(&mut self, job: Job, cx: &mut PluginContext) {
        let known = self.details.get(&job.item.id);
        let plain = match (&job.target, known) {
            (Target::Field(id), Some(fields)) => fields.iter().any(|f| f.id == *id && !f.is_concealed()),
            (Target::Secret(Secret::Username), Some(fields)) => {
                Secret::Username.field(fields).is_some_and(|f| !f.is_concealed())
            }
            _ => false,
        };
        if let Some(fields) = known.filter(|_| plain || !job.needs_value()) {
            let fields = fields.clone();
            self.finish(&job, &fields, cx);
            return;
        }
        let Some(op) = self.runner() else {
            cx.host.toast_kind("op CLI not found", boo_plugin::ToastKind::Error);
            return;
        };
        let account = Self::account(cx);
        let reveal = job.needs_value();
        let item = job.item.clone();
        let task = Task::spawn(self.waker(cx), move || cli::fields(&*op, &item, account.as_deref(), reveal));
        self.jobs.push((job, task));
    }

    fn finish(&mut self, job: &Job, fields: &[Field], cx: &mut PluginContext) {
        let outcome = perform(job, fields, cx.host);
        if outcome.copied {
            self.clears_at = Some(Instant::now() + CLIPBOARD_CLEAR_AFTER);
        }
        if outcome.done {
            let recent = model::note_use(&Self::recent(cx), &job.item.id, RECENT_LIMIT);
            cx.set_setting(RECENT_KEY, Value::from(recent));
        }
        cx.host.toast(&outcome.message);
    }

    fn fetch_details(&mut self, item: Item, cx: &PluginContext) {
        if self.details.contains_key(&item.id) || self.detail_tasks.iter().any(|(id, _)| *id == item.id) {
            return;
        }
        let Some(op) = self.runner() else { return };
        let account = Self::account(cx);
        let id = item.id.clone();
        let task = Task::spawn(self.waker(cx), move || cli::fields(&*op, &item, account.as_deref(), false));
        self.detail_tasks.push((id, task));
    }

    fn open_url(url: &str, cx: &mut PluginContext) {
        if cx.setting_string(LINK_MODE_KEY, "browserTab") == "externalBrowser" {
            cx.host.open_external(url);
        } else {
            cx.host.open_tab(ContentType::Browser, url);
        }
    }

    fn open_app(&mut self, cx: &PluginContext) {
        self.app_task = Some(Task::spawn(self.waker(cx), || {
            let opened = ["com.1password.1password", "com.agilebits.onepassword7"]
                .iter()
                .any(|id| process::run("open", &["-b", id], None, Duration::from_secs(10)).is_ok_and(|o| o.success()));
            (!opened).then(|| "1Password app not found".to_string())
        }));
    }

    /// Takes finished background work and clears the clipboard when due.
    fn settle(&mut self, cx: &mut PluginContext) {
        if let Some(result) = self.load.as_mut().and_then(Task::take) {
            self.load = None;
            self.loaded_at = Some(Instant::now());
            match result {
                Ok(loaded) => {
                    // Forget an account or vault that is no longer listed.
                    if Self::account(cx).is_some_and(|a| loaded.account.as_deref() != Some(a.as_str())) {
                        cx.set_setting(ACCOUNT_KEY, "");
                    }
                    if Self::vault(cx).is_some_and(|v| !loaded.vaults.iter().any(|x| x.id == v)) {
                        cx.set_setting(VAULT_KEY, "");
                    }
                    self.error = None;
                    self.loaded = Some(loaded);
                }
                Err(e) => self.error = Some(e),
            }
        }
        let mut i = 0;
        while i < self.detail_tasks.len() {
            match self.detail_tasks[i].1.take() {
                Some(result) => {
                    let (id, _) = self.detail_tasks.remove(i);
                    match result {
                        Ok(fields) => {
                            self.details.insert(id, fields.into_iter().filter(Field::is_shown).collect());
                        }
                        Err(e) => cx.host.toast_kind(&e, boo_plugin::ToastKind::Error),
                    }
                }
                None => i += 1,
            }
        }
        let mut i = 0;
        while i < self.jobs.len() {
            match self.jobs[i].1.take() {
                Some(result) => {
                    let (job, _) = self.jobs.remove(i);
                    match result {
                        // Revealed values live only for this call.
                        Ok(fields) => self.finish(&job, &fields, cx),
                        Err(e) => cx.host.toast_kind(&e, boo_plugin::ToastKind::Error),
                    }
                }
                None => i += 1,
            }
        }
        if let Some(message) = self.app_task.as_mut().and_then(Task::take) {
            self.app_task = None;
            if let Some(message) = message {
                cx.host.toast(&message);
            }
        }
        if self.clears_at.is_some_and(|t| Instant::now() >= t) {
            self.clear_clipboard(cx);
        }
    }

    fn clear_clipboard(&mut self, cx: &mut PluginContext) {
        self.clears_at = None;
        cx.host.copy("");
    }

    fn header(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        let theme = cx.theme;
        let ui_ctx = ui.ctx().clone();
        let more_owner = egui::Id::unique("onepassword.more");
        let status = self.loading().then_some("Loading");
        ui::Header::new("1Password").status(status).show(ui, theme, |bar| {
            let more = bar.button(Icon::Ellipsis, "More");
            if more.clicked() {
                let mut menu = ActionMenu::new();
                menu.action("Insert op run Prefix", MoreAction::InsertPrefix);
                menu.action("Open 1Password", MoreAction::OpenApp);
                menu.show_for(&ui_ctx, more_owner, &more);
            }
            if bar.button(Icon::RefreshCw, "Reload items").clicked() {
                self.reload(cx);
            }
        });
        match ActionMenu::<MoreAction>::take(&ui_ctx, more_owner) {
            Some(MoreAction::InsertPrefix) => cx.host.send_text(RUN_PREFIX),
            Some(MoreAction::OpenApp) => self.open_app(cx),
            None => {}
        }
        let Some(loaded) = &self.loaded else { return };
        let mut account = Self::account(cx);
        let mut vault = Self::vault(cx);
        let (old_account, old_vault) = (account.clone(), vault.clone());
        if loaded.accounts.len() > 1 {
            let options = loaded.accounts.iter().map(|a| (Some(a.id.clone()), a.title()));
            let select = Select::new("1password-account", &mut account)
                .option(None, "Default account")
                .options(options)
                .width(ui.available_width());
            ui.add(select);
        }
        if !loaded.vaults.is_empty() {
            let options = loaded.vaults.iter().map(|v| (Some(v.id.clone()), v.name.clone()));
            let select = Select::new("1password-vault", &mut vault)
                .option(None, "All Vaults")
                .options(options)
                .width(ui.available_width());
            ui.add(select);
        }
        if vault != old_vault {
            cx.set_setting(VAULT_KEY, vault.unwrap_or_default());
        }
        if account != old_account {
            cx.set_setting(ACCOUNT_KEY, account.unwrap_or_default());
            cx.set_setting(VAULT_KEY, "");
            self.details.clear();
            self.reload(cx);
        }
    }

    fn error_view(&mut self, ui: &mut Ui, cx: &mut PluginContext, error: &str) {
        let theme = cx.theme;
        if !model::needs_sign_in(error) {
            ui::error_card(ui, theme, error, false);
            return;
        }
        let details = &mut self.error_details;
        let state = EmptyState::new(Icon::Lock, SIGN_IN_TITLE).body(SIGN_IN_HELP).action("Sign in").secondary("Retry");
        let (response, ()) = state.show_with(ui, theme, |ui| {
            ui.add_space(Space::MD);
            let chevron = if *details { Icon::ChevronDown } else { Icon::ChevronRight };
            let toggle = Button::plain("Details").icon(chevron).size(ButtonSize::Sm).tooltip("The op CLI's error");
            if ui.add(toggle).clicked() {
                *details = !*details;
            }
            if *details {
                ui::card(ui, theme, |ui| {
                    let text = Type::MonoCaption.rich(error.trim()).color(theme.text_secondary);
                    ui.add(egui::Label::new(text).wrap().selectable(true));
                });
            }
        });
        if response.action {
            self.open_app(cx);
        }
        if response.secondary {
            self.reload(cx);
        }
    }

    /// Whether the list can show: the filter hides while an error (signed
    /// out, say) stands in for the items.
    fn shows_filter(&self) -> bool {
        self.error.is_none()
    }
}

/// The right-click menu of one item, as a native menu.
fn item_actions(item: &Item, fields: Option<&[Field]>) -> ActionMenu<Request> {
    let job = |act: Act, target: Target| Request::Job(Job { act, target, item: item.clone() });
    let secrets: &[Secret] =
        if item.category == "LOGIN" { &[Secret::Password, Secret::Username, Secret::Otp] } else { &[Secret::Password] };
    let mut menu = ActionMenu::new();
    for &secret in secrets {
        menu.action(format!("Copy {}", secret.title()), job(Act::Copy, Target::Secret(secret)));
    }
    menu.separator();
    menu.action("Type Password", job(Act::Type(false), Target::Secret(Secret::Password)));
    menu.action("Type Password and Return", job(Act::Type(true), Target::Secret(Secret::Password)));
    if item.category == "LOGIN" {
        menu.action("Type One-Time Code", job(Act::Type(false), Target::Secret(Secret::Otp)));
    }
    menu.separator();
    menu.action("Insert op:// Reference", job(Act::Reference, Target::Secret(Secret::Password)));
    menu.action("Insert op read Command", job(Act::ReadCommand, Target::Secret(Secret::Password)));
    menu.submenu("Fields", |m| match fields {
        None => {
            m.add(MenuItem::new("", "Loading…").enabled(false), Request::Details(item.clone()));
        }
        Some([]) => {
            m.add(MenuItem::new("", "No fields").enabled(false), Request::Details(item.clone()));
        }
        Some(fields) => {
            for field in fields {
                m.submenu(field.menu_title(), |m| {
                    let target = || Target::Field(field.id.clone());
                    let label = field.display_label();
                    m.action(format!("Copy {label}"), job(Act::Copy, target()));
                    m.action("Type into Terminal", job(Act::Type(false), target()));
                    m.action("Type into Terminal and Return", job(Act::Type(true), target()));
                    if field.reference.is_some() {
                        m.action("Insert op:// Reference", job(Act::Reference, target()));
                        m.action("Insert op read Command", job(Act::ReadCommand, target()));
                    }
                });
            }
        }
    });
    if let Some(url) = item.web_url() {
        menu.separator();
        menu.action("Open in Browser", Request::OpenUrl(url));
    }
    menu
}

impl Plugin for OnePasswordPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "1Password", "key")
            .description("Search 1Password items, copy or type secrets, insert op:// references")
            .order(75)
            .off_by_default()
            .settings(SETTINGS)
    }

    fn is_available(&self, _terminal: &TerminalContext) -> bool {
        if self.fake.is_some() {
            return true;
        }
        let mut cache = self.op_cache.lock().unwrap_or_else(|e| e.into_inner());
        match *cache {
            Some((at, found)) if at.elapsed() < Duration::from_secs(60) => found,
            _ => {
                let found = cli::find_op(self.home.as_deref()).is_some();
                *cache = Some((Instant::now(), found));
                found
            }
        }
    }

    fn deactivate(&mut self) {
        self.loaded = None;
        self.loaded_at = None;
        self.details.clear();
    }

    fn update(&mut self, cx: &mut PluginContext) {
        self.settle(cx);
    }

    fn commands(&self) -> Vec<Command> {
        vec![
            Command::new("1password.reload", "Reload 1Password Items"),
            Command::new("1password.open", "Open 1Password"),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        match id {
            "1password.reload" => self.reload(cx),
            "1password.open" => self.open_app(cx),
            _ => return false,
        }
        true
    }

    /// Pinned header: title, actions, account and vault pickers, filter field.
    fn sidebar_header(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        self.header(ui, cx);
        if self.shows_filter() {
            ui::search(ui, &mut self.query, "Filter items");
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        if self.waker.is_none() {
            self.waker = Some(poll::waker(ui.ctx()));
        }
        self.settle(cx);
        if !self.loading() && self.loaded_at.is_none_or(|t| t.elapsed() >= STALE_AFTER) {
            self.reload(cx);
        }
        let theme = cx.theme;
        if let Some(error) = self.error.clone() {
            self.error_view(ui, cx, &error);
            return;
        }
        let Some(loaded) = &self.loaded else {
            EmptyState::loading("Loading items…").show(ui, theme);
            return;
        };
        if loaded.items.is_empty() {
            let state = EmptyState::new(Icon::Key, "No items").body("Items from your 1Password vaults show here.");
            if state.action_icon("Reload", Icon::RefreshCw).show(ui, theme).action {
                self.reload(cx);
            }
            return;
        }
        let query = self.query.trim().to_lowercase();
        let vault = Self::vault(cx);
        let recent = Self::recent(cx);
        let groups = model::groups(&loaded.items, vault.as_deref(), &recent, &query);
        if groups.is_empty() {
            ui::empty(ui, theme, "No matches");
        }
        let mut request = None;
        egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
            for (title, items) in &groups {
                if groups.len() > 1 {
                    ui::section(ui, theme, title);
                }
                for item in items {
                    let mut detail = item.detail.clone();
                    if vault.is_none() && !item.vault_name.is_empty() {
                        detail = if detail.is_empty() {
                            item.vault_name.clone()
                        } else {
                            format!("{detail} · {}", item.vault_name)
                        };
                    }
                    let label =
                        if item.favorite { format!("{} {}", item.title, Icon::Star) } else { item.title.clone() };
                    let response = ui.push_id((title, &item.id), |ui| {
                        ui::row(ui, theme, item.icon(), &label, &detail, false)
                            .on_hover_text("Click to copy, type or insert")
                    });
                    let response = response.inner;
                    let fields = self.details.get(&item.id).map(Vec::as_slice);
                    let owner = egui::Id::unique(("onepassword.item_menu", title, &item.id));
                    if response.clicked() || response.secondary_clicked() {
                        // The details load while the menu is open, as the popup does.
                        if fields.is_none() && request.is_none() {
                            request = Some(Request::Details((*item).clone()));
                        }
                        item_actions(item, fields).show(ui.ctx(), owner);
                    }
                    if let Some(pick) = ActionMenu::<Request>::take(ui.ctx(), owner) {
                        request = Some(pick);
                    }
                }
            }
        });
        if let Some(at) = self.clears_at {
            let left = at.saturating_duration_since(Instant::now()).as_secs();
            ui.horizontal(|ui| {
                ui::empty(ui, theme, &format!("Clipboard clears in {left}s"));
                if ui.add(Button::plain("Clear Now").size(ButtonSize::Sm)).clicked() {
                    self.clear_clipboard(cx);
                }
            });
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        match request {
            Some(Request::Job(job)) => self.start(job, cx),
            Some(Request::OpenUrl(url)) => Self::open_url(&url, cx),
            Some(Request::Details(item)) => self.fetch_details(item, cx),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use boo_plugin::{RecordingHost, Theme};

    use super::*;

    fn item(category: &str) -> Item {
        Item {
            id: "i1".into(),
            title: "GitHub".into(),
            category: category.into(),
            vault_id: String::new(),
            vault_name: String::new(),
            detail: String::new(),
            url: None,
            favorite: false,
        }
    }

    fn fields() -> Vec<Field> {
        model::fields(
            r#"{"fields":[
              {"id":"username","type":"STRING","purpose":"USERNAME","label":"username","value":"me","reference":"op://P/GitHub/username"},
              {"id":"password","type":"CONCEALED","purpose":"PASSWORD","label":"password","value":"s3cret","reference":"op://P/My Item/password"}
            ]}"#,
        )
    }

    fn job(act: Act, target: Target) -> Job {
        Job { act, target, item: item("LOGIN") }
    }

    #[test]
    fn signed_out_hides_the_filter_and_draws_one_empty_state() {
        let mut plugin = OnePasswordPlugin::with_runner(Arc::new(|_: &[&str]| {
            Ok(Output { status: Some(0), stdout: "[]".into(), stderr: String::new() })
        }));
        assert!(plugin.shows_filter());
        let raw = "[ERROR] 2026/01/01 10:00:00 You are not currently signed in.\nPlease run op signin.";
        plugin.error = Some(raw.into());
        assert!(!plugin.shows_filter());
        let (terminal, theme, mut host) = (TerminalContext::default(), Theme::default(), RecordingHost::new());
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        let ctx = egui::Context::default();
        for open in [false, true] {
            plugin.error_details = open;
            ctx.run_ui(Default::default(), |ui| {
                plugin.sidebar_header(ui, &mut cx);
                plugin.error_view(ui, &mut cx, raw);
            })
            .textures_delta
            .clear();
        }
        assert!(plugin.query.is_empty());
        plugin.error = None;
        assert!(plugin.shows_filter());
    }

    #[test]
    fn manifest_matches_swift() {
        let m = OnePasswordPlugin::new(None).manifest();
        assert_eq!(m.id, "1password");
        assert_eq!(m.name, "1Password");
        assert!(!m.default_enabled);
        assert_eq!(m.settings[0].key, LINK_MODE_KEY);
    }

    #[test]
    fn copy_and_type() {
        let mut host = RecordingHost::new();
        let out = perform(&job(Act::Copy, Target::Secret(Secret::Password)), &fields(), &mut host);
        assert_eq!(out, Outcome { message: "Copied password of GitHub".into(), copied: true, done: true });
        perform(&job(Act::Type(true), Target::Field("username".into())), &fields(), &mut host);
        assert_eq!(host.calls, vec!["copy s3cret".to_string(), r#"control send_text {"text":"me\r"}"#.to_string()]);
        let out = perform(&job(Act::Copy, Target::Secret(Secret::Otp)), &fields(), &mut host);
        assert_eq!(out.message, "GitHub has no one-time code");
        assert!(!out.done);
    }

    #[test]
    fn references() {
        let mut host = RecordingHost::new();
        perform(&job(Act::ReadCommand, Target::Secret(Secret::Password)), &fields(), &mut host);
        perform(&job(Act::Reference, Target::Field("username".into())), &fields(), &mut host);
        assert_eq!(
            host.calls,
            vec![
                r#"control send_text {"text":"op read 'op://P/My Item/password'"}"#.to_string(),
                r#"control send_text {"text":"op://P/GitHub/username"}"#.to_string(),
            ]
        );
        let out = perform(&job(Act::Reference, Target::Secret(Secret::Otp)), &fields(), &mut host);
        assert_eq!(out.message, "one-time code has no op:// reference");
    }

    fn settle(plugin: &mut OnePasswordPlugin, cx: &mut PluginContext) {
        for _ in 0..400 {
            plugin.update(cx);
            if plugin.jobs.is_empty() && plugin.load.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("op jobs did not finish");
    }

    #[test]
    fn job_reveals_copies_and_remembers_use() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();
        let runner: OpRunner = Arc::new(move |args: &[&str]| {
            seen.lock().unwrap().push(args.join(" "));
            Ok(Output {
                status: Some(0),
                stdout: r#"{"fields":[{"id":"password","type":"CONCEALED","purpose":"PASSWORD","value":"pw"}]}"#.into(),
                stderr: String::new(),
            })
        });
        let mut plugin = OnePasswordPlugin::with_runner(runner);
        let (terminal, theme, mut host) = (TerminalContext::default(), Theme::default(), RecordingHost::new());
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        cx.set_setting(ACCOUNT_KEY, "A1");
        plugin.start(job(Act::Copy, Target::Secret(Secret::Password)), &mut cx);
        settle(&mut plugin, &mut cx);
        assert_eq!(calls.lock().unwrap()[0], "item get i1 --format json --reveal --account A1");
        assert_eq!(OnePasswordPlugin::recent(&cx), vec!["i1"]);
        assert!(plugin.clears_at.is_some());
        plugin.clears_at = Some(Instant::now());
        plugin.update(&mut cx);
        assert_eq!(host.calls_to("copy"), vec!["copy pw", "copy "]);
    }

    #[test]
    fn load_clears_unknown_vault() {
        let runner: OpRunner = Arc::new(|args: &[&str]| {
            let stdout = match args[0] {
                "vault" => r#"[{"id":"v1","name":"Private"}]"#,
                _ => "[]",
            };
            Ok(Output { status: Some(0), stdout: stdout.into(), stderr: String::new() })
        });
        let mut plugin = OnePasswordPlugin::with_runner(runner);
        let (terminal, theme, mut host) = (TerminalContext::default(), Theme::default(), RecordingHost::new());
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        cx.set_setting(VAULT_KEY, "gone");
        plugin.reload(&cx);
        settle(&mut plugin, &mut cx);
        assert_eq!(OnePasswordPlugin::vault(&cx), None);
        assert_eq!(plugin.loaded.as_ref().unwrap().vaults.len(), 1);
    }

    #[test]
    fn open_url_follows_setting() {
        let (terminal, theme, mut host) = (TerminalContext::default(), Theme::default(), RecordingHost::new());
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        let url = Item { url: Some("github.com".into()), ..item("LOGIN") }.web_url().unwrap();
        OnePasswordPlugin::open_url(&url, &mut cx);
        cx.set_setting(LINK_MODE_KEY, "externalBrowser");
        OnePasswordPlugin::open_url(&url, &mut cx);
        assert_eq!(host.calls, vec!["open_tab browser https://github.com", "open_external https://github.com"]);
    }
}
