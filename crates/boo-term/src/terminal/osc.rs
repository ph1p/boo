//! Scanner for the sequences alacritty leaves to us (OSC 7, 133, 7501, 7577, `BOO_CMD`, RIS).

use crate::program_status::{self, Report};

use super::{MarkKind, COMMAND_PREFIX};

/// What [`OscScanner`] found in an OSC sequence.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum OscHit {
    /// OSC 7: the working directory.
    Cwd(String),
    /// OSC 133, or Boo's `BOO_CMD` command reports: shell-integration marks.
    Marks(Vec<MarkKind>),
    /// Boo's `cmd_start`: the output starts; the command it reported.
    Start(String),
    /// OSC 7501: a status report.
    Status(Report),
    /// OSC 7501 `?`: the terminator the reply must end with.
    StatusQuery(&'static str),
    /// OSC 52 `?`: a clipboard read; the selector the reply names and its terminator.
    ClipboardQuery(char, &'static str),
    /// OSC 7577: a resume report.
    Resume(String),
    /// RIS (`ESC c`).
    Reset,
}

/// Finds the sequences alacritty does not handle for us (OSC 7, 133, 7501,
/// 7577, Boo's `BOO_CMD` titles and RIS) in a byte stream, across `feed`
/// boundaries.
#[derive(Default)]
pub(super) struct OscScanner {
    state: OscState,
    buf: Vec<u8>,
    /// The sequence outgrew [`OSC_MAX`]; it is dropped.
    overflow: bool,
}

#[derive(Default, PartialEq, Eq)]
enum OscState {
    #[default]
    Ground,
    Esc,
    Osc,
    OscEsc,
}

const OSC_MAX: usize = 16 * 1024;

impl OscScanner {
    /// The sequences that end in `bytes`, with the offset just past each.
    pub(super) fn scan(&mut self, bytes: &[u8]) -> Vec<(usize, OscHit)> {
        let mut found = Vec::new();
        for (i, &b) in bytes.iter().enumerate() {
            self.state = match (&self.state, b) {
                (OscState::Ground, 0x1b) => OscState::Esc,
                (OscState::Ground, 0x9d) => self.start(),
                (OscState::Ground, _) => OscState::Ground,
                (OscState::Esc, b']') => self.start(),
                (OscState::Esc, 0x1b) => OscState::Esc,
                (OscState::Esc, b'c') => {
                    found.push((i + 1, OscHit::Reset));
                    OscState::Ground
                }
                (OscState::Esc, _) => OscState::Ground,
                (OscState::Osc, 0x07) => self.finish(i + 1, "\x07", &mut found),
                (OscState::Osc, 0x9c) => self.finish(i + 1, "\x1b\\", &mut found),
                (OscState::Osc, 0x1b) => OscState::OscEsc,
                (OscState::Osc, _) => {
                    if self.buf.len() < OSC_MAX {
                        self.buf.push(b);
                    } else {
                        self.overflow = true;
                    }
                    OscState::Osc
                }
                (OscState::OscEsc, b'\\') => self.finish(i + 1, "\x1b\\", &mut found),
                (OscState::OscEsc, b']') => self.start(),
                (OscState::OscEsc, _) => OscState::Ground,
            };
        }
        found
    }

    fn start(&mut self) -> OscState {
        self.buf.clear();
        self.overflow = false;
        OscState::Osc
    }

    fn finish(&mut self, end: usize, terminator: &'static str, found: &mut Vec<(usize, OscHit)>) -> OscState {
        let hit = match self.buf.as_slice() {
            _ if self.overflow => None,
            b"7501;?" => Some(OscHit::StatusQuery(terminator)),
            payload => match clipboard_query(payload) {
                Some(selector) => Some(OscHit::ClipboardQuery(selector, terminator)),
                None => osc_hit(payload),
            },
        };
        found.extend(hit.map(|hit| (end, hit)));
        self.buf.clear();
        OscState::Ground
    }
}

/// The selector of an OSC 52 read (`52;<selector>;?`); `c` when it names none.
pub(super) fn clipboard_query(payload: &[u8]) -> Option<char> {
    let selector = payload.strip_prefix(b"52;")?.strip_suffix(b";?")?;
    match selector.first() {
        None => Some('c'),
        Some(&b) if b.is_ascii_alphanumeric() => Some(b as char),
        Some(_) => None,
    }
}

pub(super) fn osc_hit(payload: &[u8]) -> Option<OscHit> {
    if let Some(body) = payload.strip_prefix(b"7501;") {
        return program_status::parse(body).map(OscHit::Status);
    }
    if let Some(body) = payload.strip_prefix(b"7577;") {
        return std::str::from_utf8(body).ok().map(|body| OscHit::Resume(body.to_string()));
    }
    if let Some(url) = payload.strip_prefix(b"7;") {
        return parse_file_url(url).map(OscHit::Cwd);
    }
    if let Some(mark) = payload.strip_prefix(b"133;") {
        let mut fields = mark.split(|&b| b == b';');
        let kind = match fields.next()? {
            b"A" => MarkKind::Prompt,
            b"B" => MarkKind::Input,
            b"C" => MarkKind::Output,
            b"D" => MarkKind::End(fields.next().and_then(|code| std::str::from_utf8(code).ok()?.trim().parse().ok())),
            _ => return None,
        };
        return Some(OscHit::Marks(vec![kind]));
    }
    // Boo's own scripts send no OSC 133: `cmd_start` (preexec) is where the
    // output starts, `cmd_end` (precmd) where it ends and the next prompt starts.
    let report = payload.strip_prefix(b"2;").or_else(|| payload.strip_prefix(b"0;"))?;
    let report = report.strip_prefix(COMMAND_PREFIX.as_bytes())?;
    if let Some(command) = report.strip_prefix(b"cmd_start;") {
        Some(OscHit::Start(String::from_utf8_lossy(command).into_owned()))
    } else if let Some(code) = report.strip_prefix(b"cmd_end;") {
        let code = std::str::from_utf8(code).ok().and_then(|code| code.trim().parse().ok());
        Some(OscHit::Marks(vec![MarkKind::End(code), MarkKind::Prompt]))
    } else {
        None
    }
}

/// `file://host/path` (or a bare path) to a decoded path; `/C:/x` becomes `C:/x`.
pub(super) fn parse_file_url(url: &[u8]) -> Option<String> {
    let url = std::str::from_utf8(url).ok()?;
    let path = match url.strip_prefix("file://") {
        Some(rest) => &rest[rest.find('/')?..],
        None if url.starts_with('/') => url,
        None => return None,
    };
    let decoded = percent_decode(path)?;
    let bytes = decoded.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        return Some(decoded[1..].to_string());
    }
    Some(decoded)
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        if let (b'%', Some(Ok(byte))) = (bytes[i], hex.map(|h| u8::from_str_radix(h, 16))) {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}
