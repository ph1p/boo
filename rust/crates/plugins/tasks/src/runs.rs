//! The last run of each task (Swift's `TaskRunStore`), kept in
//! `~/.boo/task-runs.json`: a compact JSON array, most recent first, with
//! dates as seconds since 2001-01-01 (Foundation's reference date).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use boo_plugin::serde_json;
use serde::{Deserialize, Serialize};

use crate::scan::{standardized, ProjectTask, TaskGroup};

/// Seconds between 1970-01-01 and 2001-01-01.
pub const REFERENCE_DATE_OFFSET: f64 = 978_307_200.0;
pub const LIMIT: usize = 100;

/// The last run of a task in one project folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRun {
    pub root: String,
    pub command: String,
    pub name: String,
    /// Seconds since 2001-01-01.
    pub started_at: f64,
    /// `None` while running, or when the shell reported none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
}

impl TaskRun {
    pub fn key(&self) -> String {
        key(&self.root, &self.command, "")
    }

    pub fn failed(&self) -> bool {
        self.exit_code.unwrap_or(0) != 0
    }
}

/// `root` standardized, a NUL, the trimmed command.
pub fn key(root: &str, command: &str, home: &str) -> String {
    format!("{}\0{}", standardized(root, home), command.trim())
}

/// Now as seconds since 2001-01-01.
pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()) - REFERENCE_DATE_OFFSET
}

pub struct RunStore {
    file: Option<PathBuf>,
    runs: Vec<TaskRun>,
    /// Runs started in this session that have not finished yet.
    running: HashSet<String>,
}

impl RunStore {
    /// Loads `file`; `None` keeps runs in memory only.
    pub fn open(file: Option<PathBuf>) -> Self {
        let runs = file
            .as_ref()
            .and_then(|f| fs::read(f).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        Self { file, runs, running: HashSet::new() }
    }

    pub fn runs(&self) -> &[TaskRun] {
        &self.runs
    }

    pub fn last_run(&self, task: &ProjectTask, root: &str) -> Option<&TaskRun> {
        let key = key(root, &task.command, "");
        self.runs.iter().find(|r| r.key() == key)
    }

    pub fn is_running(&self, task: &ProjectTask, root: &str) -> bool {
        self.running.contains(&key(root, &task.command, ""))
    }

    /// Records the start of `task` in `root`; returns the run's key.
    pub fn start(&mut self, task: &ProjectTask, root: &str, now: f64) -> String {
        let run = TaskRun {
            root: standardized(root, ""),
            command: task.command.clone(),
            name: task.name.clone(),
            started_at: now,
            exit_code: None,
            duration: None,
        };
        let key = run.key();
        self.runs.retain(|r| r.key() != key);
        self.runs.insert(0, run);
        self.runs.truncate(LIMIT);
        self.running.insert(key.clone());
        self.save();
        key
    }

    /// Whether a run is known for `key`.
    pub fn knows(&self, key: &str) -> bool {
        self.runs.iter().any(|r| r.key() == key)
    }

    /// Marks a known run as running again (the user typed the command).
    pub fn mark_running(&mut self, key: &str) {
        if self.knows(key) {
            self.running.insert(key.to_string());
        }
    }

    /// A command ended: updates the run with `key`, if any. Returns whether
    /// one matched.
    pub fn finished(&mut self, key: &str, exit_code: Option<i32>, seconds: f64, ended: f64) -> bool {
        let Some(run) = self.runs.iter_mut().find(|r| r.key() == key) else { return false };
        run.started_at = ended - seconds;
        run.exit_code = exit_code;
        run.duration = Some(seconds);
        self.running.remove(key);
        self.save();
        true
    }

    /// Recently run tasks first, most recent at the top; the rest keep their
    /// order.
    pub fn ordered<'a>(&self, group: &'a TaskGroup) -> Vec<&'a ProjectTask> {
        let mut order: HashMap<String, usize> = HashMap::new();
        for (i, run) in self.runs.iter().enumerate() {
            order.entry(run.key()).or_insert(i);
        }
        let mut recent: Vec<(&ProjectTask, usize)> =
            group.tasks.iter().filter_map(|t| order.get(&key(&group.root, &t.command, "")).map(|&i| (t, i))).collect();
        recent.sort_by_key(|(_, i)| *i);
        let recent_ids: HashSet<String> = recent.iter().map(|(t, _)| t.id()).collect();
        recent.into_iter().map(|(t, _)| t).chain(group.tasks.iter().filter(|t| !recent_ids.contains(&t.id()))).collect()
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let Ok(data) = serde_json::to_vec(&self.runs) else { return };
        if let Some(dir) = file.parent() {
            let _ = fs::create_dir_all(dir);
        }
        // Write a sibling and rename it over the file, like `.atomic`.
        let tmp = file.with_extension("json.tmp");
        if fs::write(&tmp, data).is_ok() {
            let _ = fs::rename(&tmp, file);
        }
    }
}

/// `<1s`, `42s`, `3m 5s`, `2h 10m`.
pub fn format_duration(seconds: f64) -> String {
    if seconds < 1.0 {
        return "<1s".to_string();
    }
    let whole = seconds as u64;
    if seconds < 60.0 {
        return format!("{whole}s");
    }
    let minutes = whole / 60;
    if minutes < 60 {
        return format!("{minutes}m {}s", whole % 60);
    }
    format!("{}h {}m", minutes / 60, minutes % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(name: &str) -> ProjectTask {
        ProjectTask { tool: "make".into(), name: name.into(), command: format!("make {name}"), detail: String::new() }
    }

    fn temp_file() -> PathBuf {
        std::env::temp_dir().join(format!("boo-task-runs-{}", boo_plugin::Id::new())).join("task-runs.json")
    }

    #[test]
    fn reads_swift_file() {
        let file = temp_file();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            &file,
            r#"[{"duration":2.41,"command":"make build","startedAt":816372909.9,"root":"/p","exitCode":0,"name":"build"},{"command":"make test","startedAt":1,"root":"/p","name":"test"}]"#,
        )
        .unwrap();
        let store = RunStore::open(Some(file.clone()));
        let run = store.last_run(&task("build"), "/p/").unwrap();
        assert_eq!(run.duration, Some(2.41));
        assert_eq!(run.exit_code, Some(0));
        assert_eq!(store.last_run(&task("test"), "/p").unwrap().exit_code, None);
        fs::remove_dir_all(file.parent().unwrap()).ok();
    }

    #[test]
    fn start_finish_round_trip() {
        let file = temp_file();
        let mut store = RunStore::open(Some(file.clone()));
        let key = store.start(&task("build"), "/p", 100.0);
        assert!(store.is_running(&task("build"), "/p"));
        assert!(store.finished(&key, Some(2), 5.0, 110.0));
        assert!(!store.is_running(&task("build"), "/p"));
        assert!(!store.finished("other", Some(0), 1.0, 1.0));

        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains(r#""startedAt":105.0"#), "{text}");
        assert!(text.contains(r#""exitCode":2"#));
        let reread = RunStore::open(Some(file.clone()));
        let run = reread.last_run(&task("build"), "/p").unwrap();
        assert!(run.failed());
        assert_eq!(run.duration, Some(5.0));
        fs::remove_dir_all(file.parent().unwrap()).ok();
    }

    #[test]
    fn unfinished_run_omits_exit_code() {
        let file = temp_file();
        let mut store = RunStore::open(Some(file.clone()));
        store.start(&task("build"), "/p", 1.0);
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("exitCode") && !text.contains("duration"));
        fs::remove_dir_all(file.parent().unwrap()).ok();
    }

    #[test]
    fn keeps_most_recent_first_and_limit() {
        let mut store = RunStore::open(None);
        for i in 0..(LIMIT + 5) {
            store.start(&task(&i.to_string()), "/p", i as f64);
        }
        assert_eq!(store.runs().len(), LIMIT);
        assert_eq!(store.runs()[0].name, (LIMIT + 4).to_string());
        store.start(&task("50"), "/p", 1000.0);
        assert_eq!(store.runs()[0].name, "50");
        assert_eq!(store.runs().len(), LIMIT);
    }

    #[test]
    fn ordered_puts_recent_first() {
        let mut store = RunStore::open(None);
        let group = TaskGroup { root: "/p".into(), tasks: vec![task("a"), task("b"), task("c"), task("d")] };
        store.start(&task("c"), "/p", 1.0);
        store.start(&task("a"), "/p", 2.0);
        store.start(&task("x"), "/other", 3.0);
        let names: Vec<&str> = store.ordered(&group).iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["a", "c", "b", "d"]);
    }

    #[test]
    fn key_trims_and_standardizes() {
        assert_eq!(key("/p/./", " make x \n", ""), "/p\0make x");
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(0.4), "<1s");
        assert_eq!(format_duration(42.9), "42s");
        assert_eq!(format_duration(185.0), "3m 5s");
        assert_eq!(format_duration(7800.0), "2h 10m");
    }
}
