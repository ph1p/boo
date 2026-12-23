//! Pure model of the agent windows: control replies parsed into structs, and
//! the labels, numbers and diff rows the views draw. Nothing here touches the
//! host, git or the UI, so all of it is unit-tested.

use std::collections::{HashSet, VecDeque};

use boo_core::agents::catalog::Catalog;
use boo_core::agents::crew::AgentCrew;
use boo_core::agents::inbox::AgentInbox;
use boo_core::agents::timeline::{AgentTimeline, Turn, TurnKind};
use boo_core::review::{FileDiff, FileStatus, LineKind};
use boo_plugin::serde_json::{Map, Value};
use boo_plugin::style::Icon;

/// A control reply (`boo_ipc::Message`).
pub type Reply = Map<String, Value>;

fn text(map: &Reply, key: &str) -> Option<String> {
    map.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

fn number(map: &Reply, key: &str) -> f64 {
    map.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn flag(map: &Reply, key: &str) -> bool {
    map.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn objects<'a>(map: &'a Reply, key: &str) -> impl Iterator<Item = &'a Reply> {
    map.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object)
}

/// The error of a failed reply, with its hint; None when it succeeded.
pub fn reply_error(reply: &Reply) -> Option<String> {
    if reply.get("ok").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let mut message = text(reply, "error").unwrap_or_else(|| "The command failed.".to_string());
    if let Some(hint) = text(reply, "hint").filter(|hint| !message.contains(hint.as_str())) {
        message.push(' ');
        message.push_str(&hint);
    }
    Some(message)
}

/// How a row is colored; the view maps it to a theme color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Muted,
    Warning,
    Error,
    Success,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentState {
    Working,
    NeedsInput,
    Done,
    Error,
}

impl AgentState {
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "working" => AgentState::Working,
            "needs-input" => AgentState::NeedsInput,
            "done" => AgentState::Done,
            "error" => AgentState::Error,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            AgentState::Working => "working",
            AgentState::NeedsInput => "needs input",
            AgentState::Done => "done",
            AgentState::Error => "error",
        }
    }

    /// The word on the state badge of an agent row.
    pub fn badge(self) -> &'static str {
        match self {
            AgentState::Working => "Working",
            AgentState::NeedsInput => "Waiting",
            AgentState::Done => "Done",
            AgentState::Error => "Error",
        }
    }
}

/// One `agent_inbox` row.
#[derive(Clone, Debug, PartialEq)]
pub struct InboxItem {
    pub tab_id: String,
    /// The crew handle (`t3`), when the backend adds one.
    pub handle: Option<String>,
    /// The handle of the agent that started this one, for a crew helper.
    pub parent: Option<String>,
    /// The task name the crew gave the agent, else its cleaned tab title.
    pub task: Option<String>,
    pub agent: String,
    pub state: AgentState,
    /// Waiting for the user, or done and not seen yet.
    pub attention: bool,
    pub message: Option<String>,
    pub reply: Option<String>,
    pub tool: Option<String>,
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    /// Unix seconds.
    pub updated_at: f64,
    /// When the session was first reported (Unix seconds); its runtime counts
    /// from here.
    pub started_at: f64,
}

impl InboxItem {
    fn parse(row: &Reply) -> Option<Self> {
        Some(InboxItem {
            tab_id: text(row, "tab_id")?,
            handle: text(row, "handle"),
            parent: text(row, "parent"),
            task: text(row, "name"),
            agent: text(row, "agent").unwrap_or_else(|| "agent".to_string()),
            state: AgentState::parse(row.get("state")?.as_str()?)?,
            attention: flag(row, "attention"),
            message: text(row, "message"),
            reply: text(row, "reply"),
            tool: text(row, "tool"),
            session_id: text(row, "session_id"),
            cwd: text(row, "cwd"),
            updated_at: number(row, "updated_at"),
            started_at: started_at(row),
        })
    }

    /// "Claude", "Codex", or the agent name capitalized.
    pub fn name(&self) -> String {
        AgentInbox::display_name(&self.agent)
    }

    /// The inbox summary: "Claude needs your input"; `short`
    /// leaves out the agent's message.
    pub fn summary(&self, short: bool) -> String {
        let name = self.name();
        if let (false, Some(message)) = (short, self.message.as_deref()) {
            return if message.starts_with(&name) { message.to_string() } else { format!("{name}: {message}") };
        }
        match self.state {
            AgentState::Working => match &self.tool {
                Some(tool) => format!("{name} is working ({tool})"),
                None => format!("{name} is working"),
            },
            AgentState::NeedsInput => format!("{name} needs your input"),
            AgentState::Done => format!("{name} is done"),
            AgentState::Error => format!("{name} stopped with an error"),
        }
    }

    /// The status bar colors: a done agent stays green until it was seen.
    pub fn tone(&self) -> Tone {
        match self.state {
            AgentState::NeedsInput => Tone::Warning,
            AgentState::Error => Tone::Error,
            AgentState::Done if self.attention => Tone::Success,
            AgentState::Done => Tone::Muted,
            AgentState::Working => Tone::Normal,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inbox {
    pub attention: usize,
    pub items: Vec<InboxItem>,
    /// Each crew's board of cards, from the same reply.
    pub boards: Vec<CrewBoard>,
}

/// A crew's board: the cards its lead added, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CrewBoard {
    pub lead: String,
    pub lead_label: String,
    /// The crew file the lead was started from, if any.
    pub crew: Option<String>,
    pub complete: bool,
    pub cards: Vec<BoardCard>,
}

/// One card on a board.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoardCard {
    pub id: u64,
    pub title: String,
    pub owner: Option<String>,
    /// todo, doing, review, done, blocked or question.
    pub state: String,
    pub after: Vec<u64>,
    /// Every card it waits for is done.
    pub ready: bool,
    /// The tab of the member that worked on it, and that tab's handle.
    pub member: Option<String>,
    pub member_handle: Option<String>,
    pub note: Option<String>,
}

impl CrewBoard {
    pub fn parse(map: &Reply) -> Option<CrewBoard> {
        Some(CrewBoard {
            lead: text(map, "lead")?,
            lead_label: text(map, "lead_label").unwrap_or_default(),
            crew: text(map, "crew"),
            complete: flag(map, "complete"),
            cards: objects(map, "cards").filter_map(BoardCard::parse).collect(),
        })
    }

    /// The section title: "Crew app · po" for a crew's lead, else
    /// "Board · po"; "· complete" once every card is done.
    pub fn title(&self) -> String {
        let mut title = match &self.crew {
            Some(crew) => format!("Crew {crew} \u{b7} {}", self.lead_label),
            None => format!("Board \u{b7} {}", self.lead_label),
        };
        if self.complete {
            title.push_str(" \u{b7} complete");
        }
        title
    }

    /// How many cards are done, for the section's count.
    pub fn done_count(&self) -> usize {
        self.cards.iter().filter(|card| card.state == "done").count()
    }
}

impl BoardCard {
    pub fn parse(map: &Reply) -> Option<BoardCard> {
        let after = map.get("after").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64);
        Some(BoardCard {
            id: map.get("id").and_then(Value::as_u64)?,
            title: text(map, "title").unwrap_or_default(),
            owner: text(map, "owner"),
            state: text(map, "state").unwrap_or_else(|| "todo".into()),
            after: after.collect(),
            ready: flag(map, "ready"),
            member: text(map, "member"),
            member_handle: text(map, "member_handle"),
            note: text(map, "note"),
        })
    }

    /// The state as a row shows it: a todo card that still waits for others says so.
    pub fn state_label(&self) -> &str {
        if self.state == "todo" && !self.ready {
            "waits"
        } else {
            &self.state
        }
    }

    /// The row's icon and tone for its state.
    pub fn look(&self) -> (Icon, Tone) {
        match self.state.as_str() {
            "doing" => (Icon::CircleDot, Tone::Normal),
            "review" | "question" => (Icon::CircleHelp, Tone::Warning),
            "done" => (Icon::CircleCheck, Tone::Success),
            "blocked" => (Icon::CircleX, Tone::Error),
            _ => (Icon::Circle, Tone::Muted),
        }
    }

    /// The row's right side: who owns it, what it waits for, its state.
    pub fn detail(&self) -> String {
        let mut parts = Vec::new();
        if let Some(who) = self.member_handle.as_ref().or(self.owner.as_ref()) {
            parts.push(who.clone());
        }
        if !self.after.is_empty() && self.state != "done" {
            let after: Vec<String> = self.after.iter().map(|id| format!("#{id}")).collect();
            parts.push(format!("after {}", after.join(", ")));
        }
        parts.push(self.state_label().to_string());
        parts.join(" \u{b7} ")
    }
}

impl Inbox {
    pub fn parse(reply: &Reply) -> Result<Inbox, String> {
        if let Some(error) = reply_error(reply) {
            return Err(error);
        }
        let items: Vec<InboxItem> = objects(reply, "items").filter_map(InboxItem::parse).collect();
        let counted = items.iter().filter(|item| item.attention).count();
        let attention = reply.get("attention").and_then(Value::as_u64).map_or(counted, |n| n as usize);
        let boards = objects(reply, "boards").filter_map(CrewBoard::parse).collect();
        Ok(Inbox { attention, items, boards })
    }

    pub fn item(&self, tab_id: &str) -> Option<&InboxItem> {
        self.items.iter().find(|item| item.tab_id == tab_id)
    }

    /// The status segment label and color; None hides the segment.
    pub fn status_label(&self) -> Option<(String, Tone)> {
        if self.items.is_empty() {
            return None;
        }
        let waiting: Vec<&InboxItem> = self.items.iter().filter(|item| item.attention).collect();
        let urgent = |items: &[&InboxItem]| {
            let has = |state| items.iter().any(|item| item.state == state);
            if has(AgentState::NeedsInput) {
                Tone::Warning
            } else if has(AgentState::Error) {
                Tone::Error
            } else if has(AgentState::Done) {
                Tone::Success
            } else {
                Tone::Normal
            }
        };
        Some(match waiting.as_slice() {
            [one] => (one.summary(true), one.tone()),
            [] if self.items.len() == 1 => ("1 agent".to_string(), Tone::Muted),
            [] => (format!("{} agents", self.items.len()), Tone::Muted),
            many => (format!("{} agents waiting", many.len()), urgent(many)),
        })
    }
}

/// The `agent` object Swift's app layout adds to an agent's tab.
#[derive(Clone, Debug, PartialEq)]
pub struct TabAgent {
    pub agent: String,
    pub state: Option<AgentState>,
    pub message: Option<String>,
    pub tool: Option<String>,
    pub owned: bool,
    pub updated_at: f64,
    pub started_at: f64,
}

/// One tab of `get_layout {scope: "app"}`, with where it lives.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutTab {
    pub tab_id: String,
    pub title: String,
    pub kind: String,
    pub cwd: Option<String>,
    pub process: Option<String>,
    pub workspace_id: String,
    pub workspace: String,
    pub folder: String,
    /// Index of the window, front first as the backend lists them.
    pub window: usize,
    pub agent: Option<TabAgent>,
}

/// `started_at`, or `updated_at` from a backend that sends no start.
fn started_at(row: &Reply) -> f64 {
    row.get("started_at").and_then(Value::as_f64).unwrap_or_else(|| number(row, "updated_at"))
}

pub fn parse_layout(reply: &Reply) -> Result<Vec<LayoutTab>, String> {
    if let Some(error) = reply_error(reply) {
        return Err(error);
    }
    let mut tabs = Vec::new();
    for (window, win) in objects(reply, "windows").enumerate() {
        for ws in objects(win, "workspaces") {
            let workspace_id = text(ws, "id").unwrap_or_default();
            let workspace = text(ws, "name").unwrap_or_default();
            let folder = text(ws, "folder").unwrap_or_default();
            for pane in objects(ws, "panes") {
                for tab in objects(pane, "tabs") {
                    let Some(tab_id) = text(tab, "id") else { continue };
                    let agent = tab.get("agent").and_then(Value::as_object).map(|agent| TabAgent {
                        agent: text(agent, "agent").unwrap_or_else(|| "agent".to_string()),
                        state: agent.get("state").and_then(Value::as_str).and_then(AgentState::parse),
                        message: text(agent, "message"),
                        tool: text(agent, "tool"),
                        owned: flag(agent, "owned"),
                        updated_at: number(agent, "updated_at"),
                        started_at: started_at(agent),
                    });
                    tabs.push(LayoutTab {
                        tab_id,
                        title: text(tab, "title").unwrap_or_default(),
                        kind: text(tab, "type").unwrap_or_else(|| "terminal".to_string()),
                        cwd: text(tab, "cwd"),
                        process: text(tab, "process"),
                        workspace_id: workspace_id.clone(),
                        workspace: workspace.clone(),
                        folder: folder.clone(),
                        window,
                        agent,
                    });
                }
            }
        }
    }
    Ok(tabs)
}

/// An agent with the workspace it runs in, for the sidebar list.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentRow {
    pub item: InboxItem,
    pub workspace: Option<String>,
    pub folder: Option<String>,
    pub title: Option<String>,
    pub window: Option<usize>,
    pub owned: bool,
    /// How many helpers deep: 0 for an agent nobody in the list started.
    pub depth: usize,
    /// The last helper of its parent, so its tree line ends here.
    pub last: bool,
    /// Its helpers follow it, so a tree line leaves its icon.
    pub helpers: bool,
}

impl AgentRow {
    /// The drawer label: "workspace — summary".
    pub fn label(&self) -> String {
        match &self.workspace {
            Some(workspace) => format!("{workspace} \u{2014} {}", self.item.summary(true)),
            None => self.item.summary(true),
        }
    }

    /// The row's first line: the agent's task, from its crew name, else
    /// its tab title (without status glyphs like Claude's `✳`), else the
    /// harness name. A name that only names the harness, the shell or the
    /// folder says nothing more.
    pub fn headline(&self) -> String {
        [self.item.task.as_deref(), self.title.as_deref()]
            .into_iter()
            .flatten()
            .find_map(|raw| self.task_in(raw))
            .unwrap_or_else(|| self.item.name())
    }

    /// `raw` as a task, or `None` when it only names the harness, the shell,
    /// a path or the project.
    fn task_in(&self, raw: &str) -> Option<String> {
        let name = self.item.name();
        let raw = raw.trim();
        let path = raw.starts_with('/') || raw.starts_with('~');
        let title = raw.trim_start_matches(|character: char| !character.is_alphanumeric()).trim();
        let generic = |word: &str| title.eq_ignore_ascii_case(word);
        let says_nothing = title.is_empty()
            || generic(&name)
            || generic(&self.item.agent)
            || generic(&format!("{name} Code"))
            || generic("shell")
            || AgentCrew::is_launch_line(title, &self.item.agent)
            || self.project().is_some_and(|project| generic(&project))
            || path;
        (!says_nothing).then(|| title.to_string())
    }

    /// The row's second line after the state word: the agent's last
    /// message (its question while it waits, else its last reply), first
    /// line only; without one, when it last changed.
    pub fn last_line(&self, now: f64) -> String {
        let asks = matches!(self.item.state, AgentState::NeedsInput | AgentState::Error);
        let (first, second) =
            if asks { (&self.item.message, &self.item.reply) } else { (&self.item.reply, &self.item.message) };
        let line = [first, second]
            .into_iter()
            .flatten()
            .find_map(|text| text.lines().map(str::trim).find(|line| !line.is_empty()))
            .map(|line| line.trim_start_matches(['#', '*', '>', '-', ' ']).trim_end_matches(['*', ' ']).to_string());
        match line {
            Some(line) if !line.is_empty() => line,
            _ if self.item.updated_at > 0.0 => relative_time(now, self.item.updated_at),
            _ => String::new(),
        }
    }

    /// The project the agent works in: the last folder of its tab, else of
    /// its working directory, else its workspace.
    pub fn project(&self) -> Option<String> {
        let folder = |path: &str| {
            let trimmed = path.trim_end_matches('/');
            trimmed.rsplit('/').next().filter(|name| !name.is_empty()).map(str::to_string)
        };
        self.folder
            .as_deref()
            .and_then(folder)
            .or_else(|| self.item.cwd.as_deref().and_then(folder))
            .or_else(|| self.workspace.clone())
    }
}

/// `rows` by workspace, in the order each workspace first shows up. A
/// helper stays under the agent that started it, in that agent's group.
pub fn by_workspace(rows: &[AgentRow]) -> Vec<(Option<&str>, Vec<&AgentRow>)> {
    let mut groups: Vec<(Option<&str>, Vec<&AgentRow>)> = Vec::new();
    let mut current = 0;
    for row in rows {
        if row.depth == 0 || groups.is_empty() {
            let workspace = row.workspace.as_deref();
            current = match groups.iter().position(|(name, _)| *name == workspace) {
                Some(index) => index,
                None => {
                    groups.push((workspace, Vec::new()));
                    groups.len() - 1
                }
            };
        }
        groups[current].1.push(row);
    }
    groups
}

/// How many agents wait for the user.
pub fn waiting_count(rows: &[AgentRow]) -> usize {
    rows.iter().filter(|row| row.item.state == AgentState::NeedsInput).count()
}

/// The one-line count over an agent list: "3 agents · 1 waiting"; empty
/// with no agents.
pub fn crew_summary(rows: &[AgentRow]) -> String {
    let count = rows.len();
    if count == 0 {
        return String::new();
    }
    let agents = format!("{count} agent{}", if count == 1 { "" } else { "s" });
    match waiting_count(rows) {
        0 => agents,
        waiting => format!("{agents} \u{b7} {waiting} waiting"),
    }
}

/// Every agent: inbox rows joined with their tab, plus agents only the
/// layout reports. In layout order, so a row stays put when its agent starts
/// or stops working; rows the layout lacks go last.
pub fn agent_rows(inbox: &Inbox, tabs: &[LayoutTab]) -> Vec<AgentRow> {
    let order: std::collections::HashMap<&str, usize> =
        tabs.iter().enumerate().map(|(index, tab)| (tab.tab_id.as_str(), index)).collect();
    let mut rows: Vec<AgentRow> = inbox
        .items
        .iter()
        .map(|item| {
            let tab = order.get(item.tab_id.as_str()).map(|&index| &tabs[index]);
            AgentRow {
                item: item.clone(),
                workspace: tab.map(|tab| tab.workspace.clone()).filter(|w| !w.is_empty()),
                folder: tab.map(|tab| tab.folder.clone()).filter(|f| !f.is_empty()),
                title: tab.map(|tab| tab.title.clone()).filter(|t| !t.is_empty()),
                window: tab.map(|tab| tab.window),
                owned: tab.and_then(|tab| tab.agent.as_ref()).is_some_and(|agent| agent.owned),
                depth: 0,
                last: false,
                helpers: false,
            }
        })
        .collect();
    for tab in tabs {
        let Some(agent) = &tab.agent else { continue };
        if rows.iter().any(|row| row.item.tab_id == tab.tab_id) {
            continue;
        }
        let Some(state) = agent.state else { continue };
        rows.push(AgentRow {
            item: InboxItem {
                tab_id: tab.tab_id.clone(),
                handle: None,
                parent: None,
                task: None,
                agent: agent.agent.clone(),
                state,
                attention: state == AgentState::NeedsInput,
                message: agent.message.clone(),
                reply: None,
                tool: agent.tool.clone(),
                session_id: None,
                cwd: tab.cwd.clone(),
                updated_at: agent.updated_at,
                started_at: agent.started_at,
            },
            workspace: Some(tab.workspace.clone()).filter(|w| !w.is_empty()),
            folder: Some(tab.folder.clone()).filter(|f| !f.is_empty()),
            title: Some(tab.title.clone()).filter(|t| !t.is_empty()),
            window: Some(tab.window),
            owned: agent.owned,
            depth: 0,
            last: false,
            helpers: false,
        });
    }
    rows.sort_by_key(|row| order.get(row.item.tab_id.as_str()).copied().unwrap_or(usize::MAX));
    nest(rows)
}

/// Puts each helper right under the agent that started it, in the order
/// `rows` has them, and marks how deep it sits. An agent whose parent is
/// not listed stays at the top level.
fn nest(rows: Vec<AgentRow>) -> Vec<AgentRow> {
    let handles: Vec<Option<&str>> = rows.iter().map(|row| row.item.handle.as_deref()).collect();
    let parent_of = |row: &AgentRow| {
        let parent = row.item.parent.as_deref()?;
        handles.iter().position(|handle| *handle == Some(parent))
    };
    let parents: Vec<Option<usize>> = rows.iter().map(parent_of).collect();
    // Each row's place: index, depth, last child, has helpers.
    type Place = (usize, usize, bool, bool);
    let mut order: Vec<Place> = Vec::with_capacity(rows.len());
    let mut placed = vec![false; rows.len()];
    // Depth-first from each root; `placed` stops a parent loop.
    fn visit(
        at: usize,
        depth: usize,
        last: bool,
        parents: &[Option<usize>],
        placed: &mut [bool],
        order: &mut Vec<Place>,
    ) {
        if placed[at] {
            return;
        }
        placed[at] = true;
        let children: Vec<usize> = (0..parents.len()).filter(|&i| parents[i] == Some(at) && !placed[i]).collect();
        order.push((at, depth, last, !children.is_empty()));
        for (n, &child) in children.iter().enumerate() {
            visit(child, depth + 1, n + 1 == children.len(), parents, placed, order);
        }
    }
    for root in 0..rows.len() {
        if parents[root].is_none() {
            visit(root, 0, false, &parents, &mut placed, &mut order);
        }
    }
    // Rows caught in a parent loop: at the top level.
    for rest in 0..rows.len() {
        visit(rest, 0, false, &parents, &mut placed, &mut order);
    }
    let mut rows: Vec<Option<AgentRow>> = rows.into_iter().map(Some).collect();
    order
        .into_iter()
        .filter_map(|(at, depth, last, helpers)| {
            let mut row = rows[at].take()?;
            row.depth = depth;
            row.last = last;
            row.helpers = helpers;
            Some(row)
        })
        .collect()
}

/// A workspace whose changes the review may show, with the tab its line
/// comments go to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskCandidate {
    pub tab_id: String,
    pub workspace_id: String,
    pub workspace: String,
    pub folder: String,
    pub agent: Option<String>,
}

/// One candidate per workspace with a folder; the tab is its agent's tab
/// when the inbox knows one, else its first terminal tab.
pub fn task_candidates(tabs: &[LayoutTab], inbox: &Inbox) -> Vec<TaskCandidate> {
    let mut seen = HashSet::new();
    let mut out: Vec<TaskCandidate> = Vec::new();
    for tab in tabs.iter().filter(|tab| tab.kind == "terminal" && !tab.folder.is_empty()) {
        let item = inbox.item(&tab.tab_id);
        if let Some(existing) = out.iter_mut().find(|c| c.workspace_id == tab.workspace_id) {
            if existing.agent.is_none() && item.is_some() {
                existing.tab_id = tab.tab_id.clone();
                existing.agent = item.map(InboxItem::name);
            }
            continue;
        }
        if !seen.insert(tab.workspace_id.clone()) {
            continue;
        }
        out.push(TaskCandidate {
            tab_id: tab.tab_id.clone(),
            workspace_id: tab.workspace_id.clone(),
            workspace: tab.workspace.clone(),
            folder: tab.folder.clone(),
            agent: item.map(InboxItem::name),
        });
    }
    out
}

/// One `wait_for_events` event.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentEvent {
    pub seq: u64,
    pub kind: String,
    /// Unix seconds.
    pub time: f64,
    pub tab_id: Option<String>,
    pub agent: Option<String>,
    pub state: Option<String>,
    pub previous: Option<String>,
    pub message: Option<String>,
    pub tool: Option<String>,
    pub name: Option<String>,
    pub branch: Option<String>,
    pub cmd: Option<String>,
    pub outcome: Option<String>,
    /// `approval_resolved` names the tabs it was about.
    pub tab_ids: Vec<String>,
}

impl AgentEvent {
    fn parse(row: &Reply) -> Option<Self> {
        Some(AgentEvent {
            seq: row.get("seq")?.as_u64()?,
            kind: text(row, "type")?,
            time: number(row, "time"),
            tab_id: text(row, "tab_id"),
            agent: text(row, "agent"),
            state: text(row, "state"),
            previous: text(row, "previous"),
            message: text(row, "message"),
            tool: text(row, "tool"),
            name: text(row, "name"),
            branch: text(row, "branch"),
            cmd: text(row, "cmd"),
            outcome: text(row, "outcome"),
            tab_ids: row
                .get("tab_ids")
                .and_then(Value::as_array)
                .map(|ids| ids.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default(),
        })
    }

    pub fn concerns(&self, tab_id: &str) -> bool {
        self.tab_id.as_deref() == Some(tab_id) || self.tab_ids.iter().any(|id| id == tab_id)
    }

    /// One line for the event lane.
    pub fn describe(&self) -> String {
        let state = |raw: Option<&str>| match raw.and_then(AgentState::parse) {
            Some(state) => state.label().to_string(),
            None => raw.unwrap_or("?").to_string(),
        };
        match self.kind.as_str() {
            "task_spawned" => {
                let name = self.name.as_deref().or(self.branch.as_deref()).unwrap_or("task");
                format!("started {name}")
            }
            "state_changed" => {
                let mut line = match &self.previous {
                    Some(previous) => format!("{} \u{2192} {}", state(Some(previous)), state(self.state.as_deref())),
                    None => state(self.state.as_deref()),
                };
                if let Some(detail) = self.message.as_deref().or(self.tool.as_deref()) {
                    line.push_str(": ");
                    line.push_str(detail);
                }
                line
            }
            "task_finished" => "finished".to_string(),
            "pane_closed" => "closed".to_string(),
            "approval_resolved" => format!(
                "{} {}",
                self.cmd.as_deref().unwrap_or("approval"),
                self.outcome.as_deref().unwrap_or("resolved")
            ),
            other => other.replace('_', " "),
        }
    }

    pub fn tone(&self) -> Tone {
        match (self.kind.as_str(), self.state.as_deref().and_then(AgentState::parse)) {
            ("state_changed", Some(state)) => match state {
                AgentState::NeedsInput => Tone::Warning,
                AgentState::Error => Tone::Error,
                AgentState::Done => Tone::Success,
                AgentState::Working => Tone::Normal,
            },
            ("approval_resolved", _) if self.outcome.as_deref() != Some("approved") => Tone::Warning,
            _ => Tone::Muted,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EventBatch {
    pub seq: u64,
    /// Events between `since` and the oldest one kept were dropped.
    pub missed: bool,
    pub events: Vec<AgentEvent>,
}

pub fn parse_events(reply: &Reply) -> Result<EventBatch, String> {
    if let Some(error) = reply_error(reply) {
        return Err(error);
    }
    Ok(EventBatch {
        seq: reply.get("seq").and_then(Value::as_u64).unwrap_or(0),
        missed: flag(reply, "missed"),
        events: objects(reply, "events").filter_map(AgentEvent::parse).collect(),
    })
}

/// The events read so far, newest last, at most `limit`.
#[derive(Clone, Debug)]
pub struct EventLog {
    pub since: u64,
    pub missed: bool,
    events: VecDeque<AgentEvent>,
    limit: usize,
}

impl EventLog {
    pub fn new(limit: usize) -> Self {
        EventLog { since: 0, missed: false, events: VecDeque::new(), limit }
    }

    pub fn absorb(&mut self, batch: EventBatch) {
        self.missed |= batch.missed;
        for event in batch.events {
            if event.seq <= self.since {
                continue;
            }
            self.events.push_back(event);
            if self.events.len() > self.limit {
                self.events.pop_front();
            }
        }
        self.since = self.since.max(batch.seq);
    }

    pub fn events(&self) -> impl DoubleEndedIterator<Item = &AgentEvent> {
        self.events.iter()
    }

    pub fn for_tab<'a>(&'a self, tab_id: &'a str) -> impl DoubleEndedIterator<Item = &'a AgentEvent> + 'a {
        self.events.iter().filter(move |event| event.concerns(tab_id))
    }
}

/// "opus-4" for "claude-opus-4".
pub fn short_model(model: &str) -> &str {
    model.strip_prefix("claude-").unwrap_or(model)
}

/// 950, "12.3k", "1.2M".
pub fn format_tokens(count: u64) -> String {
    match count {
        0..=999 => count.to_string(),
        1_000..=999_999 => format!("{:.1}k", count as f64 / 1_000.0),
        _ => format!("{:.1}M", count as f64 / 1_000_000.0),
    }
}

/// "8s", "4m 05s", "1h 02m".
pub fn format_duration(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    match total {
        0..=59 => format!("{total}s"),
        60..=3599 => format!("{}m {:02}s", total / 60, total % 60),
        _ => format!("{}h {:02}m", total / 3600, total % 3600 / 60),
    }
}

/// "now", "5m ago", "3h ago", "2d ago".
pub fn relative_time(now: f64, then: f64) -> String {
    let ago = (now - then).max(0.0) as u64;
    match ago {
        0..=29 => "now".to_string(),
        30..=3599 => format!("{}m ago", (ago / 60).max(1)),
        3600..=86_399 => format!("{}h ago", ago / 3600),
        _ => format!("{}d ago", ago / 86_400),
    }
}

/// The header line under the title: model · branch · started.
pub fn timeline_subtitle(timeline: &AgentTimeline, label: &str, now: f64) -> String {
    let mut parts = vec![label.to_string()];
    if let Some(model) = timeline.models.last() {
        parts.push(short_model(model).to_string());
    }
    if let Some(branch) = &timeline.branch {
        parts.push(branch.clone());
    }
    if let Some(start) = timeline.start {
        parts.push(format!("started {}", relative_time(now, start)));
    }
    parts.retain(|part| !part.is_empty());
    parts.join(" \u{00B7} ")
}

/// "340k in · 12.3k out".
pub fn timeline_totals(timeline: &AgentTimeline) -> String {
    let usage = &timeline.usage;
    let input = usage.input + usage.cache_read + usage.cache_write();
    format!("{} in \u{00B7} {} out", format_tokens(input), format_tokens(usage.output))
}

/// "3 tools · 1m 02s · 2.1k out · context 80.0k".
pub fn turn_meta(turn: &Turn) -> String {
    let tools = turn.tool_count();
    let mut parts = vec![format!("{tools} tool{}", if tools == 1 { "" } else { "s" })];
    if let Some(duration) = turn.duration().filter(|d| *d > 0.0) {
        parts.push(format_duration(duration));
    }
    if turn.usage.output > 0 {
        parts.push(format!("{} out", format_tokens(turn.usage.output)));
    }
    if turn.context > 0 {
        parts.push(format!("context {}", format_tokens(turn.context)));
    }
    parts.join(" \u{00B7} ")
}

pub fn turn_icon(kind: TurnKind) -> Icon {
    match kind {
        TurnKind::Prompt => Icon::ChevronRight,
        TurnKind::Command => Icon::Terminal,
        TurnKind::Compacted => Icon::RefreshCw,
    }
}

pub fn turn_has_loop(turn: &Turn) -> bool {
    turn.tools.iter().any(|tool| tool.is_loop())
}

pub fn turn_failures(turn: &Turn) -> usize {
    turn.tools.iter().map(|tool| tool.failures).sum()
}

/// The turns to list, newest first; `problems_only` keeps loops and failures.
pub fn visible_turns(timeline: &AgentTimeline, problems_only: bool) -> Vec<&Turn> {
    timeline
        .turns
        .iter()
        .rev()
        .filter(|turn| !problems_only || turn_has_loop(turn) || turn_failures(turn) > 0)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Hunk,
    Context,
    Added,
    Removed,
}

/// One drawn line of a unified diff with its old and new line numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: RowKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

/// The old and new start lines of `@@ -12,5 +14,7 @@ fn x`.
pub fn hunk_starts(header: &str) -> Option<(u32, u32)> {
    let mut parts = header.trim_start_matches('@').split_whitespace();
    let start =
        |part: Option<&str>, sign: char| -> Option<u32> { part?.strip_prefix(sign)?.split(',').next()?.parse().ok() };
    let old = start(parts.next(), '-')?;
    let new = start(parts.next(), '+')?;
    Some((old, new))
}

/// `("@@ -1,2 +1,3 @@", "fn main()")`: the range and the enclosing scope.
pub fn split_hunk_header(header: &str) -> (&str, &str) {
    let Some(rest) = header.strip_prefix("@@") else { return (header, "") };
    match rest.find("@@") {
        Some(end) => {
            let cut = 2 + end + 2;
            (&header[..cut], header[cut..].trim())
        }
        None => (header, ""),
    }
}

/// The rows of a file's diff: a header row per hunk, then its lines.
pub fn diff_rows(file: &FileDiff) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    for hunk in &file.hunks {
        let (mut old, mut new) = hunk_starts(&hunk.header).unwrap_or((1, 1));
        rows.push(DiffRow { kind: RowKind::Hunk, old: None, new: None, text: hunk.header.clone() });
        for (kind, line) in &hunk.lines {
            let row = match kind {
                LineKind::Context => {
                    let row = DiffRow { kind: RowKind::Context, old: Some(old), new: Some(new), text: line.clone() };
                    old += 1;
                    new += 1;
                    row
                }
                LineKind::Added => {
                    let row = DiffRow { kind: RowKind::Added, old: None, new: Some(new), text: line.clone() };
                    new += 1;
                    row
                }
                LineKind::Removed => {
                    let row = DiffRow { kind: RowKind::Removed, old: Some(old), new: None, text: line.clone() };
                    old += 1;
                    row
                }
            };
            rows.push(row);
        }
    }
    rows
}

pub fn status_letter(status: FileStatus) -> (&'static str, Tone) {
    match status {
        FileStatus::Modified => ("M", Tone::Warning),
        FileStatus::Added => ("A", Tone::Success),
        FileStatus::Deleted => ("D", Tone::Error),
        FileStatus::Renamed => ("R", Tone::Warning),
    }
}

/// `("main.rs", "src/bin")` for `src/bin/main.rs`.
pub fn split_path(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(index) => (&path[index + 1..], &path[..index]),
        None => (path, ""),
    }
}

/// A line comment of the review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineComment {
    pub path: String,
    pub line: u32,
    pub text: String,
}

/// The message the review sends to the agent; None when there is nothing to say.
pub fn compose_review(comments: &[LineComment], note: &str) -> Option<String> {
    let note = note.trim();
    if comments.is_empty() && note.is_empty() {
        return None;
    }
    let mut out = String::from("Review of your changes:\n");
    for comment in comments {
        out.push_str(&format!("- {}:{}: {}\n", comment.path, comment.line, comment.text.trim()));
    }
    if !note.is_empty() {
        if !comments.is_empty() {
            out.push('\n');
        }
        out.push_str(note);
        out.push('\n');
    }
    Some(out.trim_end().to_string())
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;

/// A crew file as the Crews section shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct CrewRow {
    pub name: String,
    /// "project · 3 members".
    pub detail: String,
    /// The row's second line: what is wrong, else the description, else who
    /// leads.
    pub line: String,
    /// The harness of the lead, then of each member; a member that sets none
    /// runs on the lead's. Empty: the lead sets none.
    pub marks: Vec<String>,
    /// The description, lead, members, what is wrong and the path, one per
    /// line.
    pub hover: String,
    /// A member has no agent file, or the crew hides another file.
    pub warn: bool,
    pub path: String,
    /// The agent files of the lead and members that have one, by name.
    pub files: Vec<(String, String)>,
}

/// The rows of the Crews section, in the catalog's order.
pub fn crew_rows(catalog: &Catalog, home: Option<&str>) -> Vec<CrewRow> {
    catalog
        .crews
        .iter()
        .map(|crew| {
            let missing = catalog.missing(crew);
            let hides = catalog.shadowed.iter().find(|shadow| shadow.kind == "crew" && shadow.name == crew.name);
            let count = crew.members.len();
            let detail = format!("{} \u{b7} {count} member{}", crew.scope.label(), if count == 1 { "" } else { "s" });
            let harness = |name: &String| catalog.agent(name).and_then(|def| def.harness().map(str::to_string));
            let lead = harness(&crew.lead).unwrap_or_default();
            let marks = crew.roster().map(|name| harness(name).unwrap_or_else(|| lead.clone())).collect();
            let line = if !missing.is_empty() {
                format!("No agent file: {}", missing.join(", "))
            } else if let Some(shadow) = hides {
                format!("Hides {}", boo_core::worktree::abbreviate(&shadow.hidden.display().to_string(), home))
            } else if crew.description.is_empty() {
                format!("Led by {} \u{b7} {count} member{}", crew.lead, if count == 1 { "" } else { "s" })
            } else {
                crew.description.clone()
            };
            let mut hover = Vec::new();
            if !crew.description.is_empty() {
                hover.push(crew.description.clone());
            }
            hover.push(format!("Lead: {}", crew.lead));
            if !crew.members.is_empty() {
                hover.push(format!("Members: {}", crew.members.join(", ")));
            }
            if !missing.is_empty() {
                hover.push(format!("No agent file: {}", missing.join(", ")));
            }
            if let Some(shadow) = hides {
                hover.push(format!("Hides {}", shadow.hidden.display()));
            }
            let path = crew.path.display().to_string();
            hover.push(boo_core::worktree::abbreviate(&path, home));
            let files = crew
                .roster()
                .filter_map(|name| catalog.agent(name).map(|def| (name.clone(), def.path.display().to_string())))
                .collect();
            CrewRow {
                name: crew.name.clone(),
                detail,
                line,
                marks,
                hover: hover.join("\n"),
                warn: !missing.is_empty() || hides.is_some(),
                path,
                files,
            }
        })
        .collect()
}
