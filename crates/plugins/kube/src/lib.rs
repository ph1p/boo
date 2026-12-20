//! Kubernetes: pods, workloads, jobs, services and ingresses of the current
//! kube context and namespace, plus a `⎈ context/namespace` status item.
//!
//! Layers: [`model`] parses kubectl JSON and builds command lines (pure,
//! tested), [`fetch`] runs kubectl on poll threads with timeouts, and
//! [`KubePlugin`] draws. The expanded sections are polled while the panel
//! shows (Swift streamed `kubectl get -w`; polling keeps it simple).

pub mod fetch;
pub mod model;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use boo_plugin::egui::{self, Color32, RichText};
use boo_plugin::menu::ActionMenu;
use boo_plugin::poll::Waker;
use boo_plugin::serde_json::Value;
use boo_plugin::style::{ButtonSize, Icon, Select};
use boo_plugin::{
    poll, ui, Command, Confirm, Host, Manifest, MenuItem, Plugin, PluginContext, Poller, Registry, StatusItem, Task,
    Tone,
};

use fetch::{ConfigCache, ConfigState};
use model::{Health, JobHealth, KubeCommand, KubeKind, Resources};

pub const ID: &str = "kube";
/// Swift's UserDefaults key for the open sections, kept as a plugin setting.
pub const EXPANDED_KEY: &str = "KubeExpandedKinds";
pub const SWITCH: &str = "kube.switch";
pub const EVENTS: &str = "kube.events";
pub const REFRESH: &str = "kube.refresh";
/// Run by the host dialog on yes: carries out [`KubePlugin::confirming`].
const CONFIRMED: &str = "kube.confirmed";
/// Run by the scale dialog on yes: `kube.scale:<kind>/<name>:<replicas>`.
const SCALE_PREFIX: &str = "kube.scale:";
const CONTEXT_PREFIX: &str = "kube.context.";
const NAMESPACE_PREFIX: &str = "kube.namespace.";

const CONFIG_INTERVAL: Duration = Duration::from_secs(3);
const LIST_INTERVAL: Duration = Duration::from_secs(5);
const NAMESPACES_INTERVAL: Duration = Duration::from_secs(60);

pub fn register(registry: &mut Registry) {
    registry.add_plugin(KubePlugin::default());
}

/// The kubectl args of a scale dialog's answer (`kube.scale:<target>:<n>`).
fn scale_args(id: &str) -> Option<Vec<String>> {
    let (target, replicas) = id.strip_prefix(SCALE_PREFIX)?.rsplit_once(':')?;
    let replicas: u32 = replicas.parse().ok()?;
    let mut scale = args(&["scale", target]);
    scale.push(format!("--replicas={replicas}"));
    Some(scale)
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A kubectl call that changes something, run off the UI thread.
struct Action {
    task: Task<Result<(), String>>,
    /// Re-read the kubeconfig afterwards (context or namespace switch).
    reload_config: bool,
}

pub struct KubePlugin {
    cache: ConfigCache,
    config: Poller<ConfigState>,
    namespaces: Poller<Vec<String>>,
    lists: HashMap<KubeKind, Poller<Result<Resources, String>>>,
    expanded: Option<HashSet<KubeKind>>,
    filter: String,
    actions: Vec<Action>,
    /// The scoped kubectl args the open confirm dialog asks about.
    confirming: Option<Vec<String>>,
}

impl Default for KubePlugin {
    fn default() -> Self {
        Self {
            cache: Arc::new(Mutex::new(None)),
            config: Poller::new(CONFIG_INTERVAL),
            namespaces: Poller::new(NAMESPACES_INTERVAL),
            lists: HashMap::new(),
            expanded: None,
            filter: String::new(),
            actions: Vec::new(),
            confirming: None,
        }
    }
}

/// The open sections from the stored setting, the defaults when unset.
pub fn expanded_from(value: Option<&Value>) -> HashSet<KubeKind> {
    match value.and_then(Value::as_array) {
        Some(list) => list.iter().filter_map(Value::as_str).filter_map(KubeKind::from_raw).collect(),
        None => KubeKind::EXPANDED_BY_DEFAULT.into_iter().collect(),
    }
}

/// The status item text, `None` without a context.
pub fn status_text(config: &ConfigState) -> Option<String> {
    config.context().map(|ctx| format!("{} {ctx}/{}", Icon::Ship, config.namespace()))
}

/// The `⎈ context/namespace` item: a menu to switch either, red when a rule
/// guards the context. `namespaces` empty: only the current one.
pub fn status_item(config: &ConfigState, namespaces: &[String]) -> Option<StatusItem> {
    let text = status_text(config)?;
    let current = config.context();
    let mut menu = vec![MenuItem::Label("Context".into())];
    for name in config.info.iter().flat_map(|i| &i.contexts) {
        menu.push(MenuItem::checked(name, format!("{CONTEXT_PREFIX}{name}"), Some(name.as_str()) == current));
    }
    menu.push(MenuItem::Separator);
    menu.push(MenuItem::Label("Namespace".into()));
    let namespace = config.namespace();
    let fallback = [namespace.to_string()];
    let names = if namespaces.is_empty() { &fallback[..] } else { namespaces };
    for name in names {
        menu.push(MenuItem::checked(name, format!("{NAMESPACE_PREFIX}{name}"), name == namespace));
    }
    menu.push(MenuItem::Separator);
    menu.push(MenuItem::action("Show Panel", SWITCH));
    menu.push(MenuItem::action("Watch Events", EVENTS));
    let (tone, tooltip) = if config.guarded {
        (Tone::Error, "Kubernetes context / namespace\nA rule switches profile for this context")
    } else {
        (Tone::Normal, "Kubernetes context / namespace")
    };
    Some(
        StatusItem::new(text)
            .named("context", "Kubernetes Context")
            .tooltip(tooltip)
            .right()
            .order(54)
            .tone(tone)
            .menu(menu)
            .on_click(SWITCH),
    )
}

impl KubePlugin {
    fn state(&self) -> Option<&ConfigState> {
        self.config.value()
    }

    fn command_builder(&self) -> KubeCommand {
        let state = self.state();
        KubeCommand::new(state.and_then(ConfigState::context), state.map(ConfigState::namespace))
    }

    fn poll_config(&mut self, waker: Option<Waker>) {
        let cache = self.cache.clone();
        self.config.poll("config", waker, move |_| fetch::load_config(&cache));
    }

    fn poll_namespaces(&mut self, waker: Option<Waker>) {
        let Some(state) = self.config.value() else { return };
        let (Some(path), Some(ctx)) = (state.kubectl.clone(), state.context().map(String::from)) else { return };
        self.namespaces.poll(&ctx, waker, move |ctx| fetch::namespaces(&path, &ctx));
    }

    fn poll_lists(&mut self, waker: Option<Waker>) {
        let Some(state) = self.config.value() else { return };
        let (Some(path), Some(ctx)) = (state.kubectl.clone(), state.context().map(String::from)) else { return };
        let ns = state.namespace().to_string();
        let key = format!("{ctx}\u{1f}{ns}");
        for kind in self.expanded.clone().unwrap_or_default() {
            let (path, ctx, ns) = (path.clone(), ctx.clone(), ns.clone());
            let poller = self.lists.entry(kind).or_insert_with(|| Poller::new(LIST_INTERVAL));
            poller.poll(&key, waker.clone(), move |_| fetch::list(&path, &ctx, &ns, kind));
        }
    }

    /// Collects finished actions; refreshes what they changed.
    fn settle_actions(&mut self, host: &mut dyn Host) {
        let mut reload = false;
        let mut changed = false;
        self.actions.retain_mut(|action| match action.task.take() {
            Some(result) => {
                if let Err(e) = result {
                    host.toast_kind(&e, boo_plugin::ToastKind::Error);
                }
                reload |= action.reload_config;
                changed = true;
                false
            }
            None => true,
        });
        if reload {
            *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
            self.config.refresh();
            self.namespaces.refresh();
        }
        if changed {
            for poller in self.lists.values_mut() {
                poller.refresh();
            }
        }
    }

    /// Runs `kubectl args` in the background. `scoped` adds the current
    /// context and namespace.
    fn run(&mut self, args: Vec<String>, scoped: bool, reload_config: bool, waker: Option<Waker>) {
        let Some(state) = self.state() else { return };
        let Some(path) = state.kubectl.clone() else { return };
        let mut full = Vec::new();
        if scoped {
            if let Some(ctx) = state.context() {
                full.extend(["--context".to_string(), ctx.to_string()]);
            }
            full.extend(["-n".to_string(), state.namespace().to_string()]);
        }
        full.extend(args);
        let timeout = if scoped { fetch::ACTION_TIMEOUT } else { fetch::CONFIG_TIMEOUT };
        let task = Task::spawn(waker, move || {
            let refs: Vec<&str> = full.iter().map(String::as_str).collect();
            fetch::kubectl(&path, &refs, timeout).map(|_| ())
        });
        self.actions.push(Action { task, reload_config });
    }

    fn use_context(&mut self, name: &str, waker: Option<Waker>) {
        self.run(vec!["config".into(), "use-context".into(), name.into()], false, true, waker);
    }

    fn use_namespace(&mut self, name: &str, waker: Option<Waker>) {
        let args = ["config", "set-context", "--current", "--namespace", name];
        self.run(args.iter().map(|s| s.to_string()).collect(), false, true, waker);
    }

    fn set_expanded(&mut self, kind: KubeKind, open: bool, cx: &mut PluginContext) {
        let set = self.expanded.get_or_insert_with(|| expanded_from(None));
        if open {
            set.insert(kind);
        } else {
            set.remove(&kind);
        }
        let raw: Vec<Value> = KubeKind::ALL.iter().filter(|k| set.contains(k)).map(|k| Value::from(k.raw())).collect();
        cx.set_setting(EXPANDED_KEY, Value::Array(raw));
    }

    /// `In context/namespace.` plus `info`.
    fn place_info(&self, info: &str) -> String {
        let place =
            self.state().map(|s| format!("{}/{}", s.context().unwrap_or(""), s.namespace())).unwrap_or_default();
        if info.is_empty() {
            format!("In {place}.")
        } else {
            format!("In {place}. {info}")
        }
    }

    /// Opens the host dialog; [`CONFIRMED`] runs `args` on yes.
    fn confirm(&mut self, host: &mut dyn Host, title: String, info: &str, button: &'static str, args: Vec<String>) {
        let mut dialog = Confirm::new(title, button, CONFIRMED).message(self.place_info(info));
        if button == "Delete" {
            dialog = dialog.destructive();
        }
        self.confirming = Some(args);
        host.confirm(dialog);
    }
}

/// What a row's menu asked for.
#[derive(Clone)]
enum Do {
    Tab(String),
    Copy(String),
    Open(String),
    Confirm { title: String, info: &'static str, button: &'static str, args: Vec<String> },
    Scale { target: String, replicas: i64 },
    Run(Vec<String>),
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// Describe, View YAML, Edit… and Copy Name.
fn inspect_items(menu: &mut ActionMenu<Do>, k: &KubeCommand, target: &str, name: &str) {
    menu.action("Describe", Do::Tab(k.describe(target)));
    menu.action("View YAML", Do::Tab(k.yaml(target)));
    menu.action("Edit…", Do::Tab(k.edit(target)));
    menu.action("Copy Name", Do::Copy(name.to_string()));
}

/// Opens the native menu `build` fills when `row` is right-clicked, and
/// stores the chosen action in `out`. Call it every frame for each row.
fn row_menu(
    ui: &egui::Ui,
    row: &egui::Response,
    key: (&str, &str),
    out: &mut Option<Do>,
    build: impl FnOnce(&mut ActionMenu<Do>),
) {
    let owner = egui::Id::unique(("kube.row_menu", key.0, key.1));
    if row.secondary_clicked() {
        let mut menu = ActionMenu::new();
        build(&mut menu);
        menu.show(ui.ctx(), owner);
    }
    if let Some(pick) = ActionMenu::<Do>::take(ui.ctx(), owner) {
        *out = Some(pick);
    }
}

fn port_free(port: i64) -> bool {
    u16::try_from(port).is_ok_and(|p| std::net::TcpListener::bind(("127.0.0.1", p)).is_ok())
}

fn port_forward(k: &KubeCommand, target: &str, port: i64) -> Do {
    Do::Tab(k.port_forward(target, port, model::free_local_port(port, port_free)))
}

fn health_color(theme: &boo_plugin::Theme, health: Health) -> Color32 {
    match health {
        Health::Ok => theme.green,
        Health::Pending => theme.yellow,
        Health::Failing => theme.red,
        Health::Done => theme.muted,
    }
}

fn age(created: &Option<String>, now: u64) -> String {
    created
        .as_deref()
        .and_then(model::parse_timestamp)
        .map(|t| model::compact_age(now.saturating_sub(t)))
        .unwrap_or_default()
}

/// One row with a subtitle under the name.
fn item_row(
    ui: &mut egui::Ui,
    theme: &boo_plugin::Theme,
    color: Color32,
    name: &str,
    subtitle: &str,
    detail: &str,
) -> egui::Response {
    let label = if subtitle.is_empty() { name.to_string() } else { format!("{name}  ·  {subtitle}") };
    ui::row_colored(ui, theme, Icon::CircleDot, color, &label, detail, false).on_hover_text(name)
}

fn draw_section(
    ui: &mut egui::Ui,
    theme: &boo_plugin::Theme,
    kind: KubeKind,
    list: &Resources,
    filter: &str,
    k: &KubeCommand,
    out: &mut Option<Do>,
) {
    let now = now();
    let res = kind.resource();
    match list {
        Resources::Pods(pods) => {
            for pod in pods.iter().filter(|p| model::filter_matches(filter, &p.name, &[p.status()])) {
                let target = format!("pod/{}", pod.name);
                let subtitle =
                    format!("{} · {}/{} · {}{}", pod.status(), pod.ready, pod.total, Icon::RotateCcw, pod.restarts);
                let row = item_row(
                    ui,
                    theme,
                    health_color(theme, pod.health()),
                    &pod.name,
                    &subtitle,
                    &age(&pod.created, now),
                );
                if row.double_clicked() {
                    *out = Some(Do::Tab(k.logs(&pod.name, None, false)));
                }
                row_menu(ui, &row, ("pod", &pod.name), out, |menu| {
                    if pod.containers.len() > 1 {
                        menu.submenu("Exec Shell", |m| {
                            for c in &pod.containers {
                                m.action(c.clone(), Do::Tab(k.exec(&pod.name, Some(c))));
                            }
                        });
                        menu.submenu("Follow Logs", |m| {
                            for c in &pod.containers {
                                m.action(c.clone(), Do::Tab(k.logs(&pod.name, Some(c), false)));
                            }
                        });
                    } else {
                        menu.action("Exec Shell", Do::Tab(k.exec(&pod.name, None)));
                        menu.action("Follow Logs", Do::Tab(k.logs(&pod.name, None, false)));
                    }
                    for port in &pod.ports {
                        menu.action(
                            format!("Port-Forward localhost:{} → {port}", model::local_port(*port)),
                            port_forward(k, &target, *port),
                        );
                    }
                    if pod.restarts > 0 {
                        menu.action("Previous Logs", Do::Tab(k.logs(&pod.name, None, true)));
                    }
                    menu.separator();
                    inspect_items(menu, k, &target, &pod.name);
                    menu.separator();
                    menu.action(
                        "Delete Pod…",
                        Do::Confirm {
                            title: format!("Delete pod {}?", pod.name),
                            info: "A controller may recreate it.",
                            button: "Delete",
                            args: args(&["delete", "pod", &pod.name, "--wait=false"]),
                        },
                    );
                });
            }
        }
        Resources::Workloads(items) => {
            for w in items.iter().filter(|w| model::filter_matches(filter, &w.name, &[])) {
                let target = format!("{res}/{}", w.name);
                let subtitle =
                    if w.rolling() { format!("updating {}/{}", w.updated, w.replicas) } else { String::new() };
                let color = if w.healthy() { theme.green } else { theme.yellow };
                let row = item_row(ui, theme, color, &w.name, &subtitle, &format!("{}/{}", w.ready, w.replicas));
                if row.double_clicked() {
                    *out = Some(Do::Tab(k.logs(&target, None, false)));
                }
                row_menu(ui, &row, ("workload", &w.name), out, |menu| {
                    menu.action("Follow Logs", Do::Tab(k.logs(&target, None, false)));
                    menu.separator();
                    inspect_items(menu, k, &target, &w.name);
                    menu.separator();
                    if kind != KubeKind::DaemonSets {
                        menu.action("Scale…", Do::Scale { target: target.clone(), replicas: w.replicas });
                    }
                    menu.action(
                        "Rollout Restart…",
                        Do::Confirm {
                            title: format!("Restart {target}?"),
                            info: "",
                            button: "Restart",
                            args: args(&["rollout", "restart", &target]),
                        },
                    );
                });
            }
        }
        Resources::Jobs(items) => {
            for job in items.iter().filter(|j| model::filter_matches(filter, &j.name, &[])) {
                let target = format!("job/{}", job.name);
                let mut subtitle = format!("{}/{} done", job.succeeded, job.completions);
                if job.active > 0 {
                    subtitle.push_str(&format!(" · {} active", job.active));
                }
                if job.failed > 0 {
                    subtitle.push_str(&format!(" · {} failed", job.failed));
                }
                let color = match job.health() {
                    JobHealth::Complete => theme.green,
                    JobHealth::Failed => theme.red,
                    JobHealth::Running => theme.yellow,
                };
                let row = item_row(ui, theme, color, &job.name, &subtitle, &age(&job.created, now));
                if row.double_clicked() {
                    *out = Some(Do::Tab(k.logs(&target, None, false)));
                }
                row_menu(ui, &row, ("job", &job.name), out, |menu| {
                    menu.action("Follow Logs", Do::Tab(k.logs(&target, None, false)));
                    menu.separator();
                    inspect_items(menu, k, &target, &job.name);
                    menu.separator();
                    menu.action(
                        "Delete Job…",
                        Do::Confirm {
                            title: format!("Delete job {}?", job.name),
                            info: "Its pods are deleted too.",
                            button: "Delete",
                            args: args(&["delete", "job", &job.name, "--wait=false"]),
                        },
                    );
                });
            }
        }
        Resources::CronJobs(items) => {
            for cron in items.iter().filter(|c| model::filter_matches(filter, &c.name, &[])) {
                let target = format!("cronjob/{}", cron.name);
                let mut subtitle = cron.schedule.clone();
                if cron.suspended {
                    subtitle.push_str(" · suspended");
                }
                if cron.active > 0 {
                    subtitle.push_str(&format!(" · {} running", cron.active));
                }
                let color = if cron.suspended { theme.muted } else { theme.green };
                let row = item_row(ui, theme, color, &cron.name, &subtitle, &age(&cron.last_schedule, now));
                row_menu(ui, &row, ("cronjob", &cron.name), out, |menu| {
                    menu.action(
                        "Run Now…",
                        Do::Confirm {
                            title: format!("Run cronjob {} now?", cron.name),
                            info: "",
                            button: "Run",
                            args: args(&[
                                "create",
                                "job",
                                &model::manual_job_name(&cron.name, now),
                                &format!("--from=cronjob/{}", cron.name),
                            ]),
                        },
                    );
                    let (label, suspend) = if cron.suspended { ("Resume", false) } else { ("Suspend", true) };
                    let patch = format!("{{\"spec\":{{\"suspend\":{suspend}}}}}");
                    menu.action(label, Do::Run(args(&["patch", "cronjob", &cron.name, "--type=merge", "-p", &patch])));
                    menu.separator();
                    inspect_items(menu, k, &target, &cron.name);
                });
            }
        }
        Resources::Services(items) => {
            for svc in items.iter().filter(|s| model::filter_matches(filter, &s.name, &[&s.kind])) {
                let target = format!("svc/{}", svc.name);
                let subtitle = match &svc.cluster_ip {
                    Some(ip) => format!("{} · {ip}", svc.kind),
                    None => svc.kind.clone(),
                };
                let row = item_row(ui, theme, theme.blue, &svc.name, &subtitle, &svc.ports_label());
                if row.double_clicked() {
                    if let Some(port) = svc.ports.first() {
                        *out = Some(port_forward(k, &target, port.port));
                    }
                }
                row_menu(ui, &row, ("service", &svc.name), out, |menu| {
                    if !svc.ports.is_empty() {
                        menu.submenu("Port-Forward", |m| {
                            for port in &svc.ports {
                                let label = format!("localhost:{} → {}", model::local_port(port.port), port.port);
                                m.action(label, port_forward(k, &target, port.port));
                            }
                        });
                        menu.separator();
                    }
                    inspect_items(menu, k, &target, &svc.name);
                });
            }
        }
        Resources::Ingresses(items) => {
            for ing in items.iter() {
                let hosts: Vec<&str> = ing.hosts.iter().map(String::as_str).collect();
                if !model::filter_matches(filter, &ing.name, &hosts) {
                    continue;
                }
                let target = format!("ingress/{}", ing.name);
                let row = item_row(ui, theme, theme.blue, &ing.name, &hosts.join(", "), &age(&ing.created, now));
                if row.double_clicked() {
                    if let Some(url) = ing.hosts.iter().find_map(|h| ing.url(h)) {
                        *out = Some(Do::Open(url));
                    }
                }
                row_menu(ui, &row, ("ingress", &ing.name), out, |menu| {
                    for host in &ing.hosts {
                        if let Some(url) = ing.url(host) {
                            menu.action(format!("Open {host}"), Do::Open(url));
                        }
                    }
                    if !ing.hosts.is_empty() {
                        menu.separator();
                    }
                    inspect_items(menu, k, &target, &ing.name);
                });
            }
        }
    }
}

impl Plugin for KubePlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Kubernetes", "helm")
            .description("Pods, workloads, jobs, services and ingresses of the current kube context")
            .off_by_default()
    }

    fn deactivate(&mut self) {
        self.lists.clear();
        self.config.reset();
        self.namespaces.reset();
        *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn update(&mut self, cx: &mut PluginContext) {
        if self.expanded.is_none() {
            self.expanded = Some(expanded_from(cx.setting(EXPANDED_KEY).as_ref()));
        }
        self.settle_actions(cx.host);
        self.poll_config(cx.host.waker());
        // The status menu lists them too.
        self.poll_namespaces(cx.host.waker());
    }

    /// Draws the pinned header with the context and namespace menus and the events button.
    fn sidebar_header(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        let waker = poll::waker(ui.ctx());
        let theme = cx.theme;
        // The header shows in every state; the rest needs a context.
        let ready = self.state().cloned().and_then(|s| Some((s.context()?.to_string(), s)));
        let mut events = false;
        ui::Header::new("Kubernetes").show(ui, theme, |bar| {
            if ready.is_some() {
                events = bar.button(Icon::ScrollText, "Watch events in a new tab").clicked();
            }
        });
        let Some((context, state)) = ready else { return };
        let namespace = state.namespace().to_string();
        let k = self.command_builder();

        let mut switch_context = None;
        let mut switch_namespace = None;
        ui::toolbar(ui, |ui| {
            let mut picked = context.clone();
            let contexts = state.info.iter().flat_map(|i| &i.contexts).map(|name| (name.clone(), name.clone()));
            let mut select = Select::new("kube.context", &mut picked).options(contexts).size(ButtonSize::Sm);
            if state.guarded {
                select = select.color(theme.red);
            }
            let tip = if state.guarded {
                "A rule switches profile for this context"
            } else {
                "Switch context (kubectl config use-context)"
            };
            if ui.add(select).on_hover_text(tip).changed() {
                switch_context = Some(picked);
            }
            ui.label(RichText::new("/").color(theme.text_secondary));
            let mut picked = namespace.clone();
            let mut names = self.namespaces.value().cloned().unwrap_or_default();
            if names.is_empty() {
                names.push(namespace.clone());
            }
            let select = Select::new("kube.namespace", &mut picked)
                .options(names.into_iter().map(|name| (name.clone(), name)))
                .size(ButtonSize::Sm);
            if ui.add(select).on_hover_text("Switch namespace").changed() {
                switch_namespace = Some(picked);
            }
        });
        if let Some(name) = switch_context {
            self.use_context(&name, Some(waker.clone()));
        }
        if let Some(name) = switch_namespace {
            self.use_namespace(&name, Some(waker.clone()));
        }
        if events {
            cx.host.new_tab(None, Some(&k.events()));
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        let waker = poll::waker(ui.ctx());
        self.settle_actions(cx.host);
        self.poll_config(Some(waker.clone()));
        self.poll_namespaces(Some(waker.clone()));
        self.poll_lists(Some(waker.clone()));
        let theme = cx.theme;

        let Some(state) = self.state().cloned() else {
            ui::EmptyState::loading("Reading kubeconfig…").show(ui, theme);
            return;
        };
        if state.context().is_none() {
            let empty = if state.kubectl.is_none() {
                ui::EmptyState::new(Icon::Ship, "kubectl not found").body("Install kubectl and put it on your PATH.")
            } else {
                ui::EmptyState::new(Icon::Ship, "No current kube context")
                    .body("Pick one with kubectl config use-context.")
            };
            empty.show(ui, theme);
            return;
        }
        let k = self.command_builder();

        ui::search(ui, &mut self.filter, "Filter");
        if let Some(message) = state.error.clone() {
            ui::error(ui, theme, &message);
        }

        let mut action: Option<Do> = None;
        let mut toggle: Option<(KubeKind, bool)> = None;
        let expanded = self.expanded.clone().unwrap_or_default();
        for kind in KubeKind::ALL {
            let open = expanded.contains(&kind);
            let list = self.lists.get(&kind).and_then(|p| p.value());
            let mut detail = match list {
                Some(Ok(items)) if open => items.len().to_string(),
                _ => String::new(),
            };
            if let Some(Ok(items)) = list.filter(|_| open) {
                let bad = items.unhealthy();
                if bad > 0 {
                    detail.push_str(&format!(" · {bad} unhealthy"));
                }
            }
            let arrow = if open { Icon::ChevronDown } else { Icon::ChevronRight };
            let header = ui::row(ui, theme, arrow, &kind.title().to_uppercase(), &detail, false);
            if header.clicked() {
                toggle = Some((kind, !open));
            }
            if !open {
                continue;
            }
            match list {
                None => ui::loading(ui, theme, "Loading…"),
                Some(Err(e)) => ui::error(ui, theme, e),
                Some(Ok(items)) if items.is_empty() => {
                    ui::empty(ui, theme, &format!("No {}", kind.title().to_lowercase()))
                }
                Some(Ok(items)) => draw_section(ui, theme, kind, items, &self.filter, &k, &mut action),
            }
        }
        if let Some((kind, open)) = toggle {
            self.set_expanded(kind, open, cx);
            if !open {
                self.lists.remove(&kind);
            }
        }

        match action {
            Some(Do::Tab(command)) => cx.host.new_tab(None, Some(&command)),
            Some(Do::Copy(text)) => cx.host.copy(&text),
            Some(Do::Open(url)) => cx.host.open_external(&url),
            Some(Do::Run(args)) => self.run(args, true, false, Some(waker)),
            Some(Do::Confirm { title, info, button, args }) => self.confirm(cx.host, title, info, button, args),
            Some(Do::Scale { target, replicas }) => {
                let (res, name) = target.split_once('/').unwrap_or(("", &target));
                let dialog = Confirm::new(format!("Scale {res} {name}"), "Scale", format!("{SCALE_PREFIX}{target}:"))
                    .message(self.place_info(""))
                    .number(u32::try_from(replicas).unwrap_or(0), "Replicas");
                cx.host.confirm(dialog);
            }
            None => {}
        }
    }

    fn status(&mut self, _cx: &mut PluginContext) -> Vec<StatusItem> {
        let Some(state) = self.state() else { return Vec::new() };
        let namespaces = self.namespaces.value().cloned().unwrap_or_default();
        status_item(state, &namespaces).into_iter().collect()
    }

    fn commands(&self) -> Vec<Command> {
        let mut list = vec![
            Command::new(SWITCH, "Kubernetes: Switch Context or Namespace…"),
            Command::new(EVENTS, "Kubernetes: Watch Events"),
            Command::new(REFRESH, "Kubernetes: Refresh"),
        ];
        if let Some(state) = self.state() {
            let current = state.context();
            for name in state.info.iter().flat_map(|i| &i.contexts) {
                if Some(name.as_str()) != current {
                    list.push(Command::new(
                        format!("{CONTEXT_PREFIX}{name}"),
                        format!("Kubernetes: Use Context {name}"),
                    ));
                }
            }
            for name in self.namespaces.value().into_iter().flatten() {
                if name != state.namespace() {
                    list.push(Command::new(
                        format!("{NAMESPACE_PREFIX}{name}"),
                        format!("Kubernetes: Use Namespace {name}"),
                    ));
                }
            }
        }
        list
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        match id {
            SWITCH => cx.host.show_sidebar_panel(ID),
            CONFIRMED => {
                if let Some(args) = self.confirming.take() {
                    self.run(args, true, false, cx.host.waker());
                }
            }
            EVENTS => {
                if self.state().is_some_and(|s| s.context().is_some()) {
                    cx.host.new_tab(None, Some(&self.command_builder().events()));
                }
            }
            REFRESH => {
                *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
                self.config.refresh();
                self.namespaces.refresh();
                self.lists.values_mut().for_each(Poller::refresh);
            }
            _ => {
                if let Some(scale) = scale_args(id) {
                    self.run(scale, true, false, cx.host.waker());
                } else if let Some(name) = id.strip_prefix(CONTEXT_PREFIX) {
                    self.use_context(name, cx.host.waker());
                } else if let Some(name) = id.strip_prefix(NAMESPACE_PREFIX) {
                    self.use_namespace(name, cx.host.waker());
                } else {
                    return false;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::json;
    use boo_plugin::{RecordingHost, TerminalContext, Theme};

    #[test]
    fn manifest_matches_swift() {
        let m = KubePlugin::default().manifest();
        assert_eq!((m.id, m.name, m.icon), ("kube", "Kubernetes", "helm"));
    }

    #[test]
    fn expanded_defaults_and_stored() {
        let defaults = expanded_from(None);
        assert_eq!(defaults.len(), 3);
        assert!(defaults.contains(&KubeKind::Services));
        let stored = expanded_from(Some(&json!(["jobs", "bogus"])));
        assert_eq!(stored, HashSet::from([KubeKind::Jobs]));
    }

    #[test]
    fn status_shows_context_and_namespace() {
        let state = ConfigState {
            info: Some(model::KubeConfigInfo { current: Some("prod".into()), ..Default::default() }),
            ..Default::default()
        };
        assert_eq!(status_text(&state).as_deref(), Some(format!("{} prod/default", Icon::Ship).as_str()));
        assert_eq!(status_text(&ConfigState::default()), None);
    }

    #[test]
    fn status_menu_checks_current_and_guards() {
        let info = model::KubeConfigInfo {
            current: Some("prod".into()),
            contexts: vec!["dev".into(), "prod".into()],
            ..Default::default()
        };
        let mut state = ConfigState { info: Some(info), ..Default::default() };
        let item = status_item(&state, &[]).unwrap();
        assert_eq!(item.tone, Tone::Normal);
        assert!(item.menu.contains(&MenuItem::checked("prod", "kube.context.prod", true)));
        assert!(item.menu.contains(&MenuItem::checked("dev", "kube.context.dev", false)));
        assert!(item.menu.contains(&MenuItem::checked("default", "kube.namespace.default", true)));
        let item = status_item(&state, &["default".into(), "web".into()]).unwrap();
        assert!(item.menu.contains(&MenuItem::checked("web", "kube.namespace.web", false)));
        state.guarded = true;
        assert_eq!(status_item(&state, &[]).unwrap().tone, Tone::Error);
        assert!(status_item(&ConfigState::default(), &[]).is_none());
    }

    #[test]
    fn confirmed_actions_run_only_on_yes() {
        let mut plugin = KubePlugin::default();
        let terminal = TerminalContext::local("/");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.confirm(cx.host, "Delete pod p?".into(), "", "Delete", args(&["delete", "pod", "p"]));
        assert_eq!(plugin.confirming.as_deref(), Some(&args(&["delete", "pod", "p"])[..]));
        assert!(plugin.run_command(CONFIRMED, &mut cx));
        assert_eq!(plugin.confirming, None);
    }

    #[test]
    fn scale_answers_become_kubectl_args() {
        assert_eq!(scale_args("kube.scale:deployment/web:3"), Some(args(&["scale", "deployment/web", "--replicas=3"])));
        assert_eq!(scale_args("kube.scale:deployment/web:x"), None);
        assert_eq!(scale_args("kube.refresh"), None);
    }

    #[test]
    fn switch_command_opens_panel() {
        let mut plugin = KubePlugin::default();
        let terminal = TerminalContext::local("/");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(plugin.run_command(SWITCH, &mut cx));
        assert!(!plugin.run_command("other", &mut cx));
        assert!(plugin.status(&mut cx).is_empty());
        assert_eq!(host.calls, vec!["show_sidebar_panel kube"]);
    }

    #[test]
    fn set_expanded_persists_in_kind_order() {
        let mut plugin = KubePlugin::default();
        let terminal = TerminalContext::local("/");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.set_expanded(KubeKind::Jobs, true, &mut cx);
        plugin.set_expanded(KubeKind::Pods, false, &mut cx);
        assert_eq!(cx.setting(EXPANDED_KEY), Some(json!(["deployments", "jobs", "services"])));
    }
}
