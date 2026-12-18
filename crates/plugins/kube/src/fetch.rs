//! Fetch layer: finds kubectl, runs it with a timeout (always on a poll
//! thread), and reads the kubeconfig only when its files changed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use boo_plugin::process;

use crate::model::{parse_namespaces, KubeConfigInfo, KubeKind, Resources};

pub const CONFIG_TIMEOUT: Duration = Duration::from_secs(10);
pub const LIST_TIMEOUT: Duration = Duration::from_secs(20);
pub const NAMESPACES_TIMEOUT: Duration = Duration::from_secs(15);
pub const ACTION_TIMEOUT: Duration = Duration::from_secs(60);

fn home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}

/// The usual install dirs of kubectl and its credential plugins
/// (gke-gcloud-auth-plugin, aws, kubelogin): a GUI app's PATH lacks them.
pub fn extra_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].iter().map(PathBuf::from).collect();
    for rel in [".local/bin", "google-cloud-sdk/bin", ".krew/bin", ".rd/bin", ".nix-profile/bin"] {
        dirs.push(home.join(rel));
    }
    dirs.push("/opt/homebrew/share/google-cloud-sdk/bin".into());
    dirs.push("/Applications/Docker.app/Contents/Resources/bin".into());
    dirs.push("/run/current-system/sw/bin".into());
    dirs.push(home.join(".local/share/mise/shims"));
    dirs.push(home.join(".asdf/shims"));
    dirs
}

/// `PATH` plus [`extra_dirs`], deduplicated.
pub fn search_path() -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    for dir in extra_dirs(&home()) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

pub fn find_kubectl() -> Option<PathBuf> {
    let name = if cfg!(windows) { "kubectl.exe" } else { "kubectl" };
    std::env::split_paths(&search_path()).map(|d| d.join(name)).find(|p| p.is_file())
}

/// The kubeconfig files: `KUBECONFIG`, else `~/.kube/config`.
pub fn kubeconfig_paths() -> Vec<PathBuf> {
    match std::env::var_os("KUBECONFIG").filter(|v| !v.is_empty()) {
        Some(value) => std::env::split_paths(&value).collect(),
        None => vec![home().join(".kube").join("config")],
    }
}

fn stamp() -> Vec<Option<SystemTime>> {
    kubeconfig_paths().iter().map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()).collect()
}

/// The last non-blank line of `text`.
pub fn last_line(text: &str) -> Option<&str> {
    text.lines().rev().map(str::trim).find(|l| !l.is_empty())
}

/// Runs kubectl with the widened PATH; `Ok(stdout)` on exit 0, else the
/// last line of stderr.
pub fn kubectl(path: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let program = path.to_string_lossy();
    // A wider PATH, so kubectl finds its credential plugins.
    let env_path = search_path().to_string_lossy().into_owned();
    let output = process::run_env(&program, args, None, &[("PATH", &env_path)], timeout)?;
    if output.success() {
        Ok(output.stdout)
    } else {
        Err(last_line(&output.stderr).map_or_else(|| format!("kubectl exited with {:?}", output.status), String::from))
    }
}

/// What the panel knows about kubectl and the kubeconfig.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigState {
    pub kubectl: Option<PathBuf>,
    pub info: Option<KubeConfigInfo>,
    pub error: Option<String>,
    /// A rule switches profile for the current context.
    pub guarded: bool,
}

impl ConfigState {
    pub fn context(&self) -> Option<&str> {
        self.info.as_ref().and_then(|i| i.current.as_deref())
    }

    pub fn namespace(&self) -> &str {
        self.info.as_ref().map_or("default", KubeConfigInfo::namespace)
    }
}

/// The last config read and the kubeconfig mtimes it was read at.
pub type ConfigCache = Arc<Mutex<Option<(Vec<Option<SystemTime>>, ConfigState)>>>;

/// Reads the config again only when a kubeconfig file changed (or the
/// cache was cleared).
pub fn load_config(cache: &ConfigCache) -> ConfigState {
    let mut state = kubeconfig(cache);
    // Rules change apart from the kubeconfig: read them every time.
    state.guarded = state.context().is_some_and(|ctx| {
        let rules = std::fs::read_to_string(home().join(".boo/rules.json")).ok();
        rules.is_some_and(|r| crate::model::is_guarded(&r, ctx))
    });
    state
}

fn kubeconfig(cache: &ConfigCache) -> ConfigState {
    let now = stamp();
    if let Some((at, state)) = cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *at == now {
            return state.clone();
        }
    }
    let state = match find_kubectl() {
        None => ConfigState { error: Some("kubectl not found".into()), ..Default::default() },
        Some(path) => match kubectl(&path, &["config", "view", "-o", "json"], CONFIG_TIMEOUT) {
            Ok(json) => {
                let info = KubeConfigInfo::parse(&json);
                let error = match &info {
                    Some(i) if i.current.is_none() => Some("No current context in kubeconfig".into()),
                    Some(_) => None,
                    None => Some("Cannot read kubeconfig".into()),
                };
                ConfigState { kubectl: Some(path), info, error, guarded: false }
            }
            Err(e) => ConfigState { kubectl: Some(path), info: None, error: Some(e), guarded: false },
        },
    };
    *cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, state.clone()));
    state
}

pub fn namespaces(kubectl_path: &Path, context: &str) -> Vec<String> {
    let args = ["--context", context, "get", "namespaces", "-o", "jsonpath={.items[*].metadata.name}"];
    kubectl(kubectl_path, &args, NAMESPACES_TIMEOUT).map(|out| parse_namespaces(&out)).unwrap_or_default()
}

pub fn list(kubectl_path: &Path, context: &str, namespace: &str, kind: KubeKind) -> Result<Resources, String> {
    let args = ["--context", context, "-n", namespace, "get", kind.raw(), "-o", "json"];
    let json = kubectl(kubectl_path, &args, LIST_TIMEOUT)?;
    Resources::parse(kind, &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_dirs_include_home_tools() {
        let dirs = extra_dirs(Path::new("/h"));
        assert!(dirs.contains(&PathBuf::from("/opt/homebrew/bin")));
        assert!(dirs.contains(&PathBuf::from("/h/.krew/bin")));
    }

    #[test]
    fn last_line_skips_blanks() {
        assert_eq!(last_line("a\nerror: b\n\n"), Some("error: b"));
        assert_eq!(last_line(" \n"), None);
    }

    #[test]
    fn cached_config_is_reused() {
        let cache: ConfigCache = Arc::new(Mutex::new(None));
        let fake = ConfigState { error: Some("cached".into()), ..Default::default() };
        *cache.lock().unwrap() = Some((stamp(), fake.clone()));
        assert_eq!(load_config(&cache), fake);
    }
}
