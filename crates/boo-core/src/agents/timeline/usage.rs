//! Token counts of a transcript's API responses, and its ISO 8601 dates.

use serde_json::{Map, Value};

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

    pub(super) fn add(&mut self, other: &Usage) {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
