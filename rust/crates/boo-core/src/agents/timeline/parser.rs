//! Incremental transcript parsing: one `TimelineParser` per transcript.

use super::*;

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
    pub(super) timeline: AgentTimeline,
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
