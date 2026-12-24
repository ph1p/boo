//! Session recording: a terminal's raw output saved as an asciicast v2
//! file (`*.cast`) that the recording player and `asciinema play` read.

use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use boo_core::redact::Redactor;
use serde_json::{Map, Value};

/// The `recordingFileNameTemplate` default.
pub const DEFAULT_TEMPLATE: &str = "{date}-{time}-{title}";

/// The asciicast v2 header line (with its newline). Keys are sorted, as
/// Swift's `JSONSerialization` with `.sortedKeys` writes them.
pub fn header(
    width: u16,
    height: u16,
    timestamp: u64,
    title: Option<&str>,
    shell: &str,
    idle_time_limit: Option<f64>,
) -> String {
    let mut obj = Map::new();
    let mut env = Map::new();
    env.insert("SHELL".into(), Value::from(shell));
    env.insert("TERM".into(), Value::from("xterm-256color"));
    obj.insert("env".into(), Value::Object(env));
    obj.insert("height".into(), Value::from(height));
    if let Some(limit) = idle_time_limit.filter(|l| *l > 0.0) {
        obj.insert("idle_time_limit".into(), Value::from(limit));
    }
    obj.insert("timestamp".into(), Value::from(timestamp));
    if let Some(title) = title.filter(|t| !t.is_empty()) {
        obj.insert("title".into(), Value::from(title));
    }
    obj.insert("version".into(), Value::from(2));
    obj.insert("width".into(), Value::from(width));
    format!("{}\n", Value::Object(obj))
}

pub fn output_event(time: f64, text: &str) -> String {
    event(time, "o", text)
}

pub fn resize_event(time: f64, cols: u16, rows: u16) -> String {
    event(time, "r", &format!("{cols}x{rows}"))
}

pub fn marker_event(time: f64, label: &str) -> String {
    event(time, "m", label)
}

fn event(time: f64, code: &str, data: &str) -> String {
    format!("[{:.6}, \"{code}\", {}]\n", time.max(0.0), json_string(data))
}

/// A JSON string literal; control characters become `\u00xx`.
pub fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Splits a byte stream into UTF-8 text, holding back a multibyte sequence
/// cut at a chunk boundary until the next chunk. Invalid bytes become U+FFFD.
#[derive(Default)]
pub struct Utf8Carry {
    pending: Vec<u8>,
}

impl Utf8Carry {
    pub fn decode(&mut self, bytes: &[u8]) -> String {
        let mut buf = std::mem::take(&mut self.pending);
        buf.extend_from_slice(bytes);
        let tail = incomplete_tail_len(&buf);
        if tail > 0 {
            self.pending = buf.split_off(buf.len() - tail);
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    /// The held-back bytes (as U+FFFD) at the end of a recording.
    pub fn flush(&mut self) -> String {
        let rest = std::mem::take(&mut self.pending);
        String::from_utf8_lossy(&rest).into_owned()
    }
}

fn incomplete_tail_len(buf: &[u8]) -> usize {
    let n = buf.len();
    for back in 1..=3usize.min(n) {
        let b = buf[n - back];
        if b & 0xC0 == 0x80 {
            continue;
        }
        let need = if b & 0xE0 == 0xC0 {
            2
        } else if b & 0xF0 == 0xE0 {
            3
        } else if b & 0xF8 == 0xF0 {
            4
        } else {
            return 0;
        };
        return if back < need { back } else { 0 };
    }
    0
}

/// Runs of characters outside letters, digits, `-`, `_` (and `keep`)
/// collapse to one dash; leading and trailing spaces and dots go.
fn sanitized(s: &str, keep: &str) -> String {
    let mapped: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || keep.contains(c) { c } else { '-' })
        .collect();
    let joined = mapped.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    joined.trim_matches([' ', '.']).to_string()
}

/// Expands a file name template: `{title}` the tab title, `{date}`
/// yyyy-MM-dd, `{time}` HHmmss, `{dir}` the working directory's name.
/// Unsafe characters become dashes; no extension.
pub fn file_name(template: &str, title: &str, directory: Option<&str>, day: &str, time: &str) -> String {
    let dir = directory
        .map(|d| Path::new(d).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
        .unwrap_or_default();
    let title: String = sanitized(title, "").chars().take(40).collect();
    let name = template
        .replace("{title}", &title)
        .replace("{date}", day)
        .replace("{time}", time)
        .replace("{dir}", &sanitized(&dir, ""));
    let cleaned = sanitized(&name, " .");
    if cleaned.is_empty() {
        format!("{day}-{time}")
    } else {
        cleaned
    }
}

/// `<folder>/<name>.cast`, suffixed `-2`, `-3`… if taken ("Record All Panes"
/// starts several same-titled recordings within one second).
pub fn unique_path(folder: &Path, name: &str) -> PathBuf {
    let mut path = folder.join(format!("{name}.cast"));
    let mut suffix = 2;
    while path.exists() {
        path = folder.join(format!("{name}-{suffix}.cast"));
        suffix += 1;
    }
    path
}

/// The `recordingsFolder` setting with `~` expanded, or `default` when blank.
pub fn folder(setting: &str, home: &Path, default: PathBuf) -> PathBuf {
    let trimmed = setting.trim();
    if trimmed.is_empty() {
        default
    } else if trimmed == "~" {
        home.to_path_buf()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(trimmed)
    }
}

/// Today's local date (`yyyy-MM-dd`) and time (`HHmmss`) for `unix` seconds.
pub fn local_stamp(unix: i64) -> (String, String) {
    let offset = local_utc_offset(unix);
    let t = unix + offset;
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (format!("{year:04}-{month:02}-{day:02}"), format!("{:02}{:02}{:02}", secs / 3600, secs % 3600 / 60, secs % 60))
}

/// Seconds the local time zone is ahead of UTC at `unix`.
#[cfg(unix)]
pub fn local_utc_offset(unix: i64) -> i64 {
    let time = unix as libc::time_t;
    // SAFETY: localtime_r writes into the zeroed `tm` we own.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&time, &mut tm).is_null() };
    if ok {
        tm.tm_gmtoff
    } else {
        0
    }
}

#[cfg(not(unix))]
pub fn local_utc_offset(_unix: i64) -> i64 {
    0
}

pub fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// `text`, with its secrets masked when `redact` is on.
fn clean(text: &str, redact: bool) -> Cow<'_, str> {
    if redact {
        boo_core::redact::redact(text)
    } else {
        Cow::Borrowed(text)
    }
}

enum Msg {
    Output(Vec<u8>, Instant),
    Resize(u16, u16, Instant),
    Marker(String, Instant),
}

/// Writes one terminal's output to an asciicast file. Events arrive on the
/// terminal's reader thread and go to a writer thread through a channel.
pub struct Recorder {
    path: PathBuf,
    tx: Option<Sender<Msg>>,
    writer: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Creates `path` (and its folder) and writes the header. `redact` masks
    /// the secrets in the title, the output and the markers.
    pub fn start(
        path: PathBuf,
        cols: u16,
        rows: u16,
        title: Option<&str>,
        idle_time_limit: Option<f64>,
        redact: bool,
    ) -> io::Result<Recorder> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = BufWriter::new(File::create(&path)?);
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let title = title.map(|title| clean(title, redact));
        let header = header(cols, rows, now_unix().max(0) as u64, title.as_deref(), &shell, idle_time_limit);
        file.write_all(header.as_bytes())?;
        file.flush()?;
        let start = Instant::now();
        let (tx, rx) = mpsc::channel::<Msg>();
        let writer = thread::Builder::new().name("boo-recorder".into()).spawn(move || {
            let mut carry = Utf8Carry::default();
            let mut redactor = redact.then(Redactor::default);
            let mut grid = (cols, rows);
            let elapsed = |at: Instant| at.saturating_duration_since(start).as_secs_f64();
            for msg in rx {
                let line = match msg {
                    Msg::Output(bytes, at) => {
                        let text = carry.decode(&bytes);
                        let text = match &mut redactor {
                            Some(redactor) => redactor.push(&text),
                            None => text,
                        };
                        if text.is_empty() {
                            continue;
                        }
                        output_event(elapsed(at), &text)
                    }
                    Msg::Resize(c, r, at) => {
                        if c == 0 || r == 0 || grid == (c, r) {
                            continue;
                        }
                        grid = (c, r);
                        resize_event(elapsed(at), c, r)
                    }
                    Msg::Marker(label, at) => marker_event(elapsed(at), &clean(&label, redact)),
                };
                let _ = file.write_all(line.as_bytes());
                // Keep the file playable while recording.
                let _ = file.flush();
            }
            let mut rest = carry.flush();
            if let Some(redactor) = &mut redactor {
                rest = redactor.push(&rest) + &redactor.flush();
            }
            if !rest.is_empty() {
                let _ = file.write_all(output_event(elapsed(Instant::now()), &rest).as_bytes());
            }
            let _ = file.flush();
        })?;
        Ok(Recorder { path, tx: Some(tx), writer: Some(writer) })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn output(&self, bytes: &[u8]) {
        self.send(Msg::Output(bytes.to_vec(), Instant::now()));
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        self.send(Msg::Resize(cols, rows, Instant::now()));
    }

    /// A chapter marker players show on the timeline.
    pub fn marker(&self, label: &str) {
        self.send(Msg::Marker(label.to_string(), Instant::now()));
    }

    fn send(&self, msg: Msg) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(msg);
        }
    }

    /// A sender-side handle for the terminal's reader thread.
    pub fn sink(&self) -> RecorderSink {
        RecorderSink { tx: self.tx.clone() }
    }

    /// Flushes and closes the file; returns its path. Drop any
    /// [`RecorderSink`] first (remove the output tap), or this waits for it.
    pub fn finish(mut self) -> PathBuf {
        self.close();
        self.path.clone()
    }

    fn close(&mut self) {
        self.tx = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.close();
    }
}

/// Feeds a [`Recorder`] from another thread.
#[derive(Clone)]
pub struct RecorderSink {
    tx: Option<Sender<Msg>>,
}

impl RecorderSink {
    pub fn output(&self, bytes: &[u8]) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Msg::Output(bytes.to_vec(), Instant::now()));
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Msg::Resize(cols, rows, Instant::now()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_matches_swift() {
        let h = header(80, 24, 1_700_000_000, Some("zsh"), "/bin/zsh", Some(2.0));
        assert_eq!(
            h,
            "{\"env\":{\"SHELL\":\"/bin/zsh\",\"TERM\":\"xterm-256color\"},\"height\":24,\"idle_time_limit\":2.0,\
             \"timestamp\":1700000000,\"title\":\"zsh\",\"version\":2,\"width\":80}\n"
        );
        let plain = header(10, 5, 1, None, "/bin/sh", Some(0.0));
        assert!(!plain.contains("title") && !plain.contains("idle_time_limit"));
    }

    #[test]
    fn events_escape_control_characters() {
        assert_eq!(output_event(1.5, "a\u{1b}[0m\n\"\\"), "[1.500000, \"o\", \"a\\u001b[0m\\n\\\"\\\\\"]\n");
        assert_eq!(resize_event(-1.0, 100, 30), "[0.000000, \"r\", \"100x30\"]\n");
        assert_eq!(marker_event(2.0, "x\u{7f}"), "[2.000000, \"m\", \"x\\u007f\"]\n");
    }

    #[test]
    fn utf8_carry_holds_back_split_sequences() {
        let euro = "€".as_bytes();
        let mut carry = Utf8Carry::default();
        assert_eq!(carry.decode(&[b'a', euro[0], euro[1]]), "a");
        assert_eq!(carry.decode(&[euro[2], b'b']), "€b");
        assert_eq!(carry.decode(&[0xF0, 0x9F]), "");
        assert_eq!(carry.flush(), "\u{fffd}");
        assert_eq!(carry.flush(), "");
    }

    #[test]
    fn file_names_follow_the_template() {
        assert_eq!(
            file_name(DEFAULT_TEMPLATE, "vim: main.rs", None, "2026-01-02", "030405"),
            "2026-01-02-030405-vim-main-rs"
        );
        assert_eq!(file_name("{dir} {title}", "", Some("/Users/me/my app"), "d", "t"), "my-app");
        assert_eq!(file_name("{title}", "///", None, "2026-01-02", "030405"), "2026-01-02-030405");
        let long = "x".repeat(60);
        assert_eq!(file_name("{title}", &long, None, "d", "t").len(), 40);
    }

    #[test]
    fn local_stamp_formats_the_epoch() {
        let (day, time) = local_stamp(0);
        assert_eq!(day.len(), 10);
        assert_eq!(time.len(), 6);
    }

    #[test]
    fn folder_expands_the_tilde() {
        let home = Path::new("/home/me");
        assert_eq!(folder("", home, PathBuf::from("/d")), PathBuf::from("/d"));
        assert_eq!(folder("~/casts", home, PathBuf::from("/d")), PathBuf::from("/home/me/casts"));
        assert_eq!(folder("/x", home, PathBuf::from("/d")), PathBuf::from("/x"));
    }

    #[test]
    fn recorder_masks_secrets_when_asked() {
        let dir = std::env::temp_dir().join(format!("boo-rec-redact-{}", std::process::id()));
        for redact in [true, false] {
            let title = Some("API_KEY=abcdefgh");
            let rec = Recorder::start(unique_path(&dir, "t"), 80, 24, title, None, redact).unwrap();
            for c in "API_KEY=abcdefgh\r\n".chars() {
                rec.output(c.to_string().as_bytes());
            }
            rec.marker("API_KEY=abcdefgh");
            rec.output(b"API_KEY=abcdefgh");
            let text = fs::read_to_string(rec.finish()).unwrap();
            assert_eq!(text.contains("********"), redact, "{text}");
            assert_eq!(text.contains("abcdefgh"), !redact, "{text}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recorder_writes_a_playable_file() {
        let dir = std::env::temp_dir().join(format!("boo-rec-{}", std::process::id()));
        let path = unique_path(&dir, "test");
        let rec = Recorder::start(path.clone(), 80, 24, Some("t"), None, true).unwrap();
        let sink = rec.sink();
        sink.output("hé".as_bytes());
        sink.resize(80, 24);
        sink.resize(100, 30);
        rec.marker("m1");
        drop(sink);
        let out = rec.finish();
        let text = fs::read_to_string(&out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4, "{text}");
        assert!(lines[1].ends_with("\"o\", \"hé\"]"));
        assert!(lines[2].ends_with("\"r\", \"100x30\"]"));
        assert!(lines[3].ends_with("\"m\", \"m1\"]"));
        assert_eq!(unique_path(&dir, "test"), dir.join("test-2.cast"));
        let _ = fs::remove_dir_all(&dir);
    }
}
