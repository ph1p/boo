//! OSC 7501, the Program Status protocol: programs report what they are
//! doing (idle, working, done, blocked, error), one record per id.
//!
//! Specification: <https://www.superlogical.com/rex/docs/build/program-status>

use std::collections::BTreeMap;

use base64::alphabet::STANDARD;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use base64::engine::DecodePaddingMode;
use base64::Engine;

/// Reply to the support query `OSC 7501 ; ?`.
pub(crate) const QUERY_REPLY: &str = "?:states=idle,working,done,blocked,error:kinds=permission,question,auth";

/// The longest body (after `7501;`), leaving room for `ESC ] 7501;` and `ESC \`.
pub(crate) const MAX_BODY: usize = 4096 - "\x1b]7501;".len() - "\x1b\\".len();
const MAX_KEY: usize = 16;
const MAX_APP: usize = 32;
const MAX_TITLE_ENCODED: usize = 256;
const MAX_TITLE: usize = 192;
const MAX_MSG_ENCODED: usize = 2732;
const MAX_MSG: usize = 2048;
const MAX_ID: usize = 128;
const MAX_ID_SEGMENT: usize = 32;
const MAX_ID_DEPTH: usize = 8;
const MAX_RECORDS: usize = 256;

const BASE64: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// What a program is doing, most urgent last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProgramState {
    Idle,
    Done,
    Working,
    Error,
    Blocked,
}

impl ProgramState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Done => "done",
            Self::Working => "working",
            Self::Error => "error",
            Self::Blocked => "blocked",
        }
    }
}

/// What a blocked program needs from the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockedKind {
    Permission,
    Question,
    Auth,
}

/// One program's status, with `app` inherited from its ancestors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramStatus {
    pub state: ProgramState,
    pub kind: Option<BlockedKind>,
    pub progress: Option<u8>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
}

/// A parsed OSC 7501 body.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Report {
    /// Replaces the record at `id` (`""` is the root record).
    Set { id: String, status: ProgramStatus },
    /// Removes the record at `id` and its subtree; `None` removes every record.
    Clear(Option<String>),
}

/// Parses an OSC 7501 body; `None` when the report must be ignored.
pub(crate) fn parse(body: &[u8]) -> Option<Report> {
    if body.len() > MAX_BODY {
        return None;
    }
    // `?` is a query, which the scanner answers.
    if body == b"?" {
        return None;
    }
    let body = std::str::from_utf8(body).ok()?;
    let pairs: Vec<(&str, &str)> = body
        .split(':')
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (key.trim_ascii(), value.trim_ascii()))
        .collect();
    // Limits hold for every pair, even one a later pair replaces.
    for &(key, value) in &pairs {
        let limit = match key {
            "app" => MAX_APP,
            "title" => MAX_TITLE_ENCODED,
            "msg" => MAX_MSG_ENCODED,
            _ => usize::MAX,
        };
        if key.len() > MAX_KEY || value.len() > limit || (key == "id" && !valid_id(value)) {
            return None;
        }
    }
    let last = |name: &str| pairs.iter().rev().find(|(key, value)| *key == name && is_value(value)).map(|p| p.1);
    let id = last("id").map(str::to_string);
    let state = match last("state")? {
        "clear" => return Some(Report::Clear(id)),
        "idle" => ProgramState::Idle,
        "working" => ProgramState::Working,
        "done" => ProgramState::Done,
        "blocked" => ProgramState::Blocked,
        "error" => ProgramState::Error,
        _ => return None,
    };
    let title = last("title").map(decode_text).transpose().ok()?.flatten();
    if title.as_ref().is_some_and(|title| title.len() > MAX_TITLE) {
        return None;
    }
    let msg = last("msg").map(decode_text).transpose().ok()?.flatten();
    if msg.as_ref().is_some_and(|msg| msg.len() > MAX_MSG) {
        return None;
    }
    let kind = match (state, last("kind")) {
        (ProgramState::Blocked, Some("permission")) => Some(BlockedKind::Permission),
        (ProgramState::Blocked, Some("question")) => Some(BlockedKind::Question),
        (ProgramState::Blocked, Some("auth")) => Some(BlockedKind::Auth),
        _ => None,
    };
    let progress = match state {
        ProgramState::Working | ProgramState::Blocked => last("progress").and_then(parse_progress),
        _ => None,
    };
    let app = last("app").filter(|app| is_name(app)).map(str::to_string);
    Some(Report::Set { id: id.unwrap_or_default(), status: ProgramStatus { state, kind, progress, app, title, msg } })
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-')
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(is_name_byte)
}

fn is_value(s: &&str) -> bool {
    s.bytes().all(|b| is_name_byte(b) || matches!(b, b',' | b'/' | b'='))
}

fn valid_id(id: &str) -> bool {
    id.len() <= MAX_ID
        && id.split('/').count() <= MAX_ID_DEPTH
        && id.split('/').all(|segment| segment.len() <= MAX_ID_SEGMENT && is_name(segment))
}

fn parse_progress(value: &str) -> Option<u8> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse::<u8>().ok().filter(|&n| n <= 100)
}

/// Base64 UTF-8 text without control characters (`None` when empty); an
/// error discards the whole report.
fn decode_text(encoded: &str) -> Result<Option<String>, ()> {
    if encoded.is_empty() {
        return Ok(None);
    }
    let text = BASE64.decode(encoded).ok().and_then(|bytes| String::from_utf8(bytes).ok()).ok_or(())?;
    if text.chars().any(char::is_control) {
        return Err(());
    }
    Ok(Some(text))
}

/// The status records of one terminal.
#[derive(Default)]
pub(crate) struct ProgramStatusStore {
    /// By id, with the tick of their last update.
    records: BTreeMap<String, (ProgramStatus, u64)>,
    tick: u64,
}

impl ProgramStatusStore {
    pub(crate) fn apply(&mut self, report: Report) {
        match report {
            Report::Clear(None) => self.records.clear(),
            Report::Clear(Some(id)) => self.records.retain(|key, _| !in_subtree(key, &id)),
            Report::Set { id, status } => {
                self.tick += 1;
                self.records.insert(id, (status, self.tick));
                if self.records.len() > MAX_RECORDS {
                    let oldest = self.records.iter().min_by_key(|(_, (_, tick))| *tick).map(|(id, _)| id.clone());
                    if let Some(oldest) = oldest {
                        self.records.remove(&oldest);
                    }
                }
            }
        }
    }

    /// A prompt appeared or the program exited: what was running or waiting is over.
    pub(crate) fn program_ended(&mut self) {
        self.records.retain(|_, (status, _)| !matches!(status.state, ProgramState::Working | ProgramState::Blocked));
    }

    /// RIS (`ESC c`) resets the terminal.
    pub(crate) fn reset(&mut self) {
        self.records.clear();
    }

    /// The most urgent record (the latest among equals), with its inherited `app`.
    pub(crate) fn summary(&self) -> Option<ProgramStatus> {
        let (id, (status, _)) = self.records.iter().max_by_key(|(_, (status, tick))| (status.state, *tick))?;
        let mut status = status.clone();
        if status.app.is_none() {
            status.app = self.inherited_app(id);
        }
        Some(status)
    }

    fn inherited_app(&self, id: &str) -> Option<String> {
        let mut id = id;
        while !id.is_empty() {
            id = id.rfind('/').map_or("", |slash| &id[..slash]);
            if let Some(app) = self.records.get(id).and_then(|(status, _)| status.app.clone()) {
                return Some(app);
            }
        }
        None
    }
}

/// Whether `key` is `id` or beneath it; the root record (`""`) holds every record.
fn in_subtree(key: &str, id: &str) -> bool {
    id.is_empty() || key == id || key.strip_prefix(id).is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(body: &str) -> ProgramStatus {
        match parse(body.as_bytes()) {
            Some(Report::Set { status, .. }) => status,
            other => panic!("{body}: {other:?}"),
        }
    }

    #[test]
    fn query_and_minimal_report() {
        assert_eq!(parse(b"?"), None);
        let status = set("state=idle");
        assert_eq!(status.state, ProgramState::Idle);
        assert_eq!(
            (status.kind, status.progress, status.app, status.title, status.msg),
            (None, None, None, None, None)
        );
    }

    #[test]
    fn all_keys() {
        let body = "state=blocked:kind=permission:progress=42:id=tf/plan:app=terraform\
                    :title=UGxhbg==:msg=QXBwbHkgMyB0byBhZGQsIDEgdG8gY2hhbmdlLCAwIHRvIGRlc3Ryb3k/";
        let Some(Report::Set { id, status }) = parse(body.as_bytes()) else { panic!() };
        assert_eq!(id, "tf/plan");
        assert_eq!(status.kind, Some(BlockedKind::Permission));
        assert_eq!(status.progress, Some(42));
        assert_eq!(status.app.as_deref(), Some("terraform"));
        assert_eq!(status.title.as_deref(), Some("Plan"));
        assert_eq!(status.msg.as_deref(), Some("Apply 3 to add, 1 to change, 0 to destroy?"));
    }

    #[test]
    fn lenient_pairs_strict_report() {
        assert_eq!(set("state=done:msg=UGxhbg").msg.as_deref(), Some("Plan"), "padding is optional");
        let status = set(" state = working :\tapp=cargo\t:future=yes:oops");
        assert_eq!((status.state, status.app.as_deref()), (ProgramState::Working, Some("cargo")));
        assert_eq!(set("state=idle:app=a:state=done:app=b").app.as_deref(), Some("b"), "last value wins");
        assert_eq!(set("state=done:progress=5:kind=auth").progress, None, "progress only while working or blocked");
        assert_eq!(set("state=working:progress=101").progress, None);
        assert_eq!(set("state=blocked:kind=other").kind, None);
        assert_eq!(set("state=idle:app=a b").app, None, "a value outside the alphabet is skipped");

        assert_eq!(parse(b"app=x"), None, "state is required");
        assert_eq!(parse(b"state=sleeping"), None);
        assert_eq!(parse(b"state=idle:id=a//b"), None);
        assert_eq!(parse(b"state=clear:id=a b"), None, "a bad id never falls back to the root");
        assert_eq!(parse(format!("state=idle:id={}", ["a"; 9].join("/")).as_bytes()), None);
        assert_eq!(parse(format!("state=idle:{}=1", "k".repeat(17)).as_bytes()), None);
        assert_eq!(parse(b"state=idle:msg=AQ=="), None, "control characters discard the report");
        assert_eq!(parse(b"state=idle:title=@@@"), parse(b"state=idle"), "a value outside the alphabet is skipped");
        assert_eq!(parse(b"state=idle:title=Zm9v="), None, "bad padding");
        assert_eq!(parse(&[b'x'; MAX_BODY + 1]), None);
        let msg = |len: usize| format!("state=idle:msg={}", BASE64.encode("m".repeat(len)));
        assert!(parse(msg(MAX_MSG).as_bytes()).is_some());
        assert_eq!(parse(msg(MAX_MSG + 1).as_bytes()), None, "decoded msg over 2048 bytes");
    }

    #[test]
    fn records_replace_inherit_and_clear() {
        let mut store = ProgramStatusStore::default();
        let apply = |store: &mut ProgramStatusStore, body: &str| store.apply(parse(body.as_bytes()).unwrap());
        apply(&mut store, "state=working:app=deploy");
        apply(&mut store, "state=done:id=eu");
        apply(&mut store, "state=blocked:id=eu/west:kind=question");
        let top = store.summary().unwrap();
        assert_eq!((top.state, top.app.as_deref()), (ProgramState::Blocked, Some("deploy")));

        apply(&mut store, "state=clear:id=eu");
        assert_eq!(store.summary().unwrap().state, ProgramState::Working);
        store.program_ended();
        assert_eq!(store.summary(), None);

        apply(&mut store, "state=error");
        apply(&mut store, "state=working:id=euro");
        apply(&mut store, "state=clear:id=eu");
        assert_eq!(store.records.len(), 2, "eu is not a parent of euro");
        apply(&mut store, "state=clear");
        assert_eq!(store.summary(), None);

        apply(&mut store, "state=done");
        store.reset();
        assert_eq!(store.summary(), None);
    }

    #[test]
    fn full_store_drops_the_least_recently_updated() {
        let mut store = ProgramStatusStore::default();
        for n in 0..=MAX_RECORDS {
            store.apply(parse(format!("state=idle:id=r{n}").as_bytes()).unwrap());
        }
        assert_eq!(store.records.len(), MAX_RECORDS);
        assert!(!store.records.contains_key("r0"));
    }
}
