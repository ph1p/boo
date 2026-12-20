//! User scripts that react to Boo events.
//!
//! An executable file `~/.boo/hooks/<event>` (or any file in
//! `~/.boo/hooks/<event>.d/`) runs whenever that event is emitted. `any` and
//! `any.d/` match every event. The script gets `{"event": name, "data": {..}}`
//! on stdin (the line a socket subscriber would see) and `BOO_EVENT=<name>`.
//!
//! Scripts run detached: emitting never waits for one. A hook that is still
//! running when its event fires again is skipped, and one that runs longer
//! than [`TIMEOUT`] is killed.

use boo_core::sync::lock;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// A hook is killed after this long.
pub const TIMEOUT: Duration = Duration::from_secs(30);
/// The hooks folder is checked for changes at most this often.
const REFRESH: Duration = Duration::from_secs(2);
/// Name of the catch-all hook.
pub const ANY: &str = "any";

pub struct Hooks {
    dir: PathBuf,
    state: Mutex<State>,
    running: Arc<Mutex<HashSet<PathBuf>>>,
}

struct State {
    files: Vec<String>,
    /// The `*.d` folders in the hooks folder, empty ones included.
    folders: Vec<String>,
    /// When the folder was last checked, and its stamp then.
    checked: Option<(Instant, Stamp)>,
}

/// Modification times of the hooks folder and of each `*.d` folder in it.
/// Adding, removing or renaming a hook changes one of them.
type Stamp = Vec<Option<SystemTime>>;

impl Hooks {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            state: Mutex::new(State { files: Vec::new(), folders: Vec::new(), checked: None }),
            running: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Starts every hook for `event`. `data` is the event's data object.
    pub fn dispatch(&self, event: &str, data: &serde_json::Map<String, Value>) {
        let scripts = self.scripts_for(event);
        if scripts.is_empty() {
            return;
        }
        let payload: Arc<str> = json!({"event": event, "data": data}).to_string().into();
        for script in scripts {
            if !lock(&self.running).insert(script.clone()) {
                continue;
            }
            let job = (script.clone(), event.to_string(), payload.clone(), self.dir.clone());
            let running = self.running.clone();
            let spawned = std::thread::Builder::new().name("boo-hook".into()).spawn(move || {
                let (script, event, payload, dir) = job;
                run_script(&script, &dir, &event, &payload, TIMEOUT);
                lock(&running).remove(&script);
            });
            if spawned.is_err() {
                lock(&self.running).remove(&script);
                eprintln!("boo: could not start a hook");
            }
        }
    }

    fn scripts_for(&self, event: &str) -> Vec<PathBuf> {
        let mut state = lock(&self.state);
        if state.checked.as_ref().is_none_or(|(at, _)| at.elapsed() >= REFRESH) {
            let seen = folder_stamp(&self.dir, &state.folders);
            if state.checked.as_ref().is_none_or(|(_, last)| *last != seen) {
                // Stamp before scanning, so a change during the scan is caught next time.
                let folders = d_folders(&self.dir);
                let stamp = folder_stamp(&self.dir, &folders);
                state.files = scan(&self.dir);
                state.folders = folders;
                state.checked = Some((Instant::now(), stamp));
            } else if let Some((at, _)) = state.checked.as_mut() {
                *at = Instant::now();
            }
        }
        select(&state.files, event).into_iter().map(|name| self.dir.join(name)).collect()
    }
}

/// One stat per watched folder: `dir` and each of its `*.d` `folders`.
fn folder_stamp(dir: &Path, folders: &[String]) -> Stamp {
    let modified = |path: &Path| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    std::iter::once(modified(dir)).chain(folders.iter().map(|d| modified(&dir.join(d)))).collect()
}

/// Names of the `*.d` folders directly in `dir`.
fn d_folders(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".d") && !name.starts_with('.'))
        .collect()
}

/// The hook files to run for `event`, from `files` (paths relative to the
/// hooks folder, `/`-separated): `any`, `any.d/*`, then `<event>`,
/// `<event>.d/*`; each group in name order.
pub fn select(files: &[String], event: &str) -> Vec<String> {
    let mut chosen = Vec::new();
    for name in [ANY, event] {
        let folder = format!("{name}.d/");
        if files.iter().any(|f| f == name) {
            chosen.push(name.to_string());
        }
        let mut inside: Vec<&String> = files.iter().filter(|f| f.starts_with(&folder)).collect();
        inside.sort();
        chosen.extend(inside.into_iter().cloned());
        if event == ANY {
            break;
        }
    }
    chosen
}

/// Every runnable file in the hooks folder: top-level files and files one
/// level down in `*.d` folders. Hidden files and non-executables are left out.
fn scan(dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return files };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            if !name.ends_with(".d") {
                continue;
            }
            let Ok(inner) = std::fs::read_dir(&path) else { continue };
            for file in inner.flatten() {
                let file_name = file.file_name().to_string_lossy().into_owned();
                if !file_name.starts_with('.') && is_runnable(&file.path()) {
                    files.push(format!("{name}/{file_name}"));
                }
            }
        } else if is_runnable(&path) {
            files.push(name);
        }
    }
    files
}

#[cfg(unix)]
fn is_runnable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

#[cfg(not(unix))]
fn is_runnable(path: &Path) -> bool {
    path.is_file()
}

fn run_script(script: &Path, dir: &Path, event: &str, payload: &str, timeout: Duration) {
    let spawned = boo_core::process::command(script)
        .current_dir(dir)
        .env("BOO_EVENT", event)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            eprintln!("boo: hook {} failed to start: {error}", script.display());
            return;
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        let payload = format!("{payload}\n");
        // Its own thread: a script that never reads must not stall the timeout.
        let _ = std::thread::Builder::new().spawn(move || {
            let _ = stdin.write_all(payload.as_bytes());
        });
    }
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) => {}
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            eprintln!("boo: hook {} timed out and was stopped", script.display());
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn selects_any_then_event_files_in_order() {
        let files =
            names(&["theme_changed", "any", "cwd_changed.d/20-b", "cwd_changed.d/10-a", "cwd_changed", "any.d/z"]);
        assert_eq!(
            select(&files, "cwd_changed"),
            ["any", "any.d/z", "cwd_changed", "cwd_changed.d/10-a", "cwd_changed.d/20-b"]
        );
        assert_eq!(select(&files, "theme_changed"), ["any", "any.d/z", "theme_changed"]);
        assert!(select(&files, "cmd_ended").iter().all(|f| f.starts_with("any")));
        assert!(select(&[], "cwd_changed").is_empty());
    }

    #[test]
    fn any_is_not_selected_twice() {
        let files = names(&["any", "any.d/a"]);
        assert_eq!(select(&files, "any"), ["any", "any.d/a"]);
    }

    #[test]
    fn does_not_match_prefixes() {
        let files = names(&["cwd_changed_extra", "cwd_changed.d.bak/x", "cwd_changed.d/ok"]);
        assert_eq!(select(&files, "cwd_changed"), ["cwd_changed.d/ok"]);
    }

    #[cfg(unix)]
    #[test]
    fn scan_skips_hidden_and_non_executable_files() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("boo-hooks-{}", boo_core::Id::new()));
        std::fs::create_dir_all(dir.join("cwd_changed.d")).unwrap();
        let make = |rel: &str, mode: u32| {
            let path = dir.join(rel);
            std::fs::write(&path, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        make("any", 0o755);
        make("cmd_ended", 0o644);
        make(".hidden", 0o755);
        make("cwd_changed.d/a", 0o755);
        make("cwd_changed.d/b", 0o600);
        let mut found = scan(&dir);
        found.sort();
        assert_eq!(found, ["any", "cwd_changed.d/a"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn runs_with_payload_and_env_and_kills_on_timeout() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("boo-hooks-run-{}", boo_core::Id::new()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out.txt");
        let script = dir.join("hook");
        std::fs::write(&script, format!("#!/bin/sh\nread line\necho \"$BOO_EVENT $line\" > '{}'\n", out.display()))
            .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        run_script(&script, &dir, "cwd_changed", r#"{"event":"cwd_changed"}"#, Duration::from_secs(5));
        assert_eq!(std::fs::read_to_string(&out).unwrap().trim(), r#"cwd_changed {"event":"cwd_changed"}"#);

        let slow = dir.join("slow");
        std::fs::write(&slow, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
        let started = Instant::now();
        run_script(&slow, &dir, "any", "{}", Duration::from_millis(200));
        assert!(started.elapsed() < Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
