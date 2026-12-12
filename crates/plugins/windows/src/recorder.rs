//! Commands run in Boo, with where they ran and how they ended: the details
//! shell history files lack. A plugin without a panel appends each ended
//! command to `~/.boo/command-history.jsonl`; the history window reads it
//! back and merges it with the shell history.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use boo_plugin::serde_json::{self, json, Value};
use boo_plugin::{Manifest, Plugin, PluginContext, PluginEvent};

/// The newest records kept; the file is cut back to this when it grows to
/// twice as many lines.
pub const KEPT: usize = 5_000;
/// The longest command recorded, in bytes.
const MAX_COMMAND: usize = 4_096;

/// One command run in a Boo terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub command: String,
    /// The working directory when it ended (`""` if unknown).
    pub cwd: String,
    pub exit: Option<i32>,
    /// Unix seconds when it ended.
    pub time: i64,
}

impl Record {
    pub fn to_json(&self) -> Value {
        json!({ "command": self.command, "cwd": self.cwd, "exit": self.exit, "time": self.time })
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let command = value.get("command")?.as_str()?.to_string();
        Some(Self {
            command,
            cwd: value.get("cwd").and_then(Value::as_str).unwrap_or_default().to_string(),
            exit: value.get("exit").and_then(Value::as_i64).map(|e| e as i32),
            time: value.get("time").and_then(Value::as_i64).unwrap_or(0),
        })
    }
}

/// `~/.boo/command-history.jsonl`, or `None` without a home folder.
pub fn path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(Path::new(&home).join(".boo/command-history.jsonl"))
}

/// The records in a file's text, newest first; bad lines are skipped.
pub fn parse(text: &str) -> Vec<Record> {
    let mut records: Vec<Record> =
        text.lines().filter_map(|line| Record::from_json(&serde_json::from_str(line).ok()?)).collect();
    records.reverse();
    records
}

/// Whether a command is worth recording: not blank, not too long, and not
/// hidden with a leading space (as `HISTCONTROL=ignorespace` does).
pub fn worth_keeping(command: &str) -> bool {
    !command.trim().is_empty() && !command.starts_with(' ') && command.len() <= MAX_COMMAND
}

/// Appends one record to the file at `path`.
pub fn append(path: &Path, record: &Record) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{}", record.to_json())
}

/// The records at `path`, newest first, at most [`KEPT`]. Cuts the file
/// back when it has grown to twice that. Off the UI thread.
pub fn load(path: &Path) -> Vec<Record> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let mut records = parse(&text);
    if records.len() >= 2 * KEPT {
        records.truncate(KEPT);
        let lines: Vec<String> = records.iter().rev().map(|r| r.to_json().to_string()).collect();
        let tmp = path.with_extension("jsonl.tmp");
        if std::fs::write(&tmp, lines.join("\n") + "\n").is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
    records.truncate(KEPT);
    records
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Records every command that ends in a terminal.
pub struct Recorder {
    path: Option<PathBuf>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self { path: path() }
    }
}

impl Plugin for Recorder {
    fn manifest(&self) -> Manifest {
        Manifest::new("command-history", "Command History", "clock")
            .description("Remembers where each command ran and how it ended, for the history search.")
            .no_sidebar()
            .order(991)
    }

    fn on_event(&mut self, event: &PluginEvent, _cx: &mut PluginContext) {
        let PluginEvent::CommandEnded { command, exit_code, cwd, .. } = event else { return };
        let (Some(path), true) = (&self.path, worth_keeping(command)) else { return };
        let record =
            Record { command: command.trim_end().to_string(), cwd: cwd.clone(), exit: *exit_code, time: now() };
        // One short line per command: cheap enough for the UI thread.
        let _ = append(path, &record);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(command: &str, time: i64) -> Record {
        Record { command: command.into(), cwd: "/src".into(), exit: Some(0), time }
    }

    #[test]
    fn json_round_trips() {
        let r = Record { command: "make".into(), cwd: "/a".into(), exit: None, time: 5 };
        assert_eq!(Record::from_json(&r.to_json()), Some(r));
    }

    #[test]
    fn parse_is_newest_first_and_skips_bad_lines() {
        let text = format!("{}\nnot json\n{}\n", record("a", 1).to_json(), record("b", 2).to_json());
        let records = parse(&text);
        assert_eq!(records.iter().map(|r| r.command.as_str()).collect::<Vec<_>>(), ["b", "a"]);
    }

    #[test]
    fn hidden_and_blank_commands_are_skipped() {
        assert!(worth_keeping("ls"));
        assert!(!worth_keeping("  "));
        assert!(!worth_keeping(" secret"));
        assert!(!worth_keeping(&"x".repeat(MAX_COMMAND + 1)));
    }

    #[test]
    fn append_then_load_and_compact() {
        let dir = std::env::temp_dir().join(format!("boo-recorder-{}", std::process::id()));
        let path = dir.join("history.jsonl");
        let _ = std::fs::remove_dir_all(&dir);
        append(&path, &record("one", 1)).unwrap();
        append(&path, &record("two", 2)).unwrap();
        assert_eq!(load(&path).iter().map(|r| r.command.as_str()).collect::<Vec<_>>(), ["two", "one"]);
        let lines: Vec<String> =
            (0..2 * KEPT).map(|i| record(&i.to_string(), i as i64).to_json().to_string()).collect();
        std::fs::write(&path, lines.join("\n")).unwrap();
        let records = load(&path);
        assert_eq!(records.len(), KEPT);
        assert_eq!(records[0].command, (2 * KEPT - 1).to_string());
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), KEPT);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
