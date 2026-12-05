//! What a Claude Code session did, read from its transcript
//! (`~/.claude/projects/<project>/<session>.jsonl`): one turn per prompt with
//! the tools it ran, the files it changed, tokens and cost. Repeated tool
//! calls fold into one row with a count, so loops stand out. Swift's
//! `AgentTimeline`, its `Parser` and `AgentTimelineStore`.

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

/// Pasted blocks become "[pasted 12 lines]" so the prompt stays readable.
pub fn collapse_pastes(text: &str) -> String {
    static PASTE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"<pasted_content[^>]*>([\s\S]*?)</pasted_content>").expect("paste pattern"));
    let collapsed = PASTE.replace_all(text, |captures: &regex::Captures| {
        let lines = captures[1].trim().split('\n').count();
        format!("[pasted {lines} line{}]", if lines == 1 { "" } else { "s" })
    });
    collapsed.trim().to_string()
}

/// The trimmed text between `<name>` and `</name>`.
fn tag<'a>(name: &str, text: &'a str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&format!("</{name}>"))? + start;
    Some(text[start..end].trim())
}

#[derive(Debug, Clone)]
struct MessageUsage {
    turn: usize,
    usage: Usage,
    model: Option<String>,
    order: usize,
}

#[derive(Debug, Clone, Default)]
struct Subagent {
    /// Usage and model by API message id.
    messages: HashMap<String, (Usage, Option<String>)>,
    /// An unfinished last line.
    pending: Vec<u8>,
}

/// Reads a transcript line by line. Feed it the file as it grows with
/// [`consume`](Self::consume); `timeline` is current after each call.
#[derive(Debug, Clone, Default)]
pub struct TimelineParser {
    timeline: AgentTimeline,
    pending: Vec<u8>,
    /// Usage per API message: a message is written over several lines that
    /// repeat its usage, so only the last one counts.
    message_usage: HashMap<String, MessageUsage>,
    tool_index: HashMap<String, (usize, usize)>,
    file_edits: HashMap<String, usize>,
    exact_cost: Option<f64>,
    assistant_after_cost_state: bool,
    subagents: HashMap<String, Subagent>,
}

impl TimelineParser {
    pub fn timeline(&self) -> &AgentTimeline {
        &self.timeline
    }

    pub fn consume(&mut self, data: &[u8]) {
        self.pending.extend_from_slice(data);
        let Some(last_newline) = self.pending.iter().rposition(|&byte| byte == b'\n') else { return };
        let rest = self.pending.split_off(last_newline + 1);
        let complete = std::mem::replace(&mut self.pending, rest);
        for line in complete.split(|&byte| byte == b'\n') {
            self.read(line);
        }
        self.summarize();
    }

    /// Reads a last line without a newline.
    pub fn finish(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let line = std::mem::take(&mut self.pending);
        self.read(&line);
        self.summarize();
    }

    fn read(&mut self, line: &[u8]) {
        const WANTED: [&str; 4] =
            ["\"type\":\"user\"", "\"type\":\"assistant\"", "\"type\":\"ai-title\"", "\"type\":\"cost-state\""];
        // Most lines (request dumps, snapshots) are large and unused.
        let Ok(text) = std::str::from_utf8(line) else { return };
        if !WANTED.iter().any(|wanted| text.contains(wanted)) {
            return;
        }
        let Ok(Value::Object(object)) = serde_json::from_str::<Value>(text) else { return };
        match object.get("type").and_then(Value::as_str) {
            Some("ai-title") => {
                if let Some(title) = object.get("aiTitle").and_then(Value::as_str).filter(|title| !title.is_empty()) {
                    self.timeline.title = Some(title.to_string());
                }
            }
            Some("cost-state") => {
                if let Some(cost) = object.get("totalCostUSD").and_then(Value::as_f64) {
                    self.exact_cost = Some(cost);
                    self.assistant_after_cost_state = false;
                }
            }
            Some(kind @ ("user" | "assistant")) => {
                if object.get("isSidechain").and_then(Value::as_bool) == Some(true) {
                    return;
                }
                self.note(&object);
                if kind == "user" {
                    self.read_user(&object);
                } else {
                    self.read_assistant(&object);
                }
            }
            _ => {}
        }
    }

    fn note(&mut self, object: &Map<String, Value>) {
        let timeline = &mut self.timeline;
        if timeline.session_id.is_none() {
            timeline.session_id = object.get("sessionId").and_then(Value::as_str).map(str::to_string);
        }
        if let Some(cwd) = object.get("cwd").and_then(Value::as_str) {
            timeline.cwd = Some(cwd.to_string());
        }
        if let Some(branch) = object.get("gitBranch").and_then(Value::as_str).filter(|branch| !branch.is_empty()) {
            timeline.branch = Some(branch.to_string());
        }
        if let Some(date) = timestamp(object) {
            timeline.start.get_or_insert(date);
            timeline.end = Some(date);
            if let Some(turn) = timeline.turns.last_mut() {
                turn.end = Some(date);
            }
        }
    }

    fn read_user(&mut self, object: &Map<String, Value>) {
        let message = object.get("message").and_then(Value::as_object);
        let date = timestamp(object);
        if object.get("isCompactSummary").and_then(Value::as_bool) == Some(true) {
            self.start_turn(TurnKind::Compacted, "Continued after compacting the context".into(), date);
            return;
        }
        let content = message.and_then(|message| message.get("content"));
        if let Some(text) = content.and_then(Value::as_str) {
            self.read_prompt(text, object, date);
            return;
        }
        let Some(blocks) = content.and_then(Value::as_array) else { return };
        let mut text = Vec::new();
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("tool_result") => {
                    let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
                    let at = block.get("tool_use_id").and_then(Value::as_str).and_then(|id| self.tool_index.get(id));
                    if let (true, Some(&(turn, tool))) = (failed, at) {
                        self.timeline.turns[turn].tools[tool].failures += 1;
                    }
                }
                Some("text") => {
                    if let Some(string) = block.get("text").and_then(Value::as_str) {
                        text.push(string);
                    }
                }
                _ => {}
            }
        }
        if !text.is_empty() {
            self.read_prompt(&text.join("\n"), object, date);
        }
    }

    fn read_prompt(&mut self, text: &str, object: &Map<String, Value>, date: Option<f64>) {
        if object.get("isMeta").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let origin = object.get("origin").and_then(|origin| origin.get("kind")).and_then(Value::as_str);
        if origin.is_some_and(|kind| kind != "human") {
            return;
        }
        let trimmed = text.trim();
        if trimmed.starts_with("[Request interrupted") {
            if let Some(turn) = self.timeline.turns.last_mut() {
                turn.interrupted = true;
            }
            return;
        }
        if trimmed.starts_with("<command-name>") {
            let name = tag("command-name", trimmed).unwrap_or_default();
            let args = tag("command-args", trimmed).unwrap_or_default();
            let prompt = if args.is_empty() { name.to_string() } else { format!("{name} {args}") };
            self.start_turn(TurnKind::Command, prompt, date);
            return;
        }
        let ignored = ["<local-command", "<task-notification", "<system-reminder>", "<bash-"];
        if trimmed.is_empty() || ignored.iter().any(|start| trimmed.starts_with(start)) {
            return;
        }
        self.start_turn(TurnKind::Prompt, collapse_pastes(trimmed), date);
    }

    fn start_turn(&mut self, kind: TurnKind, prompt: String, date: Option<f64>) {
        // A command that did nothing (/clear, /model) is replaced by what follows.
        let index = self.timeline.turns.len().wrapping_sub(1);
        let empty_command = self.timeline.turns.last().is_some_and(|last| {
            last.kind == TurnKind::Command
                && last.tools.is_empty()
                && last.reply.is_none()
                && !self.message_usage.values().any(|entry| entry.turn == index)
        });
        if empty_command {
            self.timeline.turns.pop();
        }
        let id = self.timeline.turns.len();
        self.timeline.turns.push(Turn::new(id, kind, prompt, date));
    }

    fn read_assistant(&mut self, object: &Map<String, Value>) {
        let Some(message) = object.get("message").and_then(Value::as_object) else { return };
        if self.timeline.turns.is_empty() {
            self.timeline.turns.push(Turn::new(0, TurnKind::Prompt, String::new(), timestamp(object)));
        }
        let turn = self.timeline.turns.len() - 1;
        let model = message.get("model").and_then(Value::as_str).filter(|model| !model.starts_with('<'));
        if let Some(model) = model {
            self.timeline.turns[turn].model = Some(model.to_string());
            if !self.timeline.models.iter().any(|known| known == model) {
                self.timeline.models.push(model.to_string());
            }
        }
        let id = message.get("id").and_then(Value::as_str);
        if let (Some(id), Some(usage)) = (id, message.get("usage").and_then(Value::as_object)) {
            let count = self.message_usage.len();
            let previous = self.message_usage.get(id);
            let entry = MessageUsage {
                turn: previous.map_or(turn, |previous| previous.turn),
                usage: Usage::from_json(usage),
                model: model.map(str::to_string),
                order: previous.map_or(count, |previous| previous.order),
            };
            self.message_usage.insert(id.to_string(), entry);
            self.assistant_after_cost_state = true;
        }
        let blocks = message.get("content").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let text = block.get("text").and_then(Value::as_str).map(str::trim).unwrap_or_default();
                    if !text.is_empty() {
                        self.timeline.turns[turn].reply = Some(text.to_string());
                    }
                }
                Some("tool_use") => {
                    let Some(id) = block.get("id").and_then(Value::as_str) else { continue };
                    if self.tool_index.contains_key(id) {
                        continue;
                    }
                    let name = block.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let empty = Map::new();
                    let input = block.get("input").and_then(Value::as_object).unwrap_or(&empty);
                    self.add_tool(Tool::new(name, input), id, turn);
                }
                _ => {}
            }
        }
    }

    fn add_tool(&mut self, tool: Tool, id: &str, turn: usize) {
        if let Some(file) = &tool.file {
            *self.file_edits.entry(file.clone()).or_default() += 1;
        }
        let tools = &mut self.timeline.turns[turn].tools;
        match tools.last_mut() {
            Some(last) if last.name == tool.name && last.summary == tool.summary => last.count += 1,
            _ => tools.push(tool),
        }
        self.tool_index.insert(id.to_string(), (turn, tools.len() - 1));
    }

    fn summarize(&mut self) {
        let mut turn_usage: HashMap<usize, Usage> = HashMap::new();
        let mut turn_cost: HashMap<usize, f64> = HashMap::new();
        let mut last: HashMap<usize, (usize, u64)> = HashMap::new();
        let mut total = Usage::default();
        let mut estimate = 0.0;
        for entry in self.message_usage.values() {
            turn_usage.entry(entry.turn).or_default().add(&entry.usage);
            let cost = estimated_cost(&entry.usage, entry.model.as_deref());
            *turn_cost.entry(entry.turn).or_default() += cost;
            total.add(&entry.usage);
            estimate += cost;
            // Context of a turn: its last request's input.
            if last.get(&entry.turn).is_none_or(|&(order, _)| entry.order >= order) {
                last.insert(entry.turn, (entry.order, entry.usage.context()));
            }
        }
        let timeline = &mut self.timeline;
        timeline.usage = total;
        estimate += timeline.subagent_cost;
        // Claude's figure covers the whole session once it ended; turns get
        // their share of it by estimated cost.
        let exact = if self.assistant_after_cost_state { None } else { self.exact_cost };
        let scale = exact.map_or(1.0, |exact| if estimate > 0.0 { exact / estimate } else { 0.0 });
        timeline.cost = exact.unwrap_or(estimate);
        timeline.cost_is_exact = exact.is_some();
        for (index, turn) in timeline.turns.iter_mut().enumerate() {
            turn.usage = turn_usage.get(&index).copied().unwrap_or_default();
            turn.cost = turn_cost.get(&index).copied().unwrap_or_default() * scale;
            turn.context = last.get(&index).map_or(0, |&(_, context)| context);
        }
        let mut files: Vec<(String, usize)> =
            self.file_edits.iter().map(|(path, &edits)| (path.clone(), edits)).collect();
        files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        timeline.files = files;
    }

    /// Counts a subagent transcript's tokens in the session. Feed it the file
    /// as it grows, like `consume`; `reset_subagent` before re-reading it.
    pub fn consume_subagent(&mut self, key: &str, data: &[u8]) {
        let subagent = self.subagents.entry(key.to_string()).or_default();
        subagent.pending.extend_from_slice(data);
        let Some(last_newline) = subagent.pending.iter().rposition(|&byte| byte == b'\n') else { return };
        let rest = subagent.pending.split_off(last_newline + 1);
        let complete = std::mem::replace(&mut subagent.pending, rest);
        for line in complete.split(|&byte| byte == b'\n') {
            let Ok(text) = std::str::from_utf8(line) else { continue };
            if !text.contains("\"type\":\"assistant\"") {
                continue;
            }
            let Ok(object) = serde_json::from_str::<Value>(text) else { continue };
            let Some(message) = object.get("message") else { continue };
            let (Some(id), Some(usage)) =
                (message.get("id").and_then(Value::as_str), message.get("usage").and_then(Value::as_object))
            else {
                continue;
            };
            let model = message.get("model").and_then(Value::as_str).map(str::to_string);
            subagent.messages.insert(id.to_string(), (Usage::from_json(usage), model));
        }
        let mut usage = Usage::default();
        let mut cost = 0.0;
        for (entry, model) in self.subagents.values().flat_map(|subagent| subagent.messages.values()) {
            usage.add(entry);
            cost += estimated_cost(entry, model.as_deref());
        }
        self.timeline.subagent_usage = usage;
        self.timeline.subagent_cost = cost;
        self.summarize();
    }

    /// Forgets what was read from subagent transcript `key` (it was rewritten).
    pub fn reset_subagent(&mut self, key: &str) {
        self.subagents.remove(key);
    }
}

fn timestamp(object: &Map<String, Value>) -> Option<f64> {
    object.get("timestamp").and_then(Value::as_str).and_then(parse_date)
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
mod tests {
    use super::*;

    fn line(value: Value) -> String {
        format!("{value}\n")
    }

    fn user(text: &str, time: &str) -> String {
        line(json!({"type": "user", "sessionId": "s1", "cwd": "/repo", "gitBranch": "main", "timestamp": time,
            "message": {"role": "user", "content": text}}))
    }

    fn assistant(id: &str, content: Value, time: &str) -> String {
        line(json!({"type": "assistant", "timestamp": time, "message": {"id": id, "model": "claude-sonnet-4-5",
            "content": content, "usage": {"input_tokens": 1000, "output_tokens": 100}}}))
    }

    fn bash(id: &str, command: &str) -> Value {
        json!({"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}})
    }

    #[test]
    fn turns_fold_repeated_tools_and_count_failures() {
        let mut text = user("fix the build", "2026-01-01T10:00:00Z");
        for (index, id) in ["a", "b", "c"].iter().enumerate() {
            text += &assistant(&format!("m{index}"), json!([bash(id, "make")]), "2026-01-01T10:00:05Z");
        }
        text += &line(json!({"type": "user", "timestamp": "2026-01-01T10:00:06Z", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "c", "is_error": true, "content": "boom"}]}}));
        text += &assistant(
            "m3",
            json!([{"type": "tool_use", "id": "d", "name": "Edit", "input": {"file_path": "/repo/a.rs"}},
                {"type": "text", "text": "  Done.  "}]),
            "2026-01-01T10:00:10.500Z",
        );
        let timeline = AgentTimeline::parse(&text);
        assert_eq!(timeline.session_id.as_deref(), Some("s1"));
        assert_eq!(timeline.branch.as_deref(), Some("main"));
        assert_eq!(timeline.models, vec!["claude-sonnet-4-5".to_string()]);
        let [turn] = timeline.turns.as_slice() else { panic!("one turn: {:?}", timeline.turns) };
        assert_eq!(turn.prompt, "fix the build");
        assert_eq!(turn.tools.len(), 2);
        assert_eq!((turn.tools[0].count, turn.tools[0].failures), (3, 1));
        assert!(turn.tools[0].is_loop());
        assert_eq!(turn.tools[1].file.as_deref(), Some("/repo/a.rs"));
        assert_eq!(turn.reply.as_deref(), Some("Done."));
        assert_eq!(turn.duration(), Some(10.5));
        assert_eq!(turn.usage.input, 4000);
        assert_eq!(
            timeline.serialize(1)["turns"][0]["tools"],
            json!([
                {"tool": "Bash", "summary": "make", "count": 3, "failures": 1},
                {"tool": "Edit", "summary": "/repo/a.rs", "count": 1, "failures": 0, "file": "/repo/a.rs"},
            ])
        );
        assert_eq!(turn.context, 1000);
        assert_eq!(timeline.files, vec![("/repo/a.rs".to_string(), 1)]);
        // Sonnet 4: $3/M input, output 5x.
        assert!((timeline.cost - 4.0 * (1000.0 + 500.0) * 3.0 / 1e6).abs() < 1e-12);
        assert!(!timeline.cost_is_exact);
        assert_eq!(timeline.loop_count(), 1);
        assert_eq!(timeline.tool_count(), 4);
    }

    #[test]
    fn commands_pastes_interrupts_and_noise() {
        let mut text = user("<command-name>/clear</command-name><command-args></command-args>", "2026-01-01T10:00:00Z");
        text += &user("<command-name>/review</command-name><command-args> 42 </command-args>", "2026-01-01T10:00:01Z");
        text += &assistant("m1", json!([{"type": "text", "text": "Looks fine"}]), "2026-01-01T10:00:02Z");
        text += &user("<system-reminder>ignore</system-reminder>", "2026-01-01T10:00:03Z");
        text += &user("look <pasted_content id=\"x\">a\nb\nc\n</pasted_content> here", "2026-01-01T10:00:04Z");
        text += &user("[Request interrupted by user]", "2026-01-01T10:00:05Z");
        text += &line(json!({"type": "user", "isCompactSummary": true, "message": {"content": "summary"}}));
        text += &line(json!({"type": "user", "isMeta": true, "message": {"content": "meta"}}));
        text += &line(json!({"type": "user", "isSidechain": true, "message": {"content": "side"}}));
        let timeline = AgentTimeline::parse(&text);
        let kinds: Vec<(TurnKind, &str, bool)> =
            timeline.turns.iter().map(|turn| (turn.kind, turn.prompt.as_str(), turn.interrupted)).collect();
        assert_eq!(
            kinds,
            vec![
                (TurnKind::Command, "/review 42", false),
                (TurnKind::Prompt, "look [pasted 3 lines] here", true),
                (TurnKind::Compacted, "Continued after compacting the context", false),
            ]
        );
    }

    #[test]
    fn exact_cost_scales_turns_until_new_requests() {
        let mut text = user("one", "2026-01-01T10:00:00Z");
        text += &assistant("m1", json!([]), "2026-01-01T10:00:01Z");
        text += &line(json!({"type": "cost-state", "totalCostUSD": 1.5}));
        let timeline = AgentTimeline::parse(&text);
        assert!(timeline.cost_is_exact);
        assert_eq!(timeline.cost, 1.5);
        assert!((timeline.turns[0].cost - 1.5).abs() < 1e-12);
        text += &assistant("m2", json!([]), "2026-01-01T10:00:02Z");
        let timeline = AgentTimeline::parse(&text);
        assert!(!timeline.cost_is_exact);
    }

    #[test]
    fn repeated_message_lines_count_once_and_split_lines_wait() {
        let mut parser = TimelineParser::default();
        let first = assistant("m1", json!([{"type": "text", "text": "a"}]), "2026-01-01T10:00:00Z");
        let again = assistant("m1", json!([bash("t1", "ls")]), "2026-01-01T10:00:01Z");
        let (head, tail) = again.split_at(20);
        parser.consume(first.as_bytes());
        parser.consume(head.as_bytes());
        assert_eq!(parser.timeline().tool_count(), 0);
        parser.consume(tail.as_bytes());
        assert_eq!(parser.timeline().usage.input, 1000);
        assert_eq!(parser.timeline().tool_count(), 1);
        assert_eq!(parser.timeline().turns[0].reply.as_deref(), Some("a"));
    }

    #[test]
    fn tool_summaries() {
        let input = |value: Value| value.as_object().cloned().unwrap();
        let grep = Tool::new("Grep", &input(json!({"pattern": "foo", "path": "src"})));
        assert_eq!(grep.summary, "foo  in src");
        let other = Tool::new("mcp__x", &input(json!({"b": "second", "a": "", "c": 3})));
        assert_eq!(other.summary, "second");
        let long = Tool::new("Bash", &input(json!({"command": format!("{}\nnext", "x".repeat(300))})));
        assert_eq!(long.summary.chars().count(), 240);
        assert!(long.summary.ends_with('…'));
        assert_eq!(Tool::new("Read", &input(json!({"file_path": "/a"}))).file, None);
    }

    #[test]
    fn serialize_keeps_the_last_turns() {
        let mut text = String::new();
        for index in 0..3 {
            text += &user(&format!("p{index}"), "2026-01-01T10:00:00Z");
        }
        let reply = AgentTimeline::parse(&text).serialize(2);
        assert_eq!(reply["prompts"], json!(3));
        assert_eq!(reply["start"], json!("2026-01-01T10:00:00Z"));
        let prompts: Vec<&Value> = reply["turns"].as_array().unwrap().iter().map(|turn| &turn["prompt"]).collect();
        assert_eq!(prompts, vec![&json!("p1"), &json!("p2")]);
        assert_eq!(reply["turns"][0]["kind"], json!("prompt"));
    }

    #[test]
    fn iso_dates() {
        assert_eq!(iso_date(1_000_000_000.25), "2001-09-09T01:46:40Z");
        assert_eq!(iso_date(0.0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_date(-1.0), "1969-12-31T23:59:59Z");
        assert_eq!(iso_date(parse_date("2024-02-29T23:00:00Z").unwrap()), "2024-02-29T23:00:00Z");
    }

    #[test]
    fn store_reads_appended_lines_and_subagents() {
        let dir = std::env::temp_dir().join(format!("boo-timeline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("s1/subagents")).unwrap();
        let path = dir.join("s1.jsonl");
        std::fs::write(&path, user("one", "2026-01-01T10:00:00Z")).unwrap();
        let mut store = TimelineStore::default();
        assert_eq!(store.load(&path).unwrap().turns.len(), 1);
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut file, user("two", "2026-01-01T10:01:00Z").as_bytes()).unwrap();
        std::fs::write(dir.join("s1/subagents/agent-a.jsonl"), assistant("x", json!([]), "2026-01-01T10:01:00Z"))
            .unwrap();
        let timeline = store.load(&path).unwrap();
        assert_eq!(timeline.turns.len(), 2);
        assert_eq!(timeline.subagent_usage.input, 1000);
        // Rewritten shorter: read again from the start.
        std::fs::write(&path, user("x", "2026-01-01T10:00:00Z")).unwrap();
        assert_eq!(store.load(&path).unwrap().turns[0].prompt, "x");
        assert!(store.load(&dir.join("missing.jsonl")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
