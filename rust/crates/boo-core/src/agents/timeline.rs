//! What a Claude Code session did, read from its transcript
//! (`~/.claude/projects/<project>/<session>.jsonl`): one turn per prompt with
//! the tools it ran, the files it changed, tokens and cost. Repeated tool
//! calls fold into one row with a count, so loops stand out.

mod parser;

pub use parser::*;

use super::cost_ledger::{estimated_cost, parse_date, Usage};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Three or more identical calls in a row: likely stuck.
pub const LOOP_THRESHOLD: usize = 3;

impl Usage {
    fn add(&mut self, other: &Usage) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write_5m += other.cache_write_5m;
        self.cache_write_1h += other.cache_write_1h;
    }

    pub fn cache_write(&self) -> u64 {
        self.cache_write_5m + self.cache_write_1h
    }

    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write()
    }

    /// Tokens the model read for the request: the context size.
    pub fn context(&self) -> u64 {
        self.input + self.cache_read + self.cache_write()
    }
}

/// One tool row of a turn.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub name: String,
    /// Command, file, pattern or URL: what the call was about.
    pub summary: String,
    /// File the call changed (Edit, Write, MultiEdit, NotebookEdit).
    pub file: Option<String>,
    /// Consecutive identical calls folded into this row.
    pub count: usize,
    pub failures: usize,
}

impl Tool {
    pub fn is_loop(&self) -> bool {
        self.count >= LOOP_THRESHOLD
    }

    /// The row for a `tool_use` block named `name` with `input`.
    pub fn new(name: &str, input: &Map<String, Value>) -> Tool {
        let string = |key: &str| input.get(key).and_then(Value::as_str).filter(|value| !value.is_empty());
        let path = string("file_path").or_else(|| string("notebook_path"));
        let summary = match name {
            "Bash" => string("command").or_else(|| string("description")).unwrap_or_default().to_string(),
            "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => path.unwrap_or_default().to_string(),
            "Grep" | "Glob" => {
                [string("pattern"), string("path")].into_iter().flatten().collect::<Vec<_>>().join("  in ")
            }
            "WebFetch" => string("url").unwrap_or_default().to_string(),
            "WebSearch" => string("query").unwrap_or_default().to_string(),
            "Agent" | "Task" => string("description").or_else(|| string("prompt")).unwrap_or_default().to_string(),
            "Skill" => string("skill").unwrap_or_default().to_string(),
            _ => {
                let mut keys: Vec<&String> = input.keys().collect();
                keys.sort();
                keys.into_iter().find_map(|key| string(key)).unwrap_or_default().to_string()
            }
        };
        let line = summary.split('\n').next().unwrap_or_default();
        let summary = if line.chars().count() > 240 {
            format!("{}…", line.chars().take(239).collect::<String>())
        } else {
            line.to_string()
        };
        let editor = matches!(name, "Edit" | "Write" | "MultiEdit" | "NotebookEdit");
        Tool {
            name: name.to_string(),
            summary,
            file: if editor { path.map(str::to_string) } else { None },
            count: 1,
            failures: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnKind {
    Prompt,
    /// A slash command such as `/review`.
    Command,
    /// The conversation was summarized to free context.
    Compacted,
}

impl TurnKind {
    pub fn name(self) -> &'static str {
        match self {
            TurnKind::Prompt => "prompt",
            TurnKind::Command => "command",
            TurnKind::Compacted => "compacted",
        }
    }
}

/// One prompt and what the agent did for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub id: usize,
    pub kind: TurnKind,
    pub prompt: String,
    /// Unix seconds.
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub tools: Vec<Tool>,
    /// The agent's last text in the turn.
    pub reply: Option<String>,
    pub usage: Usage,
    /// Context size of the turn's last request.
    pub context: u64,
    pub cost: f64,
    pub model: Option<String>,
    pub interrupted: bool,
}

impl Turn {
    fn new(id: usize, kind: TurnKind, prompt: String, date: Option<f64>) -> Turn {
        Turn {
            id,
            kind,
            prompt,
            start: date,
            end: date,
            tools: Vec::new(),
            reply: None,
            usage: Usage::default(),
            context: 0,
            cost: 0.0,
            model: None,
            interrupted: false,
        }
    }

    pub fn duration(&self) -> Option<f64> {
        Some(self.end? - self.start?)
    }

    pub fn tool_count(&self) -> usize {
        self.tools.iter().map(|tool| tool.count).sum()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentTimeline {
    pub session_id: Option<String>,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub models: Vec<String>,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub turns: Vec<Turn>,
    /// Tokens of the main conversation; subagents count in `subagent_usage`.
    pub usage: Usage,
    pub subagent_usage: Usage,
    pub subagent_cost: f64,
    /// Changed files with their number of edits, most edited first.
    pub files: Vec<(String, usize)>,
    /// Total in USD: Claude's own figure once the session ended, else
    /// estimated from token counts.
    pub cost: f64,
    pub cost_is_exact: bool,
}

impl AgentTimeline {
    pub fn parse(text: &str) -> AgentTimeline {
        let mut parser = TimelineParser::default();
        parser.consume(text.as_bytes());
        parser.finish();
        parser.timeline
    }

    pub fn tool_count(&self) -> usize {
        self.turns.iter().map(Turn::tool_count).sum()
    }

    pub fn loop_count(&self) -> usize {
        self.turns.iter().map(|turn| turn.tools.iter().filter(|tool| tool.is_loop()).count()).sum()
    }

    /// The reply of `agent_timeline`: totals plus the last `limit` turns.
    pub fn serialize(&self, limit: usize) -> Map<String, Value> {
        let tokens = |usage: &Usage| {
            json!({
                "input": usage.input,
                "output": usage.output,
                "cache_read": usage.cache_read,
                "cache_write": usage.cache_write(),
            })
        };
        let mut result = Map::new();
        result.insert("ok".into(), json!(true));
        result.insert("prompts".into(), json!(self.turns.len()));
        result.insert("tool_calls".into(), json!(self.tool_count()));
        result.insert("loops".into(), json!(self.loop_count()));
        result.insert("cost".into(), json!(round(self.cost, 10_000.0)));
        result.insert("cost_exact".into(), json!(self.cost_is_exact));
        result.insert("models".into(), json!(self.models));
        result.insert("tokens".into(), tokens(&self.usage));
        result.insert("subagent_tokens".into(), tokens(&self.subagent_usage));
        let files: Vec<Value> = self.files.iter().map(|(path, edits)| json!({"path": path, "edits": edits})).collect();
        result.insert("files".into(), Value::Array(files));
        let optional = [
            ("session_id", self.session_id.clone()),
            ("title", self.title.clone()),
            ("cwd", self.cwd.clone()),
            ("branch", self.branch.clone()),
            ("start", self.start.map(iso_date)),
            ("end", self.end.map(iso_date)),
        ];
        for (key, value) in optional {
            if let Some(value) = value {
                result.insert(key.into(), json!(value));
            }
        }
        let skip = self.turns.len().saturating_sub(limit);
        let turns: Vec<Value> = self.turns[skip..].iter().map(serialize_turn).collect();
        result.insert("turns".into(), Value::Array(turns));
        result
    }
}

fn serialize_turn(turn: &Turn) -> Value {
    let loops: Vec<Value> = turn
        .tools
        .iter()
        .filter(|tool| tool.is_loop())
        .map(|tool| json!({"tool": tool.name, "summary": tool.summary, "count": tool.count}))
        .collect();
    let mut entry = Map::new();
    entry.insert("kind".into(), json!(turn.kind.name()));
    entry.insert("prompt".into(), json!(prefix(&turn.prompt, 500)));
    entry.insert("tool_calls".into(), json!(turn.tool_count()));
    entry.insert("failed".into(), json!(turn.tools.iter().map(|tool| tool.failures).sum::<usize>()));
    entry.insert("cost".into(), json!(round(turn.cost, 10_000.0)));
    entry.insert("output_tokens".into(), json!(turn.usage.output));
    entry.insert("context".into(), json!(turn.context));
    entry.insert("interrupted".into(), json!(turn.interrupted));
    entry.insert("loops".into(), Value::Array(loops));
    entry.insert("tools".into(), Value::Array(turn.tools.iter().map(serialize_tool).collect()));
    if let Some(start) = turn.start {
        entry.insert("start".into(), json!(iso_date(start)));
    }
    if let Some(duration) = turn.duration() {
        entry.insert("duration".into(), json!(round(duration, 10.0)));
    }
    if let Some(reply) = &turn.reply {
        entry.insert("reply".into(), json!(prefix(reply, 500)));
    }
    Value::Object(entry)
}

/// One row of a turn's `tools` (not in Swift's reply): consecutive identical
/// calls are folded into one row with their `count`; `file` is set on edits.
fn serialize_tool(tool: &Tool) -> Value {
    let mut row = json!({"tool": tool.name, "summary": tool.summary, "count": tool.count, "failures": tool.failures});
    if let Some(file) = &tool.file {
        row["file"] = json!(file);
    }
    row
}

fn round(value: f64, scale: f64) -> f64 {
    (value * scale).round() / scale
}

fn prefix(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

/// Unix seconds as `2025-11-01T10:00:00Z`, whole seconds, UTC.
pub fn iso_date(time: f64) -> String {
    let seconds = time.floor() as i64;
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// Subagent transcripts of a session: `<session>/subagents/*.jsonl`, sorted.
pub fn subagent_paths(transcript: &Path) -> Vec<PathBuf> {
    let folder = transcript.with_extension("").join("subagents");
    let Ok(entries) = std::fs::read_dir(&folder) else { return Vec::new() };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "jsonl"))
        .collect();
    paths.sort();
    paths
}

#[derive(Debug, Default)]
struct StoreEntry {
    parser: TimelineParser,
    offset: u64,
    subagent_offsets: HashMap<String, u64>,
    used: u64,
}

/// One parser per transcript; each load reads only what was appended since
/// the last one, so a live session's timeline stays cheap to refresh.
#[derive(Debug, Default)]
pub struct TimelineStore {
    entries: HashMap<PathBuf, StoreEntry>,
    clock: u64,
}

impl TimelineStore {
    const MAX_ENTRIES: usize = 8;

    /// The transcript's timeline, read from disk as far as it is written.
    pub fn load(&mut self, path: &Path) -> Option<AgentTimeline> {
        let Some(size) = file_size(path) else {
            self.entries.remove(path);
            return None;
        };
        let mut entry = self.entries.remove(path).unwrap_or_default();
        if size < entry.offset {
            entry = StoreEntry::default(); // rewritten
        }
        entry.offset = read_chunks(path, entry.offset, size, |data| entry.parser.consume(data));
        for subagent in subagent_paths(path) {
            let Some(key) = subagent.file_name().map(|name| name.to_string_lossy().into_owned()) else { continue };
            let Some(size) = file_size(&subagent) else { continue };
            let mut offset = entry.subagent_offsets.get(&key).copied().unwrap_or(0);
            if size < offset {
                entry.parser.reset_subagent(&key);
                offset = 0;
            }
            let parser = &mut entry.parser;
            let offset = read_chunks(&subagent, offset, size, |data| parser.consume_subagent(&key, data));
            entry.subagent_offsets.insert(key, offset);
        }
        self.clock += 1;
        entry.used = self.clock;
        let timeline = entry.parser.timeline.clone();
        self.entries.insert(path.to_path_buf(), entry);
        if self.entries.len() > Self::MAX_ENTRIES {
            if let Some(oldest) = self.entries.iter().min_by_key(|(_, entry)| entry.used).map(|(path, _)| path.clone())
            {
                self.entries.remove(&oldest);
            }
        }
        Some(timeline)
    }
}

fn file_size(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().filter(|meta| meta.is_file()).map(|meta| meta.len())
}

/// Feeds `path` from `offset` up to `size` to `consume` in 4 MiB chunks, so a
/// first read of a large transcript never holds it whole. Returns the offset
/// read up to.
fn read_chunks(path: &Path, offset: u64, size: u64, mut consume: impl FnMut(&[u8])) -> u64 {
    if size <= offset {
        return offset;
    }
    let Ok(mut file) = File::open(path) else { return offset };
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return offset;
    }
    let mut offset = offset;
    let mut buffer = vec![0; (size - offset).min(4 << 20) as usize];
    while offset < size {
        let want = (size - offset).min(buffer.len() as u64) as usize;
        match file.read(&mut buffer[..want]) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                consume(&buffer[..read]);
                offset += read as u64;
            }
        }
    }
    offset
}

#[cfg(test)]
mod tests;
