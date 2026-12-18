//! A crew's board of cards: the work its lead splits up, who owns each card
//! and which cards must be done first. Boo holds the board, so the lead keeps
//! no file of its own and every member reads the same state (`boo card`).
//!
//! There is one board per lead: the root of a crew (see [`super::AgentCrew`]).
//! A member's `boo card` reaches its lead's board. Boards span windows, like
//! crews, and are saved with the session.
//!
//! A card waits (`after`) only for cards that exist when it is added, so the
//! cards form no cycle.

use super::crew::{is_handle, Gate, ReportGate};
use crate::Id;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::LazyLock;

/// Where a card stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CardState {
    Todo,
    Doing,
    /// Done by its member; the lead accepts it (`accept` cards only).
    Review,
    Done,
    Blocked,
    Question,
}

impl CardState {
    pub fn as_str(self) -> &'static str {
        match self {
            CardState::Todo => "todo",
            CardState::Doing => "doing",
            CardState::Review => "review",
            CardState::Done => "done",
            CardState::Blocked => "blocked",
            CardState::Question => "question",
        }
    }
}

/// One piece of work on a board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub id: u32,
    pub title: String,
    /// The member that does it (`developer`); None: the lead does it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub criteria: Option<String>,
    /// The cards that must be done before this one starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<u32>,
    /// The lead checks it before it counts as done.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accept: bool,
    /// The agent to start for it (`claude`); None: the lead's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub state: CardState,
    /// The tab working on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<Id>,
    /// The last report, block reason or question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A new card's fields, as `boo card add` gives them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewCard {
    pub title: String,
    pub owner: Option<String>,
    pub criteria: Option<String>,
    pub after: Vec<u32>,
    pub accept: bool,
    pub agent: Option<String>,
    pub model: Option<String>,
}

/// The cards of one crew.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Board {
    pub lead: Id,
    /// The crew file the lead was started from, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crew: Option<String>,
    /// The crew's member names: a card's owner must be one, or a handle.
    /// Empty: any owner.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    #[serde(default = "Board::default_max_members")]
    pub max_members: usize,
    /// The last card number issued.
    #[serde(default)]
    pub issued: u32,
    #[serde(default)]
    pub cards: Vec<Card>,
}

impl Board {
    pub const DEFAULT_MAX_MEMBERS: usize = 4;
    const MAX_NOTE_LENGTH: usize = 2000;

    fn default_max_members() -> usize {
        Self::DEFAULT_MAX_MEMBERS
    }

    pub fn new(lead: Id) -> Self {
        Board {
            lead,
            crew: None,
            members: Vec::new(),
            max_members: Self::DEFAULT_MAX_MEMBERS,
            issued: 0,
            cards: Vec::new(),
        }
    }

    pub fn card(&self, id: u32) -> Option<&Card> {
        self.cards.iter().find(|card| card.id == id)
    }

    fn card_mut(&mut self, id: u32) -> Option<&mut Card> {
        self.cards.iter_mut().find(|card| card.id == id)
    }

    /// Adds a card; its number, or why it was refused.
    pub fn add(&mut self, new: NewCard) -> Result<u32, String> {
        let title = new.title.trim();
        if title.is_empty() {
            return Err("a card needs a title".into());
        }
        if let Some(missing) = new.after.iter().find(|id| self.card(**id).is_none()) {
            return Err(format!("no card #{missing} to wait for"));
        }
        if let Some(owner) = new.owner.as_deref().map(str::trim).filter(|owner| !owner.is_empty()) {
            if !self.members.is_empty() && !is_handle(owner) && !self.members.iter().any(|member| member == owner) {
                let crew = self.crew.as_deref().unwrap_or_default();
                return Err(format!("{owner} is not in crew {crew}; the members are {}", self.members.join(", ")));
            }
        }
        self.issued += 1;
        let mut after = new.after;
        after.sort_unstable();
        after.dedup();
        self.cards.push(Card {
            id: self.issued,
            title: title.to_string(),
            owner: non_empty(new.owner),
            criteria: non_empty(new.criteria),
            after,
            accept: new.accept,
            agent: non_empty(new.agent),
            model: non_empty(new.model),
            state: CardState::Todo,
            member: None,
            note: None,
        });
        Ok(self.issued)
    }

    /// Whether the card waits for nothing: it is to do and every card in
    /// its `after` is done.
    pub fn ready(&self, card: &Card) -> bool {
        card.state == CardState::Todo
            && card.after.iter().all(|id| self.card(*id).is_some_and(|before| before.state == CardState::Done))
    }

    /// Whether every card is done (and there is at least one).
    pub fn complete(&self) -> bool {
        !self.cards.is_empty() && self.cards.iter().all(|card| card.state == CardState::Done)
    }

    /// Marks a card done. By its lead, or by a member on a card without
    /// `accept`, it is Done; by a member on an `accept` card, it waits in
    /// Review for the lead.
    pub fn done(&mut self, id: u32, by: Id, note: Option<String>) -> Result<CardState, String> {
        let lead = self.lead;
        let card = self.card_mut(id).ok_or_else(|| format!("no card #{id}"))?;
        let state = if by == lead || !card.accept { CardState::Done } else { CardState::Review };
        card.state = state;
        if by != lead && card.member.is_none() {
            card.member = Some(by);
        }
        set_note(card, note);
        Ok(state)
    }

    /// Marks a card blocked, with the reason.
    pub fn block(&mut self, id: u32, by: Id, reason: String) -> Result<(), String> {
        let lead = self.lead;
        let card = self.card_mut(id).ok_or_else(|| format!("no card #{id}"))?;
        if reason.trim().is_empty() {
            return Err("blocking a card needs a reason".into());
        }
        card.state = CardState::Blocked;
        if by != lead && card.member.is_none() {
            card.member = Some(by);
        }
        set_note(card, Some(reason));
        Ok(())
    }

    /// Puts a card back to do, with an optional note for its member.
    pub fn reopen(&mut self, id: u32, note: Option<String>) -> Result<(), String> {
        let card = self.card_mut(id).ok_or_else(|| format!("no card #{id}"))?;
        card.state = CardState::Todo;
        set_note(card, note);
        Ok(())
    }

    /// A member takes a card to work on: it is in progress, held by `by`.
    pub fn take(&mut self, id: u32, by: Id) -> Result<(), String> {
        let card = self.card_mut(id).ok_or_else(|| format!("no card #{id}"))?;
        match card.state {
            CardState::Done => return Err(format!("card #{id} is done")),
            CardState::Doing | CardState::Review if card.member.is_some_and(|member| member != by) => {
                return Err(format!("card #{id} is taken"));
            }
            _ => {}
        }
        card.state = CardState::Doing;
        card.member = Some(by);
        Ok(())
    }

    /// A member reports `state` with `text`; it holds a card in progress.
    /// Reads the card line at the end of a `done` reply (see
    /// [`CardLine`]); an `error` or `exited` blocks every card it holds.
    /// None: the board did not change.
    fn report(&mut self, member: Id, state: &str, text: &str) -> Option<Gate> {
        let holds = |card: &Card| card.member == Some(member) && card.state == CardState::Doing;
        match state {
            "done" => {
                let line = CardLine::parse(text)?;
                if !self.card(line.id).is_some_and(holds) {
                    return None;
                }
                let why = |fallback: &str| {
                    Some(line.text.clone()).filter(|text| !text.is_empty()).unwrap_or_else(|| fallback.to_string())
                };
                match line.kind {
                    LineKind::Done => {
                        let state = self.done(line.id, member, Some(text.to_string())).ok()?;
                        Some(if state == CardState::Review {
                            Gate::Send
                        } else if self.complete() {
                            Gate::Instead { to: self.lead, from: "board".into(), text: self.summary() }
                        } else {
                            Gate::Quiet
                        })
                    }
                    LineKind::Blocked => {
                        self.block(line.id, member, why(text)).ok()?;
                        Some(Gate::Send)
                    }
                    LineKind::Question => {
                        let card = self.card_mut(line.id)?;
                        card.state = CardState::Question;
                        set_note(card, Some(why(text)));
                        Some(Gate::Send)
                    }
                }
            }
            "error" | "exited" => {
                let mut changed = false;
                for card in self.cards.iter_mut().filter(|card| holds(card)) {
                    card.state = CardState::Blocked;
                    set_note(card, Some(text.to_string()));
                    changed = true;
                }
                changed.then_some(Gate::Send)
            }
            _ => None,
        }
    }

    /// What the board needs next: ready cards with an owner go to that
    /// owner's member, `member_for(owner)` (a live tab, or None), once it holds
    /// no card in progress; an owner without one gets a new member while the
    /// board has fewer than `max_members` live ones (`alive`). One card per
    /// member at a time: the next waits for its report.
    pub fn next(&self, member_for: &dyn Fn(&str) -> Option<Id>, alive: &dyn Fn(Id) -> bool) -> Vec<Next> {
        let members: BTreeSet<Id> =
            self.cards.iter().filter_map(|card| card.member).filter(|tab| alive(*tab)).collect();
        let mut busy: BTreeSet<Id> =
            self.cards.iter().filter(|card| card.state == CardState::Doing).filter_map(|card| card.member).collect();
        let mut count = members.len();
        let mut starting: BTreeSet<&str> = BTreeSet::new();
        let mut next = Vec::new();
        for card in self.cards.iter().filter(|card| self.ready(card)) {
            let Some(owner) = card.owner.as_deref() else { continue };
            if starting.contains(owner) {
                continue;
            }
            match member_for(owner) {
                Some(member) if member == self.lead => {}
                Some(member) => {
                    if busy.insert(member) {
                        next.push(Next::Hand { card: card.id, member });
                    }
                }
                None if count < self.max_members => {
                    count += 1;
                    starting.insert(owner);
                    next.push(Next::Start { card: card.id });
                }
                None => {}
            }
        }
        next
    }

    /// The brief a member gets for a card: its title, what done means, the
    /// notes of the cards before it and the line to end its reply with.
    pub fn brief(&self, id: u32) -> Option<String> {
        let card = self.card(id)?;
        let mut text = format!("Card #{id} of your crew's board: {}", card.title);
        if let Some(criteria) = &card.criteria {
            let _ = write!(text, "\nDone when: {criteria}");
        }
        // A reopened card carries its last note (or the new one), so the next member sees why.
        if let Some(note) = &card.note {
            let _ = write!(text, "\nNote on this card: {note}");
        }
        let notes: Vec<String> = card
            .after
            .iter()
            .filter_map(|before| self.card(*before))
            .filter_map(|before| Some(format!("#{} {}: {}", before.id, before.title, before.note.as_deref()?)))
            .collect();
        if !notes.is_empty() {
            text.push_str("\nThe cards before it reported:\n");
            text.push_str(&notes.join("\n"));
        }
        let _ = write!(
            text,
            "\nEnd your final reply with one line: DONE #{id}, BLOCKED #{id} <reason> or QUESTION #{id} <question>."
        );
        Some(text)
    }

    /// The live members, once every card is done: they can go.
    pub fn finished_members(&self) -> Vec<Id> {
        if !self.complete() {
            return Vec::new();
        }
        let members: BTreeSet<Id> = self.cards.iter().filter_map(|card| card.member).collect();
        members.into_iter().collect()
    }

    /// The report a lead gets when every card is done.
    fn summary(&self) -> String {
        let mut text = String::from("Every card on the board is done:");
        for card in &self.cards {
            text.push_str(&format!("\n#{} {}", card.id, card.title));
        }
        text.push_str("\nboo card show <n> prints a card's report.");
        text
    }

    /// A tab closed: its cards lose their member, and a card in progress
    /// goes back to do.
    pub fn member_gone(&mut self, tab: Id) -> bool {
        let mut changed = false;
        for card in self.cards.iter_mut().filter(|card| card.member == Some(tab)) {
            card.member = None;
            if card.state == CardState::Doing {
                card.state = CardState::Todo;
            }
            changed = true;
        }
        changed
    }

    /// The card for replies and the UI; `handle` names a member tab.
    pub fn card_json(&self, card: &Card, handle: &dyn Fn(Id) -> String) -> Value {
        let mut value = serde_json::to_value(card).unwrap_or(Value::Null);
        if let Value::Object(map) = &mut value {
            map.insert("ready".into(), json!(self.ready(card)));
            map.insert("after".into(), json!(card.after));
            if let Some(member) = card.member {
                map.insert("member_handle".into(), json!(handle(member)));
            }
        }
        value
    }

    /// The board for replies and the UI.
    pub fn to_json(&self, lead_label: &str, handle: &dyn Fn(Id) -> String) -> Value {
        let cards: Vec<Value> = self.cards.iter().map(|card| self.card_json(card, handle)).collect();
        json!({
            "lead": self.lead.to_string(),
            "lead_label": lead_label,
            "crew": self.crew,
            "max_members": self.max_members,
            "complete": self.complete(),
            "cards": cards,
        })
    }
}

/// The line a member ends its reply with, about the card it holds:
/// `DONE #3`, `BLOCKED #3 the API key is missing`, `QUESTION #3 which port?`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardLine {
    pub kind: LineKind,
    pub id: u32,
    /// The reason or question after the number; may be empty.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Done,
    Blocked,
    Question,
}

impl CardLine {
    /// The card line, when it is the last non-empty line of `reply`.
    pub fn parse(reply: &str) -> Option<CardLine> {
        static LINE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^(DONE|BLOCKED|QUESTION) #(\d+)\b[: ]*(.*)$").expect("card line pattern"));
        let last = reply.lines().map(str::trim).rfind(|line| !line.is_empty())?;
        // Agents like to set it in bold or as code.
        let last = last.trim_matches(|c| c == '*' || c == '`').trim();
        let found = LINE.captures(last)?;
        let kind = match &found[1] {
            "DONE" => LineKind::Done,
            "BLOCKED" => LineKind::Blocked,
            _ => LineKind::Question,
        };
        Some(CardLine { kind, id: found[2].parse().ok()?, text: found[3].trim().to_string() })
    }
}

/// A step [`Board::next`] asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Give the card to this live member.
    Hand { card: u32, member: Id },
    /// Start a new member for the card.
    Start { card: u32 },
}

/// Every crew's board, by lead tab.
#[derive(Debug, Default)]
pub struct Boards {
    boards: BTreeMap<Id, Board>,
    revision: u64,
}

impl Boards {
    /// Counts changes, for the session save.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn get(&self, lead: Id) -> Option<&Board> {
        self.boards.get(&lead)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Board> {
        self.boards.values()
    }

    pub fn is_empty(&self) -> bool {
        self.boards.is_empty()
    }

    /// Changes the board of `lead`, counted for the session save.
    /// An empty board for a lead started from `crew`, whose cards go to
    /// `members`; replaces any board it had.
    pub fn open(&mut self, lead: Id, crew: &str, members: Vec<String>, max_members: usize) {
        let board = Board { crew: Some(crew.into()), members, max_members: max_members.max(1), ..Board::new(lead) };
        self.boards.insert(lead, board);
        self.revision += 1;
    }

    pub fn change<T>(&mut self, lead: Id, change: impl FnOnce(&mut Board) -> T) -> Option<T> {
        let board = self.boards.get_mut(&lead)?;
        self.revision += 1;
        Some(change(board))
    }

    /// The boards as saved in the session.
    pub fn to_session(&self) -> Option<Value> {
        (!self.boards.is_empty()).then(|| json!(self.boards.values().collect::<Vec<_>>()))
    }

    /// Takes the boards of a loaded session, their tabs mapped to new ids by
    /// `map`; a board whose lead did not come back is dropped, and so is a
    /// member that did not (its card in progress goes back to do).
    pub fn restore(&mut self, saved: &Value, map: &dyn Fn(Id) -> Option<Id>) {
        let Ok(boards) = serde_json::from_value::<Vec<Board>>(saved.clone()) else { return };
        for mut board in boards {
            let Some(lead) = map(board.lead) else { continue };
            board.lead = lead;
            for card in &mut board.cards {
                card.member = card.member.and_then(map);
                if card.member.is_none() && card.state == CardState::Doing {
                    card.state = CardState::Todo;
                }
            }
            self.boards.insert(lead, board);
        }
        self.revision += 1;
    }

    /// A tab closed: a lead's board goes, a member's cards lose it.
    pub fn tab_closed(&mut self, tab: Id) {
        let mut changed = self.boards.remove(&tab).is_some();
        for board in self.boards.values_mut() {
            changed |= board.member_gone(tab);
        }
        if changed {
            self.revision += 1;
        }
    }

    /// The socket command `card`: `op` is add, list, show, take, done, block,
    /// reopen, limit or clear. `lead` is the root of the caller's crew,
    /// `caller` the tab that asked, `lead_label` and `handle` name tabs.
    pub fn handle_command(
        &mut self,
        json: &Map<String, Value>,
        lead: Id,
        caller: Id,
        lead_label: &str,
        handle: &dyn Fn(Id) -> String,
    ) -> Value {
        let op = json.get("op").and_then(Value::as_str).unwrap_or("list");
        let text = |key: &str| json.get(key).and_then(Value::as_str).map(str::to_string);
        let id = json.get("id").and_then(card_number);
        let reply = match op {
            "add" => {
                let after = match json.get("after") {
                    None | Some(Value::Null) => Ok(Vec::new()),
                    Some(value) => card_numbers(value),
                };
                let new = NewCard {
                    title: text("title").unwrap_or_default(),
                    owner: text("owner"),
                    criteria: text("criteria"),
                    after: match after {
                        Ok(after) => after,
                        Err(error) => return failure(error),
                    },
                    accept: json.get("accept").and_then(Value::as_bool).unwrap_or(false),
                    agent: text("agent"),
                    model: text("model"),
                };
                let board = self.boards.entry(lead).or_insert_with(|| Board::new(lead));
                match board.add(new) {
                    Ok(id) => {
                        let card = board.card(id).map(|card| board.card_json(card, handle));
                        Ok(json!({ "ok": true, "id": id, "card": card }))
                    }
                    Err(error) => Err(error),
                }
            }
            "list" => {
                let board = self.boards.get(&lead).cloned().unwrap_or_else(|| Board::new(lead));
                return json!({ "ok": true, "board": board.to_json(lead_label, handle) });
            }
            "show" => {
                let Some(id) = id else { return failure("needs a card number, like 3".into()) };
                return match self.boards.get(&lead).and_then(|board| Some((board, board.card(id)?))) {
                    Some((board, card)) => json!({ "ok": true, "card": board.card_json(card, handle) }),
                    None => failure(format!("no card #{id}")),
                };
            }
            "done" | "block" | "reopen" | "take" => {
                let Some(id) = id else { return failure("needs a card number, like 3".into()) };
                let Some(board) = self.boards.get_mut(&lead) else { return failure(format!("no card #{id}")) };
                let result = match op {
                    "done" => board.done(id, caller, text("note")).map(|state| state.as_str()),
                    "block" => board.block(id, caller, text("note").unwrap_or_default()).map(|()| "blocked"),
                    "take" => board.take(id, caller).map(|()| "doing"),
                    _ => board.reopen(id, text("note")).map(|()| "todo"),
                };
                result.map(|state| json!({ "ok": true, "id": id, "state": state, "complete": board.complete() }))
            }
            "limit" => match json.get("max_members").and_then(Value::as_u64) {
                Some(max) if max > 0 => {
                    let board = self.boards.entry(lead).or_insert_with(|| Board::new(lead));
                    board.max_members = max as usize;
                    Ok(json!({ "ok": true, "max_members": board.max_members }))
                }
                _ => Err("needs a number of members above 0".into()),
            },
            "clear" => {
                let removed = self.boards.remove(&lead).map_or(0, |board| board.cards.len());
                Ok(json!({ "ok": true, "removed": removed }))
            }
            other => {
                Err(format!("unknown card op {other}: add, list, show, take, done, block, reopen, limit or clear"))
            }
        };
        match reply {
            Ok(value) => {
                self.revision += 1;
                value
            }
            Err(error) => failure(error),
        }
    }
}

/// A member's report first reaches the board of the card it holds.
impl ReportGate for Boards {
    fn report(&mut self, child: Id, state: &str, text: &str) -> Gate {
        let holder = |board: &&mut Board| {
            board.cards.iter().any(|card| card.member == Some(child) && card.state == CardState::Doing)
        };
        let Some(board) = self.boards.values_mut().find(holder) else { return Gate::Send };
        match board.report(child, state, text) {
            Some(gate) => {
                self.revision += 1;
                gate
            }
            None => Gate::Send,
        }
    }
}

fn failure(error: String) -> Value {
    json!({ "ok": false, "error": error })
}

fn non_empty(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string()).filter(|text| !text.is_empty())
}

fn set_note(card: &mut Card, note: Option<String>) {
    let Some(note) = non_empty(note) else { return };
    card.note = Some(match note.char_indices().nth(Board::MAX_NOTE_LENGTH) {
        Some((end, _)) => format!("{}\u{2026}", &note[..end]),
        None => note,
    });
}

/// A card number: `3`, `"3"` or `"#3"`.
pub fn card_number(value: &Value) -> Option<u32> {
    match value {
        Value::Number(number) => number.as_u64().and_then(|n| u32::try_from(n).ok()),
        Value::String(text) => text.trim().trim_start_matches('#').parse().ok(),
        _ => None,
    }
}

/// Card numbers: a list, or text like `1,2` or `#1 #2`.
fn card_numbers(value: &Value) -> Result<Vec<u32>, String> {
    let parts: Vec<Value> = match value {
        Value::Array(items) => items.clone(),
        Value::String(text) => {
            text.split([',', ' ']).filter(|part| !part.trim().is_empty()).map(|part| json!(part)).collect()
        }
        other => vec![other.clone()],
    };
    parts.iter().map(|part| card_number(part).ok_or_else(|| format!("not a card number: {part}"))).collect()
}

#[cfg(test)]
#[path = "board_tests.rs"]
mod tests;
