//! The pure parts of tmux support: control-mode (`tmux -CC`) notification
//! lines, the window layout grammar, octal unescaping, the bridge framing
//! (Swift's `TmuxProtocol`) and the session list (Swift's `TmuxSessions`).
//! No I/O except [`local_sessions`], which runs `tmux list-sessions`.

use crate::{Id, SplitDirection, SplitTree};
use std::collections::{HashMap, HashSet};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CellSize {
    pub columns: usize,
    pub rows: usize,
}

impl CellSize {
    pub fn new(columns: usize, rows: usize) -> Self {
        Self { columns, rows }
    }
}

// MARK: - Lines

/// One control-mode notification line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// Opens a command reply. `from_client` is false for the reply to the
    /// command that started tmux, which no queued command is waiting for.
    Begin {
        number: String,
        from_client: bool,
    },
    End {
        number: String,
    },
    Error {
        number: String,
    },
    Output {
        pane: String,
        data: Vec<u8>,
    },
    /// `layout` is the window's full layout, even while a pane is zoomed;
    /// `zoomed` is set when one pane fills the window.
    LayoutChange {
        window: String,
        layout: String,
        zoomed: bool,
    },
    WindowAdd {
        window: String,
    },
    WindowClose {
        window: String,
    },
    WindowRenamed {
        window: String,
        name: String,
    },
    /// The active pane of `window` changed.
    WindowPaneChanged {
        window: String,
        pane: String,
    },
    /// The current window of `session` changed.
    SessionWindowChanged {
        session: String,
        window: String,
    },
    SessionChanged {
        id: String,
        name: String,
    },
    SessionRenamed {
        id: String,
        name: String,
    },
    /// A session was created or destroyed.
    SessionsChanged,
    /// A `refresh-client -B` subscription's value changed; `pane` is empty
    /// for session and window subscriptions.
    SubscriptionChanged {
        name: String,
        pane: String,
        value: String,
    },
    /// Flow control (`pause-after`): tmux stopped a pane's output.
    Pause {
        pane: String,
    },
    /// Flow control: tmux resumed a pane's output.
    Resume {
        pane: String,
    },
    PasteBufferChanged {
        name: String,
    },
    Exit,
    Other,
}

const OUTPUT_PREFIX: &[u8] = b"%output ";
const EXTENDED_OUTPUT_PREFIX: &[u8] = b"%extended-output ";
const EXTENDED_MARKER: &[u8] = b" : ";
const HEX_DIGITS: &[u8] = b"0123456789abcdef";

/// Parses one line of control-mode output (without its newline).
pub fn parse(line: &[u8]) -> Line {
    if line.first() != Some(&b'%') {
        return Line::Other;
    }
    if let Some(rest) = line.strip_prefix(OUTPUT_PREFIX) {
        return output(rest, false);
    }
    if let Some(rest) = line.strip_prefix(EXTENDED_OUTPUT_PREFIX) {
        return output(rest, true);
    }
    let text = String::from_utf8_lossy(line);
    let words: Vec<&str> = text.split(' ').collect();
    let arg = |i: usize| words.get(i).copied().unwrap_or_default().to_string();
    let rest = |i: usize| if i < words.len() { words[i..].join(" ") } else { String::new() };
    match words[0] {
        "%begin" => Line::Begin { number: arg(2), from_client: arg(3).parse::<i64>().unwrap_or(0) & 1 == 1 },
        "%end" => Line::End { number: arg(2) },
        "%error" => Line::Error { number: arg(2) },
        "%layout-change" => Line::LayoutChange { window: arg(1), layout: arg(2), zoomed: arg(4).contains('Z') },
        "%window-add" => Line::WindowAdd { window: arg(1) },
        "%window-close" | "%unlinked-window-close" => Line::WindowClose { window: arg(1) },
        "%window-renamed" => Line::WindowRenamed { window: arg(1), name: rest(2) },
        "%window-pane-changed" => Line::WindowPaneChanged { window: arg(1), pane: arg(2) },
        "%session-window-changed" => Line::SessionWindowChanged { session: arg(1), window: arg(2) },
        "%session-changed" => Line::SessionChanged { id: arg(1), name: rest(2) },
        "%session-renamed" => Line::SessionRenamed { id: arg(1), name: rest(2) },
        "%sessions-changed" => Line::SessionsChanged,
        "%subscription-changed" => subscription(&words[1..]),
        "%pause" => Line::Pause { pane: arg(1) },
        "%continue" => Line::Resume { pane: arg(1) },
        "%paste-buffer-changed" => Line::PasteBufferChanged { name: rest(1) },
        "%exit" => Line::Exit,
        _ => Line::Other,
    }
}

/// `name $session @window index %pane ... : value`; the value may hold spaces.
fn subscription(words: &[&str]) -> Line {
    let Some(marker) = words.iter().position(|word| *word == ":").filter(|marker| *marker > 0) else {
        return Line::Other;
    };
    let fields = &words[..marker];
    let pane = if fields.len() > 4 && fields[4].starts_with('%') { fields[4].to_string() } else { String::new() };
    let value = words[marker + 1..].join(" ");
    Line::SubscriptionChanged { name: fields[0].to_string(), pane, value }
}

/// `%N data` or, extended, `%N age ... : data`.
fn output(rest: &[u8], extended: bool) -> Line {
    let Some(space) = rest.iter().position(|byte| *byte == b' ') else { return Line::Other };
    let pane = String::from_utf8_lossy(&rest[..space]).into_owned();
    let mut data = &rest[space + 1..];
    if extended {
        let Some(at) = data.windows(EXTENDED_MARKER.len()).position(|window| window == EXTENDED_MARKER) else {
            return Line::Other;
        };
        data = &data[at + EXTENDED_MARKER.len()..];
    }
    Line::Output { pane, data: unescape(data) }
}

/// tmux writes bytes below space and backslash as `\ooo`; `capture-pane -C`
/// also writes backslash as `\\`.
pub fn unescape(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        if src[i] == b'\\' && i + 1 < src.len() {
            if src[i + 1] == b'\\' {
                out.push(b'\\');
                i += 2;
                continue;
            }
            if i + 3 < src.len() {
                let digits = &src[i + 1..=i + 3];
                if digits.iter().all(|digit| (b'0'..=b'7').contains(digit)) {
                    out.push(digits.iter().fold(0u8, |value, digit| value.wrapping_mul(8).wrapping_add(digit - b'0')));
                    i += 4;
                    continue;
                }
            }
        }
        out.push(src[i]);
        i += 1;
    }
    out
}

/// Drops screen's window-name sequence (`ESC k name ESC \`), which tmux
/// passes through in `%output` but a terminal would print as text. Keeps
/// state, as a sequence can span several `%output` lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NameSequenceFilter {
    state: FilterState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FilterState {
    #[default]
    Text,
    Escape,
    Name,
    NameEscape,
}

impl NameSequenceFilter {
    pub fn filter(&mut self, bytes: &[u8]) -> Vec<u8> {
        if self.state == FilterState::Text && !bytes.contains(&0x1B) {
            return bytes.to_vec();
        }
        let mut out = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            self.state = match (self.state, byte) {
                (FilterState::Text, 0x1B) => FilterState::Escape,
                (FilterState::Text, _) => {
                    out.push(byte);
                    FilterState::Text
                }
                (FilterState::Escape, b'k') => FilterState::Name,
                (FilterState::Escape, 0x1B) => {
                    out.push(0x1B);
                    FilterState::Escape
                }
                (FilterState::Escape, _) => {
                    out.extend([0x1B, byte]);
                    FilterState::Text
                }
                (FilterState::Name, 0x1B) => FilterState::NameEscape,
                (FilterState::Name, _) => FilterState::Name,
                (FilterState::NameEscape, b'\\') => FilterState::Text,
                (FilterState::NameEscape, 0x1B) => FilterState::NameEscape,
                (FilterState::NameEscape, _) => FilterState::Name,
            };
        }
        out
    }
}

// MARK: - Layout

/// A window layout such as `b25d,80x24,0,0{40x24,0,0,0,39x24,41,0,1}`:
/// `{}` lays children side by side, `[]` top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Layout {
    Pane { id: String, size: CellSize },
    Split { side_by_side: bool, size: CellSize, children: Vec<Layout> },
}

impl Layout {
    pub fn size(&self) -> CellSize {
        match self {
            Layout::Pane { size, .. } | Layout::Split { size, .. } => *size,
        }
    }

    /// tmux pane ids (`%N`), in layout order.
    pub fn pane_ids(&self) -> Vec<String> {
        match self {
            Layout::Pane { id, .. } => vec![id.clone()],
            Layout::Split { children, .. } => children.iter().flat_map(Layout::pane_ids).collect(),
        }
    }

    /// Each pane's size; the first wins when an id repeats.
    pub fn pane_sizes(&self) -> HashMap<String, CellSize> {
        let mut sizes = HashMap::new();
        self.collect_sizes(&mut sizes);
        sizes
    }

    fn collect_sizes(&self, sizes: &mut HashMap<String, CellSize>) {
        match self {
            Layout::Pane { id, size } => {
                sizes.entry(id.clone()).or_insert(*size);
            }
            Layout::Split { children, .. } => children.iter().for_each(|child| child.collect_sizes(sizes)),
        }
    }
}

/// Parses a window layout; None when it is malformed.
pub fn parse_layout(text: &str) -> Option<Layout> {
    let mut bytes = text.as_bytes();
    // Drop the leading checksum ("b25d,").
    if let Some(comma) = bytes.iter().position(|byte| *byte == b',') {
        if !bytes[..comma].contains(&b'x') {
            bytes = &bytes[comma + 1..];
        }
    }
    let mut i = 0;
    let layout = parse_cell(bytes, &mut i)?;
    (i == bytes.len()).then_some(layout)
}

fn parse_cell(b: &[u8], i: &mut usize) -> Option<Layout> {
    let w = number(b, i)?;
    expect(b, i, b'x').then_some(())?;
    let h = number(b, i)?;
    expect(b, i, b',').then_some(())?;
    number(b, i)?;
    expect(b, i, b',').then_some(())?;
    number(b, i)?;
    let size = CellSize::new(w, h);
    match *b.get(*i)? {
        b',' => {
            *i += 1;
            let id = number(b, i)?;
            Some(Layout::Pane { id: format!("%{id}"), size })
        }
        open @ (b'{' | b'[') => {
            let side_by_side = open == b'{';
            let close = if side_by_side { b'}' } else { b']' };
            *i += 1;
            let mut children = Vec::new();
            loop {
                children.push(parse_cell(b, i)?);
                if !expect(b, i, b',') {
                    break;
                }
            }
            expect(b, i, close).then_some(())?;
            Some(Layout::Split { side_by_side, size, children })
        }
        _ => None,
    }
}

fn number(b: &[u8], i: &mut usize) -> Option<usize> {
    let start = *i;
    while *i < b.len() && b[*i].is_ascii_digit() {
        *i += 1;
    }
    if *i == start {
        return None;
    }
    std::str::from_utf8(&b[start..*i]).ok()?.parse().ok()
}

fn expect(b: &[u8], i: &mut usize, c: u8) -> bool {
    if b.get(*i) == Some(&c) {
        *i += 1;
        true
    } else {
        false
    }
}

/// The layout as Boo's binary split tree; an n-way split nests to the right.
pub fn split_tree(layout: &Layout, leaf_id: &mut dyn FnMut(&str) -> Id) -> SplitTree {
    match layout {
        Layout::Pane { id, .. } => SplitTree::Leaf(leaf_id(id)),
        Layout::Split { side_by_side, children, .. } => nest(children, *side_by_side, leaf_id),
    }
}

fn nest(children: &[Layout], side_by_side: bool, leaf_id: &mut dyn FnMut(&str) -> Id) -> SplitTree {
    let Some((first, rest)) = children.split_first() else { return SplitTree::Leaf(Id::new()) };
    if rest.is_empty() {
        return split_tree(first, leaf_id);
    }
    let extent = |layout: &Layout| if side_by_side { layout.size().columns } else { layout.size().rows };
    let rest_extent = rest.iter().map(extent).sum::<usize>() + rest.len() - 1;
    let ratio = extent(first) as f64 / (extent(first) + rest_extent).max(1) as f64;
    SplitTree::Split {
        direction: if side_by_side { SplitDirection::Horizontal } else { SplitDirection::Vertical },
        first: Box::new(split_tree(first, leaf_id)),
        second: Box::new(nest(rest, side_by_side, leaf_id)),
        ratio,
    }
}

/// The tmux client size that gives each leaf its size, counting a one-cell
/// divider between siblings. None until every leaf's size is known.
pub fn client_size(tree: &SplitTree, sizes: &HashMap<Id, CellSize>) -> Option<CellSize> {
    match tree {
        SplitTree::Leaf(id) => sizes.get(id).copied(),
        SplitTree::Split { direction, first, second, .. } => {
            let a = client_size(first, sizes)?;
            let b = client_size(second, sizes)?;
            Some(if *direction == SplitDirection::Horizontal {
                CellSize::new(a.columns + 1 + b.columns, a.rows.max(b.rows))
            } else {
                CellSize::new(a.columns.max(b.columns), a.rows + 1 + b.rows)
            })
        }
    }
}

// MARK: - Commands

/// `list-windows -F` format; the name goes last, as it may hold spaces.
pub const WINDOW_FORMAT: &str =
    "#{window_id} #{window_active} #{window_layout} #{pane_id} #{window_zoomed_flag} #{window_name}";

/// A line printed with [`WINDOW_FORMAT`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: String,
    pub active: bool,
    pub layout: String,
    /// The window's active pane (`%N`).
    pub active_pane: String,
    pub zoomed: bool,
    pub name: String,
}

pub fn window_info(line: &str) -> Option<WindowInfo> {
    let parts: Vec<&str> = line.splitn(6, ' ').collect();
    if parts.len() < 5 || !parts[0].starts_with('@') || !parts[3].starts_with('%') {
        return None;
    }
    Some(WindowInfo {
        id: parts[0].to_string(),
        active: parts[1] == "1",
        layout: parts[2].to_string(),
        active_pane: parts[3].to_string(),
        zoomed: parts[4] == "1",
        name: parts.get(5).copied().unwrap_or_default().to_string(),
    })
}

/// `#{version}` as a comparable number: "3.6b" is 3.6, "next-3.4" is 3.4.
/// Builds without a number ("master", "openbsd-7.4") count as new.
pub fn version(text: &str) -> f64 {
    let text = text.trim();
    let text = text.strip_prefix("next-").unwrap_or(text);
    let end = text.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(text.len());
    let number = &text[..end];
    if number.is_empty() || text.starts_with("openbsd") {
        return f64::INFINITY;
    }
    number.parse().unwrap_or(f64::INFINITY)
}

/// tmux 3.2 added `refresh-client -B` subscriptions, `-f pause-after` flow
/// control and `move-window -b`.
pub const CONTROL_FEATURES_VERSION: f64 = 3.2;

/// The `move-window` command that puts `window` where it sits in `order`
/// (window ids in the wanted order): after the window before it, or before
/// the one after it when it moved to the front.
pub fn move_window(window: &str, order: &[String]) -> Option<String> {
    let index = order.iter().position(|id| id == window)?;
    if order.len() <= 1 {
        return None;
    }
    if index > 0 {
        return Some(format!("move-window -a -s {window} -t {}", order[index - 1]));
    }
    Some(format!("move-window -b -s {window} -t {}", order[1]))
}

/// The windows to open on attach: the chosen ones (all when `chosen` is
/// None), always including the active window.
pub fn windows_to_open(windows: &[WindowInfo], chosen: Option<&HashSet<String>>) -> Vec<WindowInfo> {
    let Some(chosen) = chosen else { return windows.to_vec() };
    let picked: Vec<WindowInfo> =
        windows.iter().filter(|window| chosen.contains(&window.id) || window.active).cloned().collect();
    if picked.is_empty() {
        windows.iter().take(1).cloned().collect()
    } else {
        picked
    }
}

/// Bytes per `send-keys` command, to keep command lines short.
pub const SEND_KEYS_CHUNK: usize = 256;

/// `send-keys -H` commands that type `bytes` into `pane`.
pub fn send_keys(pane: &str, bytes: &[u8]) -> Vec<String> {
    bytes
        .chunks(SEND_KEYS_CHUNK)
        .map(|chunk| {
            let mut hex = String::with_capacity(chunk.len() * 3);
            for byte in chunk {
                if !hex.is_empty() {
                    hex.push(' ');
                }
                hex.push(HEX_DIGITS[(byte >> 4) as usize] as char);
                hex.push(HEX_DIGITS[(byte & 0xF) as usize] as char);
            }
            format!("send-keys -t {pane} -H {hex}")
        })
        .collect()
}

/// Screen contents from `capture-pane -p -e -J`, then the cursor from
/// `#{cursor_x} #{cursor_y}`, as bytes that redraw the pane.
pub fn redraw(lines: &[Vec<u8>], cursor: Option<&str>) -> Vec<u8> {
    let mut out = b"\x1b[H\x1b[2J".to_vec();
    for (n, line) in lines.iter().enumerate() {
        if n > 0 {
            out.extend([0x0D, 0x0A]);
        }
        out.extend(line);
    }
    out.extend(b"\x1b[0m");
    if let Some(cursor) = cursor {
        let parts: Vec<&str> = cursor.split(' ').filter(|part| !part.is_empty()).collect();
        if let [x, y] = parts.as_slice() {
            if let (Ok(x), Ok(y)) = (x.parse::<usize>(), y.parse::<usize>()) {
                out.extend(format!("\x1b[{};{}H", y + 1, x + 1).bytes());
            }
        }
    }
    out
}

// MARK: - Bridge framing

/// A frame from a bridge process: `[kind u8][length u32 BE][payload]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeFrame {
    Input(Vec<u8>),
    Resize(CellSize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decoded {
    Incomplete,
    Malformed,
    Frame { frame: BridgeFrame, consumed: usize },
}

pub const MAX_FRAME: usize = 64 * 1024;

pub fn encode(frame: &BridgeFrame) -> Vec<u8> {
    let (kind, payload) = match frame {
        BridgeFrame::Input(bytes) => (b'i', bytes.clone()),
        BridgeFrame::Resize(size) => {
            let c = size.columns.min(u16::MAX as usize) as u16;
            let r = size.rows.min(u16::MAX as usize) as u16;
            (b'r', [c.to_be_bytes(), r.to_be_bytes()].concat())
        }
    };
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(kind);
    out.extend((payload.len() as u32).to_be_bytes());
    out.extend(payload);
    out
}

pub fn decode(buffer: &[u8]) -> Decoded {
    if buffer.len() < 5 {
        return Decoded::Incomplete;
    }
    let length = u32::from_be_bytes([buffer[1], buffer[2], buffer[3], buffer[4]]) as usize;
    if length > MAX_FRAME {
        return Decoded::Malformed;
    }
    if buffer.len() < 5 + length {
        return Decoded::Incomplete;
    }
    let payload = &buffer[5..5 + length];
    let consumed = 5 + length;
    match buffer[0] {
        b'i' => Decoded::Frame { frame: BridgeFrame::Input(payload.to_vec()), consumed },
        b'r' if length == 4 => {
            let columns = u16::from_be_bytes([payload[0], payload[1]]) as usize;
            let rows = u16::from_be_bytes([payload[2], payload[3]]) as usize;
            Decoded::Frame { frame: BridgeFrame::Resize(CellSize::new(columns, rows)), consumed }
        }
        _ => Decoded::Malformed,
    }
}

// MARK: - Sessions (Swift's `TmuxSessions`)

/// A tmux session Boo can attach to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub name: String,
    pub windows: usize,
    pub attached: bool,
}

impl Session {
    pub fn summary(&self) -> String {
        let count = if self.windows == 1 { "1 window".to_string() } else { format!("{} windows", self.windows) };
        if self.attached {
            format!("{count}, attached elsewhere")
        } else {
            count
        }
    }
}

/// `list-sessions -F` format for [`parse_sessions`].
pub const LIST_FORMAT: &str = "#{session_name}\t#{session_windows}\t#{session_attached}";

/// Parses `tmux ls -F LIST_FORMAT` output; malformed lines are skipped.
pub fn parse_sessions(output: &str) -> Vec<Session> {
    output
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() != 3 || fields[0].is_empty() {
                return None;
            }
            let windows = fields[1].parse().ok()?;
            Some(Session { name: fields[0].to_string(), windows, attached: fields[2].parse::<i64>().unwrap_or(0) > 0 })
        })
        .collect()
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The shell command that opens `attach` (or a new session) in control
/// mode, on `host` over ssh when given.
pub fn attach_command(attach: Option<&str>, host: Option<&str>) -> String {
    let mut tmux = "tmux -CC new-session".to_string();
    if let Some(name) = attach {
        tmux += &format!(" -A -s {}", shell_quote(name));
    }
    match host {
        None => format!("command {tmux}"),
        Some(host) => format!("ssh -t {} {}", shell_quote(host), shell_quote(&tmux)),
    }
}

/// The shell command that lists a remote host's sessions.
pub fn remote_list_command() -> String {
    format!("tmux list-sessions -F '{LIST_FORMAT}' 2>/dev/null")
}

/// Hosts Boo started tmux on, newest first, at most eight: `hosts` with
/// `host` moved to the front.
pub fn remember_host(hosts: &[String], host: &str) -> Vec<String> {
    std::iter::once(host.to_string()).chain(hosts.iter().filter(|known| *known != host).cloned()).take(8).collect()
}

/// The sessions on the local tmux server: empty when tmux is missing or not
/// running. Blocks; call it off the UI thread.
pub fn local_sessions() -> Vec<Session> {
    match Command::new("tmux").args(["list-sessions", "-F", LIST_FORMAT]).output() {
        Ok(output) if output.status.success() => parse_sessions(&String::from_utf8_lossy(&output.stdout)),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests;
