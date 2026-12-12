//! A parsed asciicast v2 file with an idle-capped timeline. Pure: the player
//! only asks it which events fall due.

use boo_plugin::serde_json::{self, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Output(String),
    Resize { columns: u16, rows: u16 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimedEvent {
    /// Seconds on the playback timeline, after idle capping.
    pub time: f64,
    pub event: Event,
}

/// A chapter marker (asciicast `m` event) on the playback timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub time: f64,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ParseError {
    BadHeader,
    UnsupportedVersion(i64),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadHeader => f.write_str("This is not an asciicast file."),
            Self::UnsupportedVersion(v) => write!(f, "Asciicast version {v} is not supported (only version 2)."),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CastPlayback {
    pub width: u16,
    pub height: u16,
    pub title: Option<String>,
    pub events: Vec<TimedEvent>,
    pub markers: Vec<Marker>,
    /// Recording start, seconds since the Unix epoch.
    pub timestamp: Option<f64>,
}

pub const DEFAULT_IDLE_LIMIT: f64 = 2.0;

fn dimension(value: Option<&Value>, default: i64) -> u16 {
    let n = value.and_then(Value::as_i64).unwrap_or(default);
    n.clamp(1, i64::from(u16::MAX)) as u16
}

impl CastPlayback {
    /// Parses `text`; pauses shrink to `idle_limit`, else the header's
    /// `idle_time_limit`, else `fallback_idle_limit` (0 keeps them).
    /// Malformed event lines are skipped.
    pub fn parse(text: &str, idle_limit: Option<f64>, fallback_idle_limit: f64) -> Result<Self, ParseError> {
        let mut lines = text.split('\n').filter(|l| !l.trim().is_empty());
        let header: Value = lines.next().and_then(|l| serde_json::from_str(l).ok()).ok_or(ParseError::BadHeader)?;
        if !header.is_object() {
            return Err(ParseError::BadHeader);
        }
        let version = header.get("version").and_then(Value::as_i64).unwrap_or(0);
        if version != 2 {
            return Err(ParseError::UnsupportedVersion(version));
        }
        let limit =
            idle_limit.or_else(|| header.get("idle_time_limit").and_then(Value::as_f64)).unwrap_or(fallback_idle_limit);
        let limit = if limit > 0.0 { limit } else { f64::INFINITY };

        let mut events = Vec::new();
        let mut markers = Vec::new();
        let mut last_raw = 0.0_f64;
        let mut clock = 0.0_f64;
        for line in lines {
            let Ok(Value::Array(fields)) = serde_json::from_str::<Value>(line) else { continue };
            let (Some(raw), Some(code), Some(data)) = (
                fields.first().and_then(Value::as_f64),
                fields.get(1).and_then(Value::as_str),
                fields.get(2).and_then(Value::as_str),
            ) else {
                continue;
            };
            let event = match code {
                "o" => Some(Event::Output(data.to_string())),
                "r" => {
                    let parts: Vec<u16> = data.split('x').filter_map(|p| p.trim().parse().ok()).collect();
                    match parts[..] {
                        [columns, rows] if columns > 0 && rows > 0 => Some(Event::Resize { columns, rows }),
                        _ => continue,
                    }
                }
                "m" => None,
                // Input does not replay.
                _ => continue,
            };
            clock += (raw - last_raw).max(0.0).min(limit);
            last_raw = last_raw.max(raw);
            match event {
                Some(event) => events.push(TimedEvent { time: clock, event }),
                None => markers.push(Marker { time: clock, label: data.to_string() }),
            }
        }
        Ok(Self {
            width: dimension(header.get("width"), 80),
            height: dimension(header.get("height"), 24),
            title: header.get("title").and_then(Value::as_str).map(str::to_string),
            events,
            markers,
            timestamp: header.get("timestamp").and_then(Value::as_f64),
        })
    }

    pub fn duration(&self) -> f64 {
        let last_event = self.events.last().map_or(0.0, |e| e.time);
        let last_marker = self.markers.last().map_or(0.0, |m| m.time);
        last_event.max(last_marker)
    }

    /// The marker before `time`, with a second of slack so a second press
    /// while playing skips past the one just passed.
    pub fn marker_before(&self, time: f64) -> Option<&Marker> {
        self.markers.iter().rev().find(|m| m.time < time - 1.0)
    }

    pub fn marker_after(&self, time: f64) -> Option<&Marker> {
        self.markers.iter().find(|m| m.time > time + 0.05)
    }

    /// Index of the first event after `time`; events before it are due.
    pub fn due_index(&self, time: f64, from: usize) -> usize {
        let mut i = from;
        while i < self.events.len() && self.events[i].time <= time {
            i += 1;
        }
        i
    }
}

/// "m:ss", or "h:mm:ss" past an hour.
pub fn format_time(t: f64) -> String {
    let total = t.max(0.0).floor() as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAST: &str = r#"{"version": 2, "width": 100, "height": 30, "title": "demo", "timestamp": 1700000000}
[0.5, "o", "hello "]
[1.0, "i", "x"]
[1.2, "m", "chapter"]
not json
[10.0, "o", "world"]
[10.5, "r", "120x40"]
[11.0, "r", "bad"]
[9.0, "o", "late"]
"#;

    #[test]
    fn parses_header_events_and_markers() {
        let cast = CastPlayback::parse(CAST, None, DEFAULT_IDLE_LIMIT).unwrap();
        assert_eq!((cast.width, cast.height), (100, 30));
        assert_eq!(cast.title.as_deref(), Some("demo"));
        assert_eq!(cast.timestamp, Some(1_700_000_000.0));
        let times: Vec<f64> = cast.events.iter().map(|e| e.time).collect();
        // 0.5, then 1.0 (input), 1.2 (marker), 10.0 capped to +2, +0.5, then the late event adds 0.
        assert_eq!(times, vec![0.5, 3.2, 3.7, 3.7]);
        assert_eq!(cast.markers, vec![Marker { time: 1.2, label: "chapter".into() }]);
        assert_eq!(cast.events[2].event, Event::Resize { columns: 120, rows: 40 });
        assert_eq!(cast.duration(), 3.7);
    }

    #[test]
    fn idle_limits_and_errors() {
        let cast = CastPlayback::parse(CAST, Some(0.0), DEFAULT_IDLE_LIMIT).unwrap();
        assert_eq!(cast.events[1].time, 10.0);
        let with_header = "{\"version\":2,\"idle_time_limit\":1}\n[0,\"o\",\"a\"]\n[5,\"o\",\"b\"]";
        let cast = CastPlayback::parse(with_header, None, DEFAULT_IDLE_LIMIT).unwrap();
        assert_eq!(cast.events[1].time, 1.0);
        assert_eq!((cast.width, cast.height), (80, 24));
        assert_eq!(CastPlayback::parse("{\"version\":1}", None, 2.0), Err(ParseError::UnsupportedVersion(1)));
        assert_eq!(CastPlayback::parse("[1]", None, 2.0), Err(ParseError::BadHeader));
        assert_eq!(CastPlayback::parse("", None, 2.0), Err(ParseError::BadHeader));
    }

    #[test]
    fn timeline_queries() {
        let cast = CastPlayback::parse(CAST, None, DEFAULT_IDLE_LIMIT).unwrap();
        assert_eq!(cast.due_index(0.0, 0), 0);
        assert_eq!(cast.due_index(0.5, 0), 1);
        assert_eq!(cast.due_index(3.7, 1), 4);
        assert_eq!(cast.marker_before(2.0), None);
        assert_eq!(cast.marker_before(2.5).map(|m| m.time), Some(1.2));
        assert_eq!(cast.marker_after(0.0).map(|m| m.time), Some(1.2));
        assert_eq!(cast.marker_after(1.2), None);
        assert_eq!(format_time(59.9), "0:59");
        assert_eq!(format_time(61.0), "1:01");
        assert_eq!(format_time(3725.0), "1:02:05");
    }
}
