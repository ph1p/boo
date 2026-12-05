//! Pure model: kubeconfig and resource parsers over `kubectl -o json`,
//! health rules and kubectl command lines. No I/O.

use std::cmp::Ordering;

use boo_core::rules::{glob_matches, RuleConsequence, RuleSet};
use boo_plugin::host::shell_quote;
use boo_plugin::serde_json::Value;

/// What `kubectl config view -o json` says about contexts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KubeConfigInfo {
    pub current: Option<String>,
    /// Context names, naturally sorted.
    pub contexts: Vec<String>,
    /// The namespace of the current context, when set.
    pub context_namespace: Option<String>,
}

impl KubeConfigInfo {
    pub fn parse(json: &str) -> Option<Self> {
        let root: Value = boo_plugin::serde_json::from_str(json).ok()?;
        let current = root.get("current-context").and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from);
        let entries = root.get("contexts").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut contexts: Vec<String> =
            entries.iter().filter_map(|c| c.get("name").and_then(Value::as_str)).map(String::from).collect();
        contexts.sort_by(|a, b| natural_cmp(a, b));
        let context_namespace = current.as_ref().and_then(|cur| {
            entries
                .iter()
                .find(|c| c.get("name").and_then(Value::as_str) == Some(cur))
                .and_then(|c| c.pointer("/context/namespace"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from)
        });
        Some(Self { current, contexts, context_namespace })
    }

    /// The namespace kubectl uses: the context's, else `default`.
    pub fn namespace(&self) -> &str {
        self.context_namespace.as_deref().unwrap_or("default")
    }
}

/// Case-insensitive compare where digit runs compare by value (`node2` <
/// `node10`), like Finder's `localizedStandardCompare`.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (m, n) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let order = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(c), Some(d)) => {
                let order = c.to_lowercase().cmp(d.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// The parsed lines of `kubectl get namespaces -o jsonpath={.items[*].metadata.name}`.
pub fn parse_namespaces(output: &str) -> Vec<String> {
    let mut names: Vec<String> = output.split_whitespace().map(String::from).collect();
    names.sort();
    names
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KubeKind {
    Pods,
    Deployments,
    StatefulSets,
    DaemonSets,
    Jobs,
    CronJobs,
    Services,
    Ingresses,
}

impl KubeKind {
    pub const ALL: [KubeKind; 8] = [
        Self::Pods,
        Self::Deployments,
        Self::StatefulSets,
        Self::DaemonSets,
        Self::Jobs,
        Self::CronJobs,
        Self::Services,
        Self::Ingresses,
    ];

    /// Sections open until the user collapses them.
    pub const EXPANDED_BY_DEFAULT: [KubeKind; 3] = [Self::Pods, Self::Deployments, Self::Services];

    /// Swift's raw value: the `kubectl get` resource name and the stored key.
    pub fn raw(self) -> &'static str {
        match self {
            Self::Pods => "pods",
            Self::Deployments => "deployments",
            Self::StatefulSets => "statefulsets",
            Self::DaemonSets => "daemonsets",
            Self::Jobs => "jobs",
            Self::CronJobs => "cronjobs",
            Self::Services => "services",
            Self::Ingresses => "ingresses",
        }
    }

    pub fn from_raw(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.raw() == raw)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Pods => "Pods",
            Self::Deployments => "Deployments",
            Self::StatefulSets => "StatefulSets",
            Self::DaemonSets => "DaemonSets",
            Self::Jobs => "Jobs",
            Self::CronJobs => "CronJobs",
            Self::Services => "Services",
            Self::Ingresses => "Ingresses",
        }
    }

    /// kubectl resource prefix for `kind/name` targets.
    pub fn resource(self) -> &'static str {
        match self {
            Self::Pods => "pod",
            Self::Deployments => "deployment",
            Self::StatefulSets => "statefulset",
            Self::DaemonSets => "daemonset",
            Self::Jobs => "job",
            Self::CronJobs => "cronjob",
            Self::Services => "svc",
            Self::Ingresses => "ingress",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Ok,
    Pending,
    Failing,
    Done,
}

fn str_at<'a>(v: &'a Value, pointer: &str) -> Option<&'a str> {
    v.pointer(pointer).and_then(Value::as_str)
}

fn int_at(v: &Value, pointer: &str) -> Option<i64> {
    v.pointer(pointer).and_then(Value::as_i64)
}

fn array_at<'a>(v: &'a Value, pointer: &str) -> &'a [Value] {
    v.pointer(pointer).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn name_of(v: &Value) -> Option<String> {
    str_at(v, "/metadata/name").map(String::from)
}

fn created_of(v: &Value) -> Option<String> {
    str_at(v, "/metadata/creationTimestamp").map(String::from)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KubePod {
    pub name: String,
    pub phase: String,
    /// CrashLoopBackOff, ImagePullBackOff, Init:…, Terminating.
    pub reason: Option<String>,
    pub ready: usize,
    pub total: usize,
    pub restarts: i64,
    pub containers: Vec<String>,
    pub ports: Vec<i64>,
    /// RFC 3339 creation time.
    pub created: Option<String>,
}

/// A waiting reason, or a failed termination's reason.
fn stuck_reason(status: &Value) -> Option<String> {
    if let Some(reason) = str_at(status, "/state/waiting/reason") {
        return Some(reason.to_string());
    }
    let code = int_at(status, "/state/terminated/exitCode").unwrap_or(0);
    str_at(status, "/state/terminated/reason").filter(|_| code != 0).map(String::from)
}

impl KubePod {
    pub fn parse(v: &Value) -> Option<Self> {
        let name = name_of(v)?;
        let statuses = array_at(v, "/status/containerStatuses");
        let reason = if v.pointer("/metadata/deletionTimestamp").is_some_and(|d| !d.is_null()) {
            Some("Terminating".to_string())
        } else if let Some(init) = array_at(v, "/status/initContainerStatuses").iter().find_map(stuck_reason) {
            Some(format!("Init:{init}"))
        } else if let Some(reason) = statuses.iter().find_map(stuck_reason) {
            Some(reason)
        } else {
            str_at(v, "/status/reason").map(String::from)
        };
        let containers = array_at(v, "/spec/containers");
        Some(Self {
            name,
            phase: str_at(v, "/status/phase").unwrap_or("Unknown").to_string(),
            reason,
            ready: statuses.iter().filter(|s| s.get("ready").and_then(Value::as_bool) == Some(true)).count(),
            total: containers.len(),
            restarts: statuses.iter().filter_map(|s| s.get("restartCount").and_then(Value::as_i64)).sum(),
            containers: containers
                .iter()
                .filter_map(|c| c.get("name").and_then(Value::as_str))
                .map(String::from)
                .collect(),
            ports: containers
                .iter()
                .flat_map(|c| array_at(c, "/ports"))
                .filter_map(|p| p.get("containerPort").and_then(Value::as_i64))
                .collect(),
            created: created_of(v),
        })
    }

    pub fn status(&self) -> &str {
        self.reason.as_deref().unwrap_or(&self.phase)
    }

    pub fn health(&self) -> Health {
        if let Some(reason) = &self.reason {
            let pending = reason == "Terminating"
                || reason.starts_with("Init:")
                || reason == "ContainerCreating"
                || reason == "PodInitializing";
            return if pending { Health::Pending } else { Health::Failing };
        }
        match self.phase.as_str() {
            "Running" if self.ready == self.total => Health::Ok,
            "Running" | "Pending" => Health::Pending,
            "Succeeded" => Health::Done,
            _ => Health::Failing,
        }
    }
}

/// A deployment, statefulset or daemonset.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KubeWorkload {
    pub name: String,
    pub replicas: i64,
    pub ready: i64,
    pub updated: i64,
    pub created: Option<String>,
}

impl KubeWorkload {
    pub fn parse(v: &Value) -> Option<Self> {
        let name = name_of(v)?;
        let (replicas, ready, updated) = match int_at(v, "/status/desiredNumberScheduled") {
            Some(desired) => (
                desired,
                int_at(v, "/status/numberReady").unwrap_or(0),
                int_at(v, "/status/updatedNumberScheduled").unwrap_or(0),
            ),
            None => (
                int_at(v, "/spec/replicas").unwrap_or(1),
                int_at(v, "/status/readyReplicas").unwrap_or(0),
                int_at(v, "/status/updatedReplicas").unwrap_or(0),
            ),
        };
        Some(Self { name, replicas, ready, updated, created: created_of(v) })
    }

    pub fn healthy(&self) -> bool {
        self.ready >= self.replicas
    }

    pub fn rolling(&self) -> bool {
        self.updated < self.replicas
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KubeJob {
    pub name: String,
    pub completions: i64,
    pub succeeded: i64,
    pub active: i64,
    pub failed: i64,
    pub created: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobHealth {
    Running,
    Complete,
    Failed,
}

impl KubeJob {
    pub fn parse(v: &Value) -> Option<Self> {
        let name = name_of(v)?;
        let failed_condition = array_at(v, "/status/conditions").iter().any(|c| {
            c.get("type").and_then(Value::as_str) == Some("Failed")
                && c.get("status").and_then(Value::as_str) == Some("True")
        });
        Some(Self {
            name,
            completions: int_at(v, "/spec/completions").unwrap_or(1),
            succeeded: int_at(v, "/status/succeeded").unwrap_or(0),
            active: int_at(v, "/status/active").unwrap_or(0),
            failed: int_at(v, "/status/failed").unwrap_or(0).max(i64::from(failed_condition)),
            created: created_of(v),
        })
    }

    pub fn health(&self) -> JobHealth {
        if self.succeeded >= self.completions {
            JobHealth::Complete
        } else if self.active == 0 && self.failed > 0 {
            JobHealth::Failed
        } else {
            JobHealth::Running
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KubeCronJob {
    pub name: String,
    pub schedule: String,
    pub suspended: bool,
    pub active: usize,
    pub last_schedule: Option<String>,
    pub created: Option<String>,
}

impl KubeCronJob {
    pub fn parse(v: &Value) -> Option<Self> {
        Some(Self {
            name: name_of(v)?,
            schedule: str_at(v, "/spec/schedule").unwrap_or("").to_string(),
            suspended: v.pointer("/spec/suspend").and_then(Value::as_bool).unwrap_or(false),
            active: array_at(v, "/status/active").len(),
            last_schedule: str_at(v, "/status/lastScheduleTime").map(String::from),
            created: created_of(v),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KubeIngress {
    pub name: String,
    pub hosts: Vec<String>,
    pub tls: bool,
    pub created: Option<String>,
}

impl KubeIngress {
    pub fn parse(v: &Value) -> Option<Self> {
        let mut hosts: Vec<String> = Vec::new();
        for rule in array_at(v, "/spec/rules") {
            if let Some(host) = rule.get("host").and_then(Value::as_str).filter(|h| !h.is_empty()) {
                if !hosts.iter().any(|h| h == host) {
                    hosts.push(host.to_string());
                }
            }
        }
        Some(Self { name: name_of(v)?, hosts, tls: !array_at(v, "/spec/tls").is_empty(), created: created_of(v) })
    }

    /// `https://host` (or http without TLS); `None` for a wildcard host.
    pub fn url(&self, host: &str) -> Option<String> {
        if host.contains('*') {
            return None;
        }
        Some(format!("{}://{host}", if self.tls { "https" } else { "http" }))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SvcPort {
    pub port: i64,
    pub protocol: String,
    pub node_port: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KubeSvc {
    pub name: String,
    pub kind: String,
    pub cluster_ip: Option<String>,
    pub ports: Vec<SvcPort>,
    pub created: Option<String>,
}

impl KubeSvc {
    pub fn parse(v: &Value) -> Option<Self> {
        Some(Self {
            name: name_of(v)?,
            kind: str_at(v, "/spec/type").unwrap_or("ClusterIP").to_string(),
            cluster_ip: str_at(v, "/spec/clusterIP").filter(|ip| !ip.is_empty() && *ip != "None").map(String::from),
            ports: array_at(v, "/spec/ports")
                .iter()
                .filter_map(|p| {
                    Some(SvcPort {
                        port: p.get("port").and_then(Value::as_i64)?,
                        protocol: p.get("protocol").and_then(Value::as_str).unwrap_or("TCP").to_string(),
                        node_port: p.get("nodePort").and_then(Value::as_i64),
                    })
                })
                .collect(),
            created: created_of(v),
        })
    }

    /// `80:30080,53/UDP`.
    pub fn ports_label(&self) -> String {
        self.ports
            .iter()
            .map(|p| {
                let mut s = p.port.to_string();
                if let Some(node) = p.node_port {
                    s.push_str(&format!(":{node}"));
                }
                if p.protocol != "TCP" {
                    s.push_str(&format!("/{}", p.protocol));
                }
                s
            })
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// One kind's list, as `kubectl get <kind> -o json` returned it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resources {
    Pods(Vec<KubePod>),
    Workloads(Vec<KubeWorkload>),
    Jobs(Vec<KubeJob>),
    CronJobs(Vec<KubeCronJob>),
    Services(Vec<KubeSvc>),
    Ingresses(Vec<KubeIngress>),
}

impl Resources {
    /// Parses a `List` for `kind`, items sorted by name.
    pub fn parse(kind: KubeKind, json: &str) -> Result<Self, String> {
        let root: Value = boo_plugin::serde_json::from_str(json).map_err(|e| format!("bad kubectl output: {e}"))?;
        let items = array_at(&root, "/items");
        fn sorted<T>(mut list: Vec<T>, name: impl Fn(&T) -> &str) -> Vec<T> {
            list.sort_by(|a, b| natural_cmp(name(a), name(b)));
            list
        }
        Ok(match kind {
            KubeKind::Pods => Self::Pods(sorted(items.iter().filter_map(KubePod::parse).collect(), |p| &p.name)),
            KubeKind::Deployments | KubeKind::StatefulSets | KubeKind::DaemonSets => {
                Self::Workloads(sorted(items.iter().filter_map(KubeWorkload::parse).collect(), |w| &w.name))
            }
            KubeKind::Jobs => Self::Jobs(sorted(items.iter().filter_map(KubeJob::parse).collect(), |j| &j.name)),
            KubeKind::CronJobs => {
                Self::CronJobs(sorted(items.iter().filter_map(KubeCronJob::parse).collect(), |c| &c.name))
            }
            KubeKind::Services => {
                Self::Services(sorted(items.iter().filter_map(KubeSvc::parse).collect(), |s| &s.name))
            }
            KubeKind::Ingresses => {
                Self::Ingresses(sorted(items.iter().filter_map(KubeIngress::parse).collect(), |i| &i.name))
            }
        })
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Pods(v) => v.len(),
            Self::Workloads(v) => v.len(),
            Self::Jobs(v) => v.len(),
            Self::CronJobs(v) => v.len(),
            Self::Services(v) => v.len(),
            Self::Ingresses(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many items are not healthy.
    pub fn unhealthy(&self) -> usize {
        match self {
            Self::Pods(v) => v.iter().filter(|p| matches!(p.health(), Health::Pending | Health::Failing)).count(),
            Self::Workloads(v) => v.iter().filter(|w| !w.healthy()).count(),
            Self::Jobs(v) => v.iter().filter(|j| j.health() == JobHealth::Failed).count(),
            _ => 0,
        }
    }
}

/// Whether an item matches the filter: pods by name and status, services
/// by name and type, ingresses by name and hosts, the rest by name.
pub fn filter_matches(query: &str, name: &str, extra: &[&str]) -> bool {
    let q = query.trim().to_lowercase();
    q.is_empty() || name.to_lowercase().contains(&q) || extra.iter().any(|e| e.to_lowercase().contains(&q))
}

/// Seconds since the Unix epoch of an RFC 3339 UTC time
/// (`2024-05-01T12:00:00Z`); `None` when it does not parse.
pub fn parse_timestamp(text: &str) -> Option<u64> {
    let text = text.trim();
    let (date, time) = text.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let time = time.trim_end_matches('Z');
    let (time, offset) = match time.rfind(['+', '-']) {
        Some(i) => {
            let (h, mm) = time[i + 1..].split_once(':')?;
            let sign = if &time[i..=i] == "-" { -1 } else { 1 };
            (&time[..i], sign * (h.parse::<i64>().ok()? * 3600 + mm.parse::<i64>().ok()? * 60))
        }
        None => (time, 0),
    };
    let mut t = time.split(':');
    let (hh, mi) = (t.next()?.parse::<i64>().ok()?, t.next()?.parse::<i64>().ok()?);
    let ss = t.next()?.split('.').next()?.parse::<i64>().ok()?;
    // Days from civil (Howard Hinnant).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hh * 3600 + mi * 60 + ss - offset).ok()
}

/// `now`, `5m`, `3h`, `2d`, `4w`, `1y` for an age in seconds.
pub fn compact_age(seconds: u64) -> String {
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        86_400..1_209_600 => format!("{}d", seconds / 86_400),
        1_209_600..31_536_000 => format!("{}w", seconds / 604_800),
        _ => format!("{}y", seconds / 31_536_000),
    }
}

/// kubectl command lines for a terminal tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KubeCommand {
    pub context: Option<String>,
    pub namespace: Option<String>,
}

impl KubeCommand {
    pub fn new(context: Option<&str>, namespace: Option<&str>) -> Self {
        Self { context: context.map(String::from), namespace: namespace.map(String::from) }
    }

    pub fn base(&self) -> String {
        let mut parts = vec!["kubectl".to_string()];
        if let Some(context) = &self.context {
            parts.extend(["--context".into(), shell_quote(context)]);
        }
        if let Some(namespace) = &self.namespace {
            parts.extend(["-n".into(), shell_quote(namespace)]);
        }
        parts.join(" ")
    }

    pub fn exec(&self, pod: &str, container: Option<&str>) -> String {
        format!(
            "{} exec -it {}{} -- sh -c 'command -v bash >/dev/null && exec bash || exec sh'",
            self.base(),
            shell_quote(pod),
            container.map(|c| format!(" -c {}", shell_quote(c))).unwrap_or_default()
        )
    }

    pub fn logs(&self, target: &str, container: Option<&str>, previous: bool) -> String {
        let multi_pod = ["deployment/", "statefulset/", "daemonset/", "job/"].iter().any(|p| target.starts_with(p));
        let tail = match container {
            Some(c) => format!(" -c {}", shell_quote(c)),
            None if multi_pod => " --all-containers --prefix".into(),
            None => String::new(),
        };
        format!(
            "{} logs {}{}{tail}",
            self.base(),
            if previous { "--previous --tail 500 " } else { "-f --tail 200 " },
            shell_quote(target)
        )
    }

    pub fn port_forward(&self, target: &str, port: i64, local: i64) -> String {
        format!("{} port-forward {} {local}:{port}", self.base(), shell_quote(target))
    }

    pub fn yaml(&self, target: &str) -> String {
        format!("{} get {} -o yaml", self.base(), shell_quote(target))
    }

    pub fn edit(&self, target: &str) -> String {
        format!("{} edit {}", self.base(), shell_quote(target))
    }

    pub fn describe(&self, target: &str) -> String {
        format!("{} describe {}", self.base(), shell_quote(target))
    }

    pub fn events(&self) -> String {
        format!("{} get events --sort-by=.lastTimestamp -w", self.base())
    }
}

/// The local port matches the remote one unless that needs root.
pub fn local_port(remote: i64) -> i64 {
    if remote < 1024 {
        8000 + remote
    } else {
        remote
    }
}

/// [`local_port`] when free, else the next free port within 100 above it.
pub fn free_local_port(remote: i64, is_free: impl Fn(i64) -> bool) -> i64 {
    let preferred = local_port(remote);
    (preferred..(preferred + 100).min(65_536)).find(|p| is_free(*p)).unwrap_or(preferred)
}

/// The name of a job run by hand from `cron_job`: `<name>-manual-<ts>`,
/// the prefix cut so the whole fits the 63-character limit.
pub fn manual_job_name(cron_job: &str, unix: u64) -> String {
    let suffix = format!("-manual-{unix}");
    let keep = 63usize.saturating_sub(suffix.len());
    let prefix: String = cron_job.chars().take(keep).collect();
    format!("{}{suffix}", prefix.trim_end_matches('-'))
}

/// Whether an enabled rule in `rules_json` (`~/.boo/rules.json`) switches to a
/// profile for `context` (a red prod theme, say): Swift's `isGuardedContext`.
pub fn is_guarded(rules_json: &str, context: &str) -> bool {
    let Ok((rules, _)) = RuleSet::parse(rules_json) else { return false };
    rules.rules.iter().any(|rule| {
        rule.enabled
            && matches!(rule.then, RuleConsequence::Profile(_))
            && rule.when.kube_context.as_deref().is_some_and(|p| glob_matches(p, context, false))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::json;

    #[test]
    fn guarded_contexts_follow_profile_rules() {
        let rules = r#"[
            {"when": {"kubeContext": "prod-*"}, "then": {"profile": "Red"}},
            {"when": {"kubeContext": "stage"}, "then": {"profile": "Amber"}, "enabled": false}
        ]"#;
        assert!(is_guarded(rules, "prod-eu"));
        assert!(!is_guarded(rules, "stage"));
        assert!(!is_guarded(rules, "dev"));
        assert!(!is_guarded("not json", "prod-eu"));
    }

    #[test]
    fn config_info() {
        let info = KubeConfigInfo::parse(
            r#"{"current-context":"b","contexts":[{"name":"node10"},{"name":"b","context":{"namespace":"web"}},{"name":"node2"}]}"#,
        )
        .unwrap();
        assert_eq!(info.current.as_deref(), Some("b"));
        assert_eq!(info.contexts, vec!["b", "node2", "node10"]);
        assert_eq!(info.namespace(), "web");
        let empty = KubeConfigInfo::parse(r#"{"current-context":"","contexts":[]}"#).unwrap();
        assert_eq!(empty.current, None);
        assert_eq!(empty.namespace(), "default");
        assert_eq!(KubeConfigInfo::parse("nope"), None);
    }

    #[test]
    fn natural_order() {
        assert_eq!(natural_cmp("a2", "a10"), Ordering::Less);
        assert_eq!(natural_cmp("B", "a"), Ordering::Greater);
        assert_eq!(parse_namespaces("kube-system default  app\n"), vec!["app", "default", "kube-system"]);
    }

    #[test]
    fn pod_parsing_and_health() {
        let pod = KubePod::parse(&json!({
            "metadata": {"name": "web-1", "creationTimestamp": "2024-01-01T00:00:00Z"},
            "spec": {"containers": [{"name": "app", "ports": [{"containerPort": 8080}]}, {"name": "side"}]},
            "status": {"phase": "Running", "containerStatuses": [
                {"ready": true, "restartCount": 2, "state": {"running": {}}},
                {"ready": false, "restartCount": 1, "state": {"waiting": {"reason": "CrashLoopBackOff"}}}
            ]}
        }))
        .unwrap();
        assert_eq!(pod.ready, 1);
        assert_eq!(pod.total, 2);
        assert_eq!(pod.restarts, 3);
        assert_eq!(pod.containers, vec!["app", "side"]);
        assert_eq!(pod.ports, vec![8080]);
        assert_eq!(pod.status(), "CrashLoopBackOff");
        assert_eq!(pod.health(), Health::Failing);

        let init = KubePod::parse(&json!({
            "metadata": {"name": "x"}, "spec": {"containers": [{"name": "a"}]},
            "status": {"phase": "Pending", "initContainerStatuses": [{"state": {"waiting": {"reason": "PodInitializing"}}}]}
        }))
        .unwrap();
        assert_eq!(init.status(), "Init:PodInitializing");
        assert_eq!(init.health(), Health::Pending);

        let gone = KubePod::parse(&json!({"metadata": {"name": "x", "deletionTimestamp": "t"}})).unwrap();
        assert_eq!(gone.status(), "Terminating");
        assert_eq!(gone.health(), Health::Pending);

        let ok = KubePod::parse(&json!({
            "metadata": {"name": "x"}, "spec": {"containers": [{"name": "a"}]},
            "status": {"phase": "Running", "containerStatuses": [{"ready": true, "state": {"terminated": {"reason": "Completed", "exitCode": 0}}}]}
        }))
        .unwrap();
        assert_eq!(ok.reason, None);
        assert_eq!(ok.health(), Health::Ok);
        let done = KubePod { phase: "Succeeded".into(), ..Default::default() };
        assert_eq!(done.health(), Health::Done);
        assert_eq!(KubePod { phase: "Unknown".into(), ..Default::default() }.health(), Health::Failing);
        assert_eq!(KubePod::parse(&json!({})), None);
    }

    #[test]
    fn workloads() {
        let deploy = KubeWorkload::parse(&json!({
            "metadata": {"name": "d"}, "spec": {"replicas": 3}, "status": {"readyReplicas": 2, "updatedReplicas": 1}
        }))
        .unwrap();
        assert_eq!((deploy.replicas, deploy.ready, deploy.updated), (3, 2, 1));
        assert!(!deploy.healthy());
        assert!(deploy.rolling());
        let ds = KubeWorkload::parse(&json!({
            "metadata": {"name": "ds"}, "status": {"desiredNumberScheduled": 2, "numberReady": 2, "updatedNumberScheduled": 2}
        }))
        .unwrap();
        assert!(ds.healthy());
        let bare = KubeWorkload::parse(&json!({"metadata": {"name": "s"}})).unwrap();
        assert_eq!(bare.replicas, 1);
    }

    #[test]
    fn jobs_and_cronjobs() {
        let failed = KubeJob::parse(&json!({
            "metadata": {"name": "j"},
            "status": {"conditions": [{"type": "Failed", "status": "True"}]}
        }))
        .unwrap();
        assert_eq!(failed.completions, 1);
        assert_eq!(failed.failed, 1);
        assert_eq!(failed.health(), JobHealth::Failed);
        let done = KubeJob::parse(&json!({"metadata": {"name": "j"}, "status": {"succeeded": 1}})).unwrap();
        assert_eq!(done.health(), JobHealth::Complete);
        let running =
            KubeJob::parse(&json!({"metadata": {"name": "j"}, "status": {"active": 1, "failed": 2}})).unwrap();
        assert_eq!(running.health(), JobHealth::Running);

        let cron = KubeCronJob::parse(&json!({
            "metadata": {"name": "c"}, "spec": {"schedule": "*/5 * * * *", "suspend": true},
            "status": {"active": [{}, {}]}
        }))
        .unwrap();
        assert_eq!(cron.schedule, "*/5 * * * *");
        assert!(cron.suspended);
        assert_eq!(cron.active, 2);
    }

    #[test]
    fn ingress_and_service() {
        let ing = KubeIngress::parse(&json!({
            "metadata": {"name": "i"},
            "spec": {"tls": [{}], "rules": [{"host": "a.io"}, {"host": "a.io"}, {"host": "*.b.io"}, {}]}
        }))
        .unwrap();
        assert_eq!(ing.hosts, vec!["a.io", "*.b.io"]);
        assert_eq!(ing.url("a.io").as_deref(), Some("https://a.io"));
        assert_eq!(ing.url("*.b.io"), None);

        let svc = KubeSvc::parse(&json!({
            "metadata": {"name": "s"},
            "spec": {"type": "NodePort", "clusterIP": "None", "ports": [{"port": 80, "nodePort": 30080}, {"port": 53, "protocol": "UDP"}]}
        }))
        .unwrap();
        assert_eq!(svc.cluster_ip, None);
        assert_eq!(svc.ports_label(), "80:30080,53/UDP");
        let plain = KubeSvc::parse(&json!({"metadata": {"name": "s"}, "spec": {"clusterIP": "10.0.0.1"}})).unwrap();
        assert_eq!(plain.kind, "ClusterIP");
        assert_eq!(plain.cluster_ip.as_deref(), Some("10.0.0.1"));
    }

    #[test]
    fn list_parsing() {
        let list = r#"{"items":[{"metadata":{"name":"b"},"status":{"phase":"Failed"}},{"metadata":{"name":"a"},"status":{"phase":"Succeeded"}}]}"#;
        let Resources::Pods(pods) = Resources::parse(KubeKind::Pods, list).unwrap() else { panic!() };
        assert_eq!(pods[0].name, "a");
        assert_eq!(Resources::parse(KubeKind::Pods, list).unwrap().unhealthy(), 1);
        assert!(Resources::parse(KubeKind::Pods, "x").is_err());
        assert!(Resources::parse(KubeKind::Ingresses, r#"{"items":[]}"#).unwrap().is_empty());
    }

    #[test]
    fn commands() {
        let k = KubeCommand::new(Some("prod ctx"), Some("web"));
        assert_eq!(k.base(), "kubectl --context 'prod ctx' -n web");
        assert_eq!(
            k.exec("p", Some("c")),
            "kubectl --context 'prod ctx' -n web exec -it p -c c -- sh -c 'command -v bash >/dev/null && exec bash || exec sh'"
        );
        let n = KubeCommand::default();
        assert_eq!(n.logs("pod/p", None, false), "kubectl logs -f --tail 200 pod/p");
        assert_eq!(
            n.logs("deployment/d", None, true),
            "kubectl logs --previous --tail 500 deployment/d --all-containers --prefix"
        );
        assert_eq!(n.logs("deployment/d", Some("c"), false), "kubectl logs -f --tail 200 deployment/d -c c");
        assert_eq!(n.port_forward("svc/s", 80, 8080), "kubectl port-forward svc/s 8080:80");
        assert_eq!(n.yaml("pod/p"), "kubectl get pod/p -o yaml");
        assert_eq!(n.edit("pod/p"), "kubectl edit pod/p");
        assert_eq!(n.describe("pod/p"), "kubectl describe pod/p");
        assert_eq!(n.events(), "kubectl get events --sort-by=.lastTimestamp -w");
    }

    #[test]
    fn ports_and_job_names() {
        assert_eq!(local_port(80), 8080);
        assert_eq!(local_port(5432), 5432);
        assert_eq!(free_local_port(80, |p| p > 8081), 8082);
        assert_eq!(free_local_port(80, |_| false), 8080);
        assert_eq!(manual_job_name("backup", 1700000000), "backup-manual-1700000000");
        let long = format!("{}-x", "a".repeat(44));
        let name = manual_job_name(&long, 1700000000);
        assert!(name.len() <= 63);
        assert_eq!(name, format!("{}-manual-1700000000", "a".repeat(44)));
    }

    #[test]
    fn timestamps_and_age() {
        assert_eq!(parse_timestamp("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_timestamp("2024-01-01T00:00:00Z"), Some(1_704_067_200));
        assert_eq!(parse_timestamp("2024-01-01T01:00:00+01:00"), Some(1_704_067_200));
        assert_eq!(parse_timestamp("garbage"), None);
        assert_eq!(compact_age(7200), "2h");
        assert!(filter_matches("crash", "web", &["CrashLoopBackOff"]));
        assert!(!filter_matches("db", "web", &[]));
    }
}
