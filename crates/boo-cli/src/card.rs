//! `boo card`: the board of cards a crew works through. The lead adds cards;
//! members mark them done or blocked. One socket command, `card`, with an `op`.

use crate::recipes::take_flag;
use crate::{take_value, Output, Send};
use boo_ipc::{Failure, MessageExt};
use serde_json::{json, Value};

pub(crate) const USAGE: &str = "usage: boo card add <title> [--owner H] [--after 1,2] [--criteria C] [--accept]
                    [--agent A] [--model M]
       boo card list [--json] | show <n> | take <n> | done <n> [note] | block <n> <reason>
       boo card reopen <n> [note] | limit <n> | clear";

/// Runs `boo card <op> ...` through `request`, the caller's own `card` command.
pub(crate) fn card(arguments: &[String], request: &mut Send<'_>) -> Result<Output, Failure> {
    let mut args = arguments.to_vec();
    let op = if args.is_empty() { "list".to_string() } else { args.remove(0) };
    let mut message = boo_ipc::msg! {"cmd" => "card", "op" => op.clone()};
    match op.as_str() {
        "add" => {
            let accept = take_flag("--accept", &mut args);
            for key in ["owner", "after", "criteria", "agent", "model"] {
                match take_value(&format!("--{key}"), &mut args) {
                    None => return Ok(Output::new(USAGE, 2)),
                    Some(Some(value)) => {
                        message.insert(key.into(), json!(value));
                    }
                    Some(None) => {}
                }
            }
            let title = args.join(" ");
            if title.trim().is_empty() || title.starts_with("--") {
                return Ok(Output::new(USAGE, 2));
            }
            message.insert("title".into(), json!(title));
            if accept {
                message.insert("accept".into(), json!(true));
            }
            let reply = request(&message)?;
            Ok(Output::new(format!("#{}", reply.int("id").unwrap_or_default()), 0))
        }
        "list" | "ls" => {
            let as_json = take_flag("--json", &mut args);
            if !args.is_empty() {
                return Ok(Output::new(USAGE, 2));
            }
            message.insert("op".into(), json!("list"));
            let reply = request(&message)?;
            let board = reply.get("board").cloned().unwrap_or(Value::Null);
            if as_json {
                return Ok(Output::new(serde_json::to_string_pretty(&board).unwrap_or_default(), 0));
            }
            Ok(Output::new(board_table(&board), 0))
        }
        "show" => {
            let [id] = args.as_slice() else { return Ok(Output::new(USAGE, 2)) };
            message.insert("id".into(), json!(id));
            let reply = request(&message)?;
            let card = reply.get("card").cloned().unwrap_or(Value::Null);
            Ok(Output::new(serde_json::to_string_pretty(&card).unwrap_or_default(), 0))
        }
        "take" => {
            let [id] = args.as_slice() else { return Ok(Output::new("usage: boo card take <n>", 2)) };
            message.insert("id".into(), json!(id));
            let reply = request(&message)?;
            Ok(Output::new(format!("#{} doing", reply.int("id").unwrap_or_default()), 0))
        }
        "done" | "block" | "reopen" => {
            if args.is_empty() {
                return Ok(Output::new(USAGE, 2));
            }
            let id = args.remove(0);
            let note = args.join(" ");
            if op == "block" && note.trim().is_empty() {
                return Ok(Output::new("usage: boo card block <n> <reason>", 2));
            }
            message.insert("id".into(), json!(id));
            if !note.trim().is_empty() {
                message.insert("note".into(), json!(note));
            }
            let reply = request(&message)?;
            let mut text = format!("#{} {}", reply.int("id").unwrap_or_default(), reply.str("state").unwrap_or(&op));
            if reply.bool("complete") == Some(true) {
                text.push_str("; the board is complete");
            }
            Ok(Output::new(text, 0))
        }
        "limit" => {
            let Some(max) = args.first().filter(|_| args.len() == 1).and_then(|n| n.parse::<u64>().ok()) else {
                return Ok(Output::new("usage: boo card limit <n>", 2));
            };
            message.insert("max_members".into(), json!(max));
            let reply = request(&message)?;
            Ok(Output::new(format!("at most {} members at once", reply.int("max_members").unwrap_or_default()), 0))
        }
        "clear" => {
            if !args.is_empty() {
                return Ok(Output::new(USAGE, 2));
            }
            let reply = request(&message)?;
            Ok(Output::new(format!("removed {} cards", reply.int("removed").unwrap_or_default()), 0))
        }
        _ => Ok(Output::new(USAGE, 2)),
    }
}

/// The board as a table: number, state, owner, title, the cards it waits
/// for and the member that worked on it.
fn board_table(board: &Value) -> String {
    let cards = board.get("cards").and_then(Value::as_array).cloned().unwrap_or_default();
    if cards.is_empty() {
        return "no cards yet: boo card add <title>".into();
    }
    let text = |card: &Value, key: &str| card.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let rows: Vec<[String; 6]> = cards
        .iter()
        .map(|card| {
            let after: Vec<String> = card
                .get("after")
                .and_then(Value::as_array)
                .map(|ids| ids.iter().filter_map(Value::as_u64).map(|id| format!("#{id}")).collect())
                .unwrap_or_default();
            let mut state = text(card, "state");
            if state == "todo" && card.get("ready") == Some(&json!(false)) {
                state = "waits".into();
            }
            [
                format!("#{}", card.get("id").and_then(Value::as_u64).unwrap_or_default()),
                state,
                text(card, "owner"),
                text(card, "title"),
                after.join(","),
                text(card, "member_handle"),
            ]
        })
        .collect();
    let header = ["#", "STATE", "OWNER", "TITLE", "AFTER", "MEMBER"].map(String::from);
    let mut widths = header.clone().map(|cell| cell.chars().count());
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |row: &[String; 6]| {
        let cells: Vec<String> = row.iter().zip(widths).map(|(cell, width)| format!("{cell:<width$}")).collect();
        cells.join("  ").trim_end().to_string()
    };
    let mut lines = vec![line(&header)];
    lines.extend(rows.iter().map(line));
    if board.get("complete") == Some(&json!(true)) {
        lines.push("the board is complete".into());
    }
    lines.join("\n")
}
