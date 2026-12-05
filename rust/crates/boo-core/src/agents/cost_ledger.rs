//! Estimated cost of every Claude Code session, read from the transcripts
//! under `~/.claude/projects` (subagents included), priced at list rates.
//! `Scanner` reads only what was appended since its last scan;
//! `AgentCostSummary` splits the records by project, model and day.

use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Tokens of one API response.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
}

impl Usage {
    /// A transcript's `message.usage`.
    pub fn from_json(values: &Map<String, Value>) -> Usage {
        let int = |value: Option<&Value>| value.and_then(Value::as_f64).map(|n| n.max(0.0) as u64).unwrap_or(0);
        let mut usage = Usage {
            input: int(values.get("input_tokens")),
            output: int(values.get("output_tokens")),
            cache_read: int(values.get("cache_read_input_tokens")),
            ..Usage::default()
        };
        let write = int(values.get("cache_creation_input_tokens"));
        if let Some(split) = values.get("cache_creation").and_then(Value::as_object) {
            usage.cache_write_1h = int(split.get("ephemeral_1h_input_tokens"));
            usage.cache_write_5m = write.saturating_sub(usage.cache_write_1h);
        } else {
            usage.cache_write_5m = write;
        }
        usage
    }
}

/// Input price per million tokens by model ID part; the first match counts.
pub const INPUT_RATES: &[(&str, f64)] = &[
    ("opus-4-1", 15.0),
    ("opus-4-0", 15.0),
    ("opus-4-2", 15.0),
    ("opus-4", 5.0),
    ("opus", 3.0),
    ("sonnet-4", 3.0),
    ("sonnet-3", 3.0),
    ("sonnet", 2.0),
    ("haiku-3", 0.8),
    ("haiku-4", 1.0),
    ("haiku", 0.1),
    ("fable", 7.0),
];

/// List price of `usage`: output at 5x input, cache reads at 0.1x, cache
/// writes at 1.25x (5 minutes) or 2x (1 hour). 0 for unknown models.
pub fn estimated_cost(usage: &Usage, model: Option<&str>) -> f64 {
    let Some(model) = model else { return 0.0 };
    let Some((_, rate)) = INPUT_RATES.iter().find(|(part, _)| model.contains(part)) else { return 0.0 };
    let weighted = usage.input as f64
        + 5.0 * usage.output as f64
        + 0.1 * usage.cache_read as f64
        + 1.25 * usage.cache_write_5m as f64
        + 2.0 * usage.cache_write_1h as f64;
    weighted * rate / 1_000_000.0
}

/// An ISO 8601 date-time (`2025-11-01T10:00:00Z`, fractional seconds and
/// `±HH:MM` offsets allowed) as Unix seconds.
pub fn parse_date(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = text.get(range)?;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' || !matches!(bytes[10], b'T' | b't') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut index = 19;
    let mut fraction = 0.0;
    if bytes[index] == b'.' {
        let start = index + 1;
        index = start;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == start {
            return None;
        }
        fraction = format!("0.{}", &text[start..index]).parse().ok()?;
    }
    let offset = match text.get(index..)? {
        "Z" | "z" => 0,
        zone if zone.len() == 6 && (zone.starts_with('+') || zone.starts_with('-')) && zone.as_bytes()[3] == b':' => {
            let hours = number(index + 1..index + 3)?;
            let minutes = number(index + 4..index + 6)?;
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            sign * (hours * 3600 + minutes * 60)
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3600 + minute * 60 + second - offset) as f64 + fraction)
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// One API response of a Claude Code session, priced at list rates.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentCostRecord {
    /// Unix seconds.
    pub time: f64,
    /// Model ID as Claude Code wrote it, e.g. `claude-opus-4-5-20251101`.
    pub model: String,
    /// The session's working directory; empty when unknown.
    pub project: String,
    pub session: String,
    pub subagent: bool,
    pub cost: f64,
}

/// A project or model with its cost.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub cost: f64,
}

/// A day of the period: its start (Unix seconds) and cost.
#[derive(Debug, Clone, PartialEq)]
pub struct Day {
    pub start: f64,
    pub cost: f64,
}

/// Estimated spend over a period, split by project, model and day.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentCostSummary {
    pub total: f64,
    pub subagents: f64,
    pub sessions: usize,
    /// Most expensive first.
    pub projects: Vec<Row>,
    pub models: Vec<Row>,
    /// One per day of the period, oldest first.
    pub days: Vec<Day>,
}

impl AgentCostSummary {
    /// Sums the records of the `days` days that end with `now`'s day; days
    /// start at local midnight for `utc_offset` (seconds east of UTC).
    pub fn new(records: &[AgentCostRecord], days: usize, now: f64, utc_offset: f64) -> AgentCostSummary {
        let start_of_day = |time: f64| ((time + utc_offset) / 86_400.0).floor() * 86_400.0 - utc_offset;
        let today = start_of_day(now);
        let starts: Vec<f64> = (0..days.max(1)).rev().map(|ago| today - ago as f64 * 86_400.0).collect();
        let first = starts[0];
        let mut summary = AgentCostSummary::default();
        let mut by_day: BTreeMap<i64, f64> = BTreeMap::new();
        let mut by_project: BTreeMap<String, f64> = BTreeMap::new();
        let mut by_model: BTreeMap<String, f64> = BTreeMap::new();
        let mut sessions = BTreeSet::new();
        for record in records.iter().filter(|record| record.time >= first) {
            summary.total += record.cost;
            if record.subagent {
                summary.subagents += record.cost;
            }
            sessions.insert(record.session.as_str());
            *by_day.entry(start_of_day(record.time) as i64).or_default() += record.cost;
            *by_project.entry(record.project.clone()).or_default() += record.cost;
            *by_model.entry(Self::model_name(&record.model)).or_default() += record.cost;
        }
        summary.sessions = sessions.len();
        summary.days = starts
            .iter()
            .map(|start| Day { start: *start, cost: by_day.get(&(*start as i64)).copied().unwrap_or(0.0) })
            .collect();
        let names = Self::project_names(by_project.keys().map(String::as_str));
        summary.projects = Self::rows(&by_project, &names);
        summary.models = Self::rows(&by_model, &BTreeMap::new());
        summary
    }

    /// Rows that cost at least a cent (models served elsewhere cost nothing).
    fn rows(costs: &BTreeMap<String, f64>, names: &BTreeMap<String, String>) -> Vec<Row> {
        let mut rows: Vec<Row> = costs
            .iter()
            .filter(|(_, cost)| **cost >= 0.005)
            .map(|(id, cost)| Row { id: id.clone(), name: names.get(id).unwrap_or(id).clone(), cost: *cost })
            .collect();
        rows.sort_by(|a, b| b.cost.total_cmp(&a.cost).then_with(|| a.name.cmp(&b.name)));
        rows
    }

    /// The folder name, with its parent when two projects share it.
    pub fn project_names<'a>(paths: impl IntoIterator<Item = &'a str> + Clone) -> BTreeMap<String, String> {
        let short = |path: &str| if path.is_empty() { "Unknown".to_string() } else { ns_last_component(path) };
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for path in paths.clone() {
            *counts.entry(short(path)).or_default() += 1;
        }
        paths
            .into_iter()
            .map(|path| {
                let name = short(path);
                let parent = ns_last_component(&ns_deleting_last_component(path));
                let shared = counts.get(&name).copied().unwrap_or(0) > 1 && !parent.is_empty();
                (path.to_string(), if shared { format!("{parent}/{name}") } else { name })
            })
            .collect()
    }

    /// `claude-opus-4-5-20251101` → `Opus 4.5`, `claude-3-5-sonnet-20241022`
    /// → `Sonnet 3.5`; other IDs unchanged.
    pub fn model_name(id: &str) -> String {
        let lower = id.to_lowercase();
        let base = lower.split('[').next().unwrap_or(&lower);
        let parts: Vec<&str> = base.split('-').filter(|part| !part.is_empty()).collect();
        let Some(family) = parts.iter().find(|part| ["opus", "sonnet", "haiku", "fable"].contains(*part)) else {
            return id.to_string();
        };
        let version: Vec<&str> = parts
            .iter()
            .copied()
            .filter(|part| part.chars().count() <= 2 && part.chars().all(|c| c.is_ascii_digit()))
            .collect();
        let mut name = family[..1].to_uppercase() + &family[1..];
        if !version.is_empty() {
            name.push(' ');
            name.push_str(&version.join("."));
        }
        name
    }
}

/// `NSString.lastPathComponent`: trailing slashes ignored, "/" stays "/".
fn ns_last_component(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return if path.is_empty() { String::new() } else { "/".to_string() };
    }
    trimmed.rsplit('/').next().unwrap_or(trimmed).to_string()
}

/// `NSString.deletingLastPathComponent`.
fn ns_deleting_last_component(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => "/".to_string(),
        Some(index) => trimmed[..index].to_string(),
        None => String::new(),
    }
}

/// One message of a transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanMessage {
    pub time: f64,
    pub model: String,
    pub cost: f64,
}

/// What was read of one transcript.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileState {
    /// Read up to here: the end of the last complete line.
    pub offset: u64,
    pub project: Option<String>,
    /// By API message ID: Claude writes a message over several lines that
    /// repeat its usage, the last one counts.
    pub messages: BTreeMap<String, ScanMessage>,
}

/// Reads the transcripts below `projects`. Keeps what it read between scans.
#[derive(Debug, Clone)]
pub struct Scanner {
    projects: PathBuf,
    files: Option<BTreeMap<String, FileState>>,
    records: Option<Vec<AgentCostRecord>>,
}

impl Scanner {
    /// Days of transcripts read.
    pub const RETENTION_DAYS: u32 = 30;

    pub fn new(projects: impl Into<PathBuf>) -> Scanner {
        Scanner { projects: projects.into(), files: None, records: None }
    }

    /// Frees what was read.
    pub fn unload(&mut self) {
        self.files = None;
        self.records = None;
    }

    /// Every response of the last `RETENTION_DAYS` days, each message once
    /// even when a resumed or forked session repeats it in another file.
    pub fn scan(&mut self, now: f64) -> Vec<AgentCostRecord> {
        let mut changed = self.files.is_none();
        let mut files = self.files.take().unwrap_or_default();
        let cutoff = now - f64::from(Self::RETENTION_DAYS) * 86_400.0;
        let mut seen = BTreeSet::new();
        for (path, size, modified) in transcripts(&self.projects) {
            if modified < cutoff {
                continue;
            }
            seen.insert(path.clone());
            let mut state = files.get(&path).cloned().unwrap_or_default();
            if size < state.offset {
                state = FileState::default(); // rewritten
            }
            if size <= state.offset {
                continue;
            }
            Self::read_file(Path::new(&path), &mut state, size);
            files.insert(path, state);
            changed = true;
        }
        let before = files.len();
        files.retain(|path, _| seen.contains(path));
        changed |= files.len() != before;
        if changed || self.records.is_none() {
            self.records = Some(Self::records(&files));
        }
        self.files = Some(files);
        self.records.iter().flatten().filter(|record| record.time >= cutoff).cloned().collect()
    }

    /// Reads the complete lines appended to `path` since `state.offset`.
    pub fn read_file(path: &Path, state: &mut FileState, size: u64) {
        let Ok(mut file) = File::open(path) else { return };
        if file.seek(SeekFrom::Start(state.offset)).is_err() {
            return;
        }
        let mut data = Vec::new();
        if file.take(size - state.offset).read_to_end(&mut data).is_err() {
            return;
        }
        let tag = b"\"type\":\"assistant\"";
        let mut start = 0;
        while let Some(newline) = data[start..].iter().position(|byte| *byte == b'\n') {
            let line = &data[start..start + newline];
            if line.windows(tag.len()).any(|window| window == tag) {
                Self::read_line(line, state);
            }
            start += newline + 1;
        }
        state.offset += start as u64;
    }

    /// One transcript line: an assistant message with its usage.
    pub fn read_line(line: &[u8], state: &mut FileState) {
        let Ok(Value::Object(object)) = serde_json::from_slice::<Value>(line) else { return };
        if object.get("type").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        let Some(message) = object.get("message").and_then(Value::as_object) else { return };
        let Some(id) = message.get("id").and_then(Value::as_str) else { return };
        let Some(usage) = message.get("usage").and_then(Value::as_object).map(Usage::from_json) else { return };
        let Some(model) = message.get("model").and_then(Value::as_str).filter(|model| !model.starts_with('<')) else {
            return;
        };
        let Some(time) = object.get("timestamp").and_then(Value::as_str).and_then(parse_date) else { return };
        if state.project.is_none() {
            if let Some(cwd) = object.get("cwd").and_then(Value::as_str).filter(|cwd| !cwd.is_empty()) {
                state.project = Some(cwd.to_string());
            }
        }
        let cost = estimated_cost(&usage, Some(model));
        state.messages.insert(id.to_string(), ScanMessage { time, model: model.to_string(), cost });
    }

    /// Flattens the files to one record per message ID; a repeated ID counts
    /// in the first file by path.
    pub fn records(files: &BTreeMap<String, FileState>) -> Vec<AgentCostRecord> {
        let mut seen = BTreeSet::new();
        let mut records = Vec::new();
        for (path, state) in files {
            let (session, subagent) = Self::session_of(path);
            for (id, message) in &state.messages {
                if !seen.insert(id.as_str()) {
                    continue;
                }
                records.push(AgentCostRecord {
                    time: message.time,
                    model: message.model.clone(),
                    project: state.project.clone().unwrap_or_default(),
                    session: session.clone(),
                    subagent,
                    cost: message.cost,
                });
            }
        }
        records
    }

    /// `…/<session>.jsonl` or `…/<session>/subagents/<agent>.jsonl`.
    pub fn session_of(path: &str) -> (String, bool) {
        let path = Path::new(path);
        let folder = path.parent().unwrap_or(Path::new(""));
        let name = |path: &Path| path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        if name(folder) == "subagents" {
            return (name(folder.parent().unwrap_or(Path::new(""))), true);
        }
        (path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default(), false)
    }
}

/// `(path, size, modified)` of every `.jsonl` below `root`, hidden files
/// and folders skipped.
fn transcripts(root: &Path) -> Vec<(String, u64, f64)> {
    let mut result = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_dir() {
                folders.push(path);
                continue;
            }
            if !kind.is_file() || path.extension().is_none_or(|extension| extension != "jsonl") {
                continue;
            }
            let Ok(metadata) = entry.metadata() else { continue };
            let Some(modified) = metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()) else {
                continue;
            };
            result.push((path.to_string_lossy().into_owned(), metadata.len(), modified.as_secs_f64()));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn model_names() {
        assert_eq!(AgentCostSummary::model_name("claude-opus-4-5-20251101"), "Opus 4.5");
        assert_eq!(AgentCostSummary::model_name("claude-sonnet-4-20250514"), "Sonnet 4");
        assert_eq!(AgentCostSummary::model_name("claude-3-5-sonnet-20241022"), "Sonnet 3.5");
        assert_eq!(AgentCostSummary::model_name("claude-haiku-4-5"), "Haiku 4.5");
        assert_eq!(AgentCostSummary::model_name("claude-opus-4-6[1m]"), "Opus 4.6");
        assert_eq!(AgentCostSummary::model_name("gpt-5"), "gpt-5");
    }

    #[test]
    fn project_names_disambiguate_same_folder_name() {
        let names = AgentCostSummary::project_names(["/p/boo", "/w/boo", "/p/web", ""]);
        assert_eq!(names["/p/boo"], "p/boo");
        assert_eq!(names["/w/boo"], "w/boo");
        assert_eq!(names["/p/web"], "web");
        assert_eq!(names[""], "Unknown");
    }

    #[test]
    fn summary_splits_by_period_project_model_and_day() {
        let now = 1_000_000_000.0; // 2001-09-09 01:46 UTC
        let today = (now / 86_400.0_f64).floor() * 86_400.0;
        let record = |days_ago: i32, project: &str, model: &str, cost: f64, subagent: bool| AgentCostRecord {
            time: today - f64::from(days_ago) * 86_400.0 + 60.0,
            model: model.into(),
            project: project.into(),
            session: format!("s{days_ago}"),
            subagent,
            cost,
        };
        let records = [
            record(0, "/p/boo", "claude-opus-4-5", 2.0, false),
            record(0, "/p/boo", "claude-haiku-4-5", 1.0, true),
            record(1, "/p/web", "claude-opus-4-5-20251101", 4.0, false),
            record(10, "/p/web", "claude-sonnet-4-5", 8.0, false),
        ];
        let close = |a: f64, b: f64| (a - b).abs() < 0.001;

        let day = AgentCostSummary::new(&records, 1, now, 0.0);
        assert!(close(day.total, 3.0));
        assert!(close(day.subagents, 1.0));
        assert_eq!(day.sessions, 1);
        assert_eq!(day.days.len(), 1);

        let week = AgentCostSummary::new(&records, 7, now, 0.0);
        assert!(close(week.total, 7.0));
        assert_eq!(week.projects.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(), ["web", "boo"]);
        assert_eq!(
            week.models.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
            ["Opus 4.5", "Haiku 4.5"],
            "IDs with and without a date merge"
        );
        assert!(close(week.models[0].cost, 6.0));
        assert_eq!(week.days.len(), 7);
        assert_eq!(week.days.last().map(|day| day.start), Some(today));
        assert!(close(week.days.last().map(|day| day.cost).unwrap_or(0.0), 3.0));

        let month = AgentCostSummary::new(&records, 30, now, 0.0);
        assert!(close(month.total, 15.0));
        assert_eq!(month.sessions, 3);

        // A day in UTC+2 starts two hours before UTC midnight.
        let shifted = AgentCostSummary::new(&[], 1, now, 7200.0);
        assert_eq!(shifted.days[0].start, today - 7200.0);
    }

    #[test]
    fn dates_and_usage() {
        assert_eq!(parse_date("2001-09-09T01:46:40Z"), Some(1_000_000_000.0));
        assert_eq!(parse_date("2001-09-09T01:46:40.250Z"), Some(1_000_000_000.25));
        assert_eq!(parse_date("2001-09-09T03:46:40+02:00"), Some(1_000_000_000.0));
        assert_eq!(parse_date("1969-12-31T23:59:59Z"), Some(-1.0));
        assert_eq!(parse_date("2001-09-09 01:46:40"), None);
        assert_eq!(parse_date("2001-13-09T01:46:40Z"), None);
        let usage: Map<String, Value> = serde_json::from_str(
            r#"{"input_tokens":1,"output_tokens":2,"cache_read_input_tokens":3,"cache_creation_input_tokens":10,
                "cache_creation":{"ephemeral_1h_input_tokens":4}}"#,
        )
        .unwrap();
        let usage = Usage::from_json(&usage);
        assert_eq!(usage, Usage { input: 1, output: 2, cache_read: 3, cache_write_5m: 6, cache_write_1h: 4 });
        let usage = Usage { output: 1_000_000, ..Usage::default() };
        assert_eq!(estimated_cost(&usage, Some("claude-opus-4-1")), 75.0);
        assert_eq!(estimated_cost(&usage, Some("claude-opus-4-5")), 25.0);
        assert_eq!(estimated_cost(&usage, Some("gpt-5")), 0.0);
        assert_eq!(estimated_cost(&usage, None), 0.0);
    }

    fn assistant(id: &str, model: &str, output: u64, cwd: Option<&str>) -> String {
        let cwd = cwd.map(|cwd| format!(r#","cwd":"{cwd}""#)).unwrap_or_default();
        format!(
            r#"{{"type":"assistant","timestamp":"2026-12-01T10:00:00Z"{cwd},"message":{{"id":"{id}","model":"{model}","usage":{{"output_tokens":{output}}}}}}}"#
        )
    }

    #[test]
    fn read_keeps_last_usage_per_message() {
        let mut state = FileState::default();
        for line in [
            assistant("m1", "claude-opus-4-5", 10, Some("/p/boo")),
            assistant("m1", "claude-opus-4-5", 1000, None),
            assistant("m2", "<synthetic>", 50, None),
            r#"{"type":"user","message":{"content":"hi"}}"#.to_string(),
        ] {
            Scanner::read_line(line.as_bytes(), &mut state);
        }
        assert_eq!(state.project.as_deref(), Some("/p/boo"));
        assert_eq!(state.messages.keys().collect::<Vec<_>>(), ["m1"], "synthetic messages cost nothing");
        let expected = estimated_cost(&Usage { output: 1000, ..Usage::default() }, Some("claude-opus-4-5"));
        assert!((state.messages["m1"].cost - expected).abs() < 1e-9);
    }

    #[test]
    fn records_count_repeated_messages_once() {
        let message = ScanMessage { time: 1.0, model: "claude-opus-4-5".into(), cost: 1.0 };
        let with = |ids: &[&str], project: Option<&str>| FileState {
            offset: 0,
            project: project.map(str::to_string),
            messages: ids.iter().map(|id| (id.to_string(), message.clone())).collect(),
        };
        let files = BTreeMap::from([
            ("/x/-p-boo/a.jsonl".to_string(), with(&["m1", "m2"], Some("/p/boo"))),
            ("/x/-p-boo/b.jsonl".to_string(), with(&["m2", "m3"], None)),
            ("/x/-p-boo/a/subagents/agent-1.jsonl".to_string(), with(&["m4"], None)),
        ]);
        let records = Scanner::records(&files);
        assert_eq!(records.len(), 4);
        assert_eq!(
            records.iter().filter(|record| record.subagent).map(|r| r.session.as_str()).collect::<Vec<_>>(),
            ["a"]
        );
    }

    #[test]
    fn scan_reads_only_appended_lines() {
        let folder = std::env::temp_dir().join(format!("boo-ledger-{}", crate::Id::new()));
        let project = folder.join("-p-boo");
        std::fs::create_dir_all(&project).unwrap();
        let file = project.join("s1.jsonl");
        let first = format!(
            "{}\n{}",
            assistant("m1", "claude-opus-4-5", 10, None),
            assistant("m2", "claude-opus-4-5", 10, None)
        );
        std::fs::write(&file, first).unwrap();
        std::fs::write(project.join(".hidden.jsonl"), assistant("h", "claude-opus-4-5", 10, None) + "\n").unwrap();

        // Transcripts are dated 2026-12-01; scan as of a day later.
        let now = parse_date("2026-12-02T00:00:00Z").unwrap();
        let written = UNIX_EPOCH + std::time::Duration::from_secs_f64(now - 3600.0);
        File::options().write(true).open(&file).unwrap().set_modified(written).unwrap();
        let mut scanner = Scanner::new(&folder);
        assert_eq!(scanner.scan(now).len(), 1, "an unfinished last line waits");

        let mut handle = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
        write!(handle, "\n{}\n", assistant("m3", "claude-opus-4-5", 10, None)).unwrap();
        drop(handle);
        let records = scanner.scan(now);
        let _ = std::fs::remove_dir_all(&folder);
        assert!(records.iter().all(|record| record.session == "s1"));
        assert_eq!(records.len(), 3);
    }
}
