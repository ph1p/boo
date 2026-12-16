//! `boo run --crew` without a name: the crews this folder can start, from
//! the `crews` socket command.

use crate::Output;
use serde_json::Value;
use std::fmt::Write;

/// The `crews` reply as text: one line per crew, then what is missing,
/// hidden or broken.
pub(crate) fn crews_text(reply: &Value) -> Output {
    let list = |value: &Value| -> Vec<String> {
        value.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
    };
    let text_of = |value: &Value, key: &str| value[key].as_str().unwrap_or_default().to_string();
    let crews = reply["crews"].as_array().cloned().unwrap_or_default();
    let folder = text_of(reply, "folder");
    let mut text = String::new();
    if crews.is_empty() {
        let _ = writeln!(text, "no crews in {folder}/.boo/crews or ~/.boo/crews");
    }
    for crew in &crews {
        let members = list(&crew["members"]);
        let _ = write!(text, "{} ({}): lead {}", text_of(crew, "name"), text_of(crew, "scope"), text_of(crew, "lead"));
        if !members.is_empty() {
            let _ = write!(text, ", members {}", members.join(", "));
        }
        let description = text_of(crew, "description");
        if !description.is_empty() {
            let _ = write!(text, "\n  {description}");
        }
        let missing = list(&crew["missing"]);
        if !missing.is_empty() {
            let _ = write!(text, "\n  no agent file: {}", missing.join(", "));
        }
        text.push('\n');
    }
    for shadow in reply["shadowed"].as_array().into_iter().flatten() {
        let _ = writeln!(
            text,
            "hidden {} {}: {} (used: {})",
            text_of(shadow, "kind"),
            text_of(shadow, "name"),
            text_of(shadow, "hidden"),
            text_of(shadow, "by")
        );
    }
    for problem in reply["problems"].as_array().into_iter().flatten() {
        let _ = writeln!(text, "broken {}: {}", text_of(problem, "path"), text_of(problem, "error"));
    }
    if !crews.is_empty() {
        text.push_str("start one: boo run --crew <name> <goal>\n");
    }
    Output::new(text.trim_end(), 0)
}
