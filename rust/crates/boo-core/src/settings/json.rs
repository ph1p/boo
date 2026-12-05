//! JSON helpers shared by the settings, profiles and rules files: sorted
//! output and number formatting close to Foundation's `JSONSerialization`.

use serde_json::{Map, Number, Value};
use std::fmt::Write;

/// A JSON number for `value`: integral values become integers, as
/// `JSONSerialization` writes a whole `Double`.
pub fn num(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e15 {
        Value::from(value as i64)
    } else {
        Number::from_f64(value).map(Value::Number).unwrap_or(Value::Null)
    }
}

/// `value` with the keys of every object, at any depth, in sorted order.
pub fn sort_keys(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = Map::new();
            for key in keys {
                sorted.insert(key.clone(), sort_keys(&map[key]));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(sort_keys).collect()),
        other => other.clone(),
    }
}

/// Pretty-printed with two-space indent and sorted keys.
pub fn pretty_sorted(value: &Value) -> String {
    serde_json::to_string_pretty(&sort_keys(value)).unwrap_or_default()
}

/// How `JSONSerialization` writes a number: whole doubles without a fraction.
pub fn number_string(number: &Number) -> String {
    if number.is_i64() || number.is_u64() {
        return number.to_string();
    }
    let value = number.as_f64().unwrap_or(0.0);
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// A JSON string literal as `JSONSerialization` writes it; `escape_slashes`
/// writes `/` as `\/` (its default).
pub fn string_literal(s: &str, escape_slashes: bool) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' if escape_slashes => out.push_str("\\/"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One scalar (or a compact container) in `JSONSerialization` style.
pub fn compact(value: &Value, sorted: bool, escape_slashes: bool) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number_string(n),
        Value::String(s) => string_literal(s, escape_slashes),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(|item| compact(item, sorted, escape_slashes)).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            if sorted {
                keys.sort();
            }
            let parts: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!("{}:{}", string_literal(key, escape_slashes), compact(&map[key], sorted, escape_slashes))
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

/// Swift's `as? Bool` on a decoded JSON value: a bool, or the number 0 or 1.
pub fn swift_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => match n.as_f64() {
            Some(0.0) => Some(false),
            Some(1.0) => Some(true),
            _ => None,
        },
        _ => None,
    }
}

/// Swift's `as? [String]`: every item a string, else None.
pub fn string_array(value: &Value) -> Option<Vec<String>> {
    value.as_array()?.iter().map(|item| item.as_str().map(str::to_string)).collect()
}

/// Whether `value` holds a `null` anywhere (UserDefaults can't store one).
pub fn contains_null(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.iter().any(contains_null),
        Value::Object(map) => map.values().any(contains_null),
        _ => false,
    }
}

/// `value` with whole doubles written as integers at any depth, as
/// `JSONEncoder` writes a whole `Double`.
pub fn whole_numbers(value: &Value) -> Value {
    match value {
        Value::Number(n) if n.is_f64() => num(n.as_f64().unwrap_or(0.0)),
        Value::Array(items) => Value::Array(items.iter().map(whole_numbers).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), whole_numbers(v))).collect()),
        other => other.clone(),
    }
}
