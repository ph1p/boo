//! The wire format between the app and `boo-server`.
//!
//! A frame is `[u32 len][u8 type][payload]`, big endian; `len` counts the
//! type byte and the payload. Strings and byte blobs are `[u32 len][bytes]`,
//! options a `u8` flag then the value, lists a `u32` count then the items.
//! The client speaks first with [`Msg::Hello`]; majors must match.

use std::io::{self, Read, Write};

pub const MAJOR: u16 = 1;
pub const MINOR: u16 = 4;

/// The build this code belongs to: the release version, or the crate version
/// in a dev build. A daemon from another build runs other code.
pub const BUILD: &str = match option_env!("BOO_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

/// [`Entry::clients`] when the daemon is too old to say.
pub const CLIENTS_UNKNOWN: u16 = u16::MAX;

/// Largest frame accepted, so a corrupt length cannot allocate gigabytes.
pub const MAX_FRAME: usize = 16 << 20;

/// What to run for a new terminal.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SpawnReq {
    pub id: String,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
}

/// One terminal in a [`Msg::Listing`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub pid: u32,
    /// The directory it started in.
    pub cwd: Option<String>,
    pub alive: bool,
    pub cols: u16,
    pub rows: u16,
    pub exit_code: Option<u32>,
    /// Connections attached to the terminal, [`CLIENTS_UNKNOWN`] from a daemon
    /// older than protocol 1.1. Sent after the entries, and only to peers that
    /// speak 1.1 ([`Msg::encode_for`]); a new reader copes with an old daemon.
    pub clients: u16,
    /// Foreground process group leader, 0 when unknown (or a daemon older than
    /// protocol 1.2). A pid on the daemon's machine: never signal or inspect it locally.
    pub fg_pid: u32,
    /// Its command name (`claude`), empty when unknown.
    pub fg_name: String,
    /// Its full command line, arguments joined by spaces; empty when unknown.
    pub fg_cmd: String,
}

/// The answer to [`Msg::Query`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub id: String,
    /// Foreground process group of the terminal; 0 when unknown.
    pub fg_pid: i32,
    /// Working directory of that foreground group's leader.
    pub cwd: Option<String>,
    /// 1 echoes input, 0 does not (password prompt), 2 unknown.
    pub echo: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    // Client to daemon.
    Hello {
        major: u16,
        minor: u16,
    },
    Spawn(SpawnReq),
    /// Subscribe to a terminal; `cols`/`rows` resize it first (0 keeps its size).
    Attach {
        id: String,
        cols: u16,
        rows: u16,
    },
    Input {
        id: String,
        bytes: Vec<u8>,
    },
    Resize {
        id: String,
        cols: u16,
        rows: u16,
    },
    /// Sends `signal` (0 means SIGHUP); the terminal is dropped once it exits.
    Kill {
        id: String,
        signal: i32,
    },
    Detach {
        id: String,
    },
    List,
    Query {
        id: String,
    },
    Ping,
    /// Ends the daemon and every terminal.
    Shutdown,
    // Daemon to client.
    HelloOk {
        major: u16,
        minor: u16,
        pid: u32,
        /// The daemon's [`BUILD`]; empty from a daemon older than protocol 1.3.
        build: String,
    },
    Spawned {
        id: String,
        pid: u32,
    },
    /// The recent output of an attached terminal, before any live [`Msg::Output`].
    /// From protocol 1.4 it also says how the terminal runs, which spares the
    /// attaching client a [`Msg::List`]; `cols` is 0 from an older daemon.
    Replay {
        id: String,
        bytes: Vec<u8>,
        pid: u32,
        /// The size the output was written at, before the attach resized it.
        cols: u16,
        rows: u16,
        alive: bool,
    },
    Output {
        id: String,
        bytes: Vec<u8>,
    },
    Exited {
        id: String,
        code: u32,
        signal: Option<String>,
    },
    Listing(Vec<Entry>),
    Info(Info),
    Pong,
    Error {
        id: Option<String>,
        message: String,
    },
}

const T_HELLO: u8 = 1;
const T_SPAWN: u8 = 2;
const T_ATTACH: u8 = 3;
const T_INPUT: u8 = 4;
const T_RESIZE: u8 = 5;
const T_KILL: u8 = 6;
const T_DETACH: u8 = 7;
const T_LIST: u8 = 8;
const T_QUERY: u8 = 9;
const T_PING: u8 = 10;
const T_SHUTDOWN: u8 = 11;
const T_HELLO_OK: u8 = 128;
const T_SPAWNED: u8 = 129;
const T_REPLAY: u8 = 130;
const T_OUTPUT: u8 = 131;
const T_EXITED: u8 = 132;
const T_LISTING: u8 = 133;
const T_INFO: u8 = 134;
const T_PONG: u8 = 135;
const T_ERROR: u8 = 136;

fn bad(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

struct Out(Vec<u8>);

impl Out {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn bytes(&mut self, v: &[u8]) {
        self.u32(v.len() as u32);
        self.0.extend_from_slice(v);
    }
    fn str(&mut self, v: &str) {
        self.bytes(v.as_bytes());
    }
    fn opt_str(&mut self, v: &Option<String>) {
        match v {
            Some(s) => {
                self.u8(1);
                self.str(s);
            }
            None => self.u8(0),
        }
    }
    fn strs(&mut self, v: &[String]) {
        self.u32(v.len() as u32);
        for s in v {
            self.str(s);
        }
    }
}

struct In<'a>(&'a [u8]);

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        if self.0.len() < n {
            return Err(bad("truncated frame"));
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().expect("2 bytes")))
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().expect("4 bytes")))
    }
    fn i32(&mut self) -> io::Result<i32> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().expect("4 bytes")))
    }
    fn bytes(&mut self) -> io::Result<Vec<u8>> {
        let n = self.u32()? as usize;
        Ok(self.take(n)?.to_vec())
    }
    fn str(&mut self) -> io::Result<String> {
        String::from_utf8(self.bytes()?).map_err(|_| bad("invalid utf-8"))
    }
    fn opt_str(&mut self) -> io::Result<Option<String>> {
        Ok(if self.u8()? == 0 { None } else { Some(self.str()?) })
    }
    fn strs(&mut self) -> io::Result<Vec<String>> {
        let n = self.u32()? as usize;
        // Each item is at least 4 bytes: a hostile count cannot reserve more than the frame holds.
        let mut out = Vec::with_capacity(n.min(self.0.len() / 4));
        for _ in 0..n {
            out.push(self.str()?);
        }
        Ok(out)
    }
}

impl Msg {
    /// The whole frame, length prefix included.
    pub fn encode(&self) -> Vec<u8> {
        self.encode_for(MINOR)
    }

    /// The frame as a peer speaking protocol minor `minor` reads it: fields
    /// added in later minors are left out, since older decoders reject
    /// trailing bytes.
    pub fn encode_for(&self, minor: u16) -> Vec<u8> {
        let mut o = Out(vec![0; 4]);
        match self {
            Msg::Hello { major, minor } => {
                o.u8(T_HELLO);
                o.u16(*major);
                o.u16(*minor);
            }
            Msg::Spawn(req) => {
                o.u8(T_SPAWN);
                o.str(&req.id);
                o.str(&req.program);
                o.strs(&req.args);
                o.opt_str(&req.cwd);
                o.u32(req.env.len() as u32);
                for (key, value) in &req.env {
                    o.str(key);
                    o.str(value);
                }
                o.u16(req.cols);
                o.u16(req.rows);
            }
            Msg::Attach { id, cols, rows } => {
                o.u8(T_ATTACH);
                o.str(id);
                o.u16(*cols);
                o.u16(*rows);
            }
            Msg::Input { id, bytes } => {
                o.u8(T_INPUT);
                o.str(id);
                o.bytes(bytes);
            }
            Msg::Resize { id, cols, rows } => {
                o.u8(T_RESIZE);
                o.str(id);
                o.u16(*cols);
                o.u16(*rows);
            }
            Msg::Kill { id, signal } => {
                o.u8(T_KILL);
                o.str(id);
                o.i32(*signal);
            }
            Msg::Detach { id } => {
                o.u8(T_DETACH);
                o.str(id);
            }
            Msg::List => o.u8(T_LIST),
            Msg::Query { id } => {
                o.u8(T_QUERY);
                o.str(id);
            }
            Msg::Ping => o.u8(T_PING),
            Msg::Shutdown => o.u8(T_SHUTDOWN),
            Msg::HelloOk { major, minor: own, pid, build } => {
                o.u8(T_HELLO_OK);
                o.u16(*major);
                o.u16(*own);
                o.u32(*pid);
                if minor >= 3 {
                    o.str(build);
                }
            }
            Msg::Spawned { id, pid } => {
                o.u8(T_SPAWNED);
                o.str(id);
                o.u32(*pid);
            }
            Msg::Replay { id, bytes, pid, cols, rows, alive } => {
                o.u8(T_REPLAY);
                o.str(id);
                o.bytes(bytes);
                if minor >= 4 {
                    o.u32(*pid);
                    o.u16(*cols);
                    o.u16(*rows);
                    o.u8(*alive as u8);
                }
            }
            Msg::Output { id, bytes } => {
                o.u8(T_OUTPUT);
                o.str(id);
                o.bytes(bytes);
            }
            Msg::Exited { id, code, signal } => {
                o.u8(T_EXITED);
                o.str(id);
                o.u32(*code);
                o.opt_str(signal);
            }
            Msg::Listing(entries) => {
                o.u8(T_LISTING);
                o.u32(entries.len() as u32);
                for e in entries {
                    o.str(&e.id);
                    o.u32(e.pid);
                    o.opt_str(&e.cwd);
                    o.u8(e.alive as u8);
                    o.u16(e.cols);
                    o.u16(e.rows);
                    match e.exit_code {
                        Some(code) => {
                            o.u8(1);
                            o.u32(code);
                        }
                        None => o.u8(0),
                    }
                }
                if minor >= 1 {
                    for e in entries {
                        o.u16(e.clients);
                    }
                }
                if minor >= 2 {
                    for e in entries {
                        o.u32(e.fg_pid);
                        o.str(&e.fg_name);
                        o.str(&e.fg_cmd);
                    }
                }
            }
            Msg::Info(info) => {
                o.u8(T_INFO);
                o.str(&info.id);
                o.i32(info.fg_pid);
                o.opt_str(&info.cwd);
                o.u8(info.echo);
            }
            Msg::Pong => o.u8(T_PONG),
            Msg::Error { id, message } => {
                o.u8(T_ERROR);
                o.opt_str(id);
                o.str(message);
            }
        }
        let len = (o.0.len() - 4) as u32;
        o.0[..4].copy_from_slice(&len.to_be_bytes());
        o.0
    }

    /// Decodes a frame body: the type byte and the payload, without the length prefix.
    pub fn decode(body: &[u8]) -> io::Result<Msg> {
        let mut i = In(body);
        let kind = i.u8()?;
        let msg = match kind {
            T_HELLO => Msg::Hello { major: i.u16()?, minor: i.u16()? },
            T_SPAWN => {
                let id = i.str()?;
                let program = i.str()?;
                let args = i.strs()?;
                let cwd = i.opt_str()?;
                let n = i.u32()? as usize;
                let mut env = Vec::with_capacity(n.min(body.len() / 8));
                for _ in 0..n {
                    env.push((i.str()?, i.str()?));
                }
                Msg::Spawn(SpawnReq { id, program, args, cwd, env, cols: i.u16()?, rows: i.u16()? })
            }
            T_ATTACH => Msg::Attach { id: i.str()?, cols: i.u16()?, rows: i.u16()? },
            T_INPUT => Msg::Input { id: i.str()?, bytes: i.bytes()? },
            T_RESIZE => Msg::Resize { id: i.str()?, cols: i.u16()?, rows: i.u16()? },
            T_KILL => Msg::Kill { id: i.str()?, signal: i.i32()? },
            T_DETACH => Msg::Detach { id: i.str()? },
            T_LIST => Msg::List,
            T_QUERY => Msg::Query { id: i.str()? },
            T_PING => Msg::Ping,
            T_SHUTDOWN => Msg::Shutdown,
            T_HELLO_OK => {
                let (major, minor, pid) = (i.u16()?, i.u16()?, i.u32()?);
                // Daemons from protocol 1.3 on append their build.
                let build = if i.0.is_empty() { String::new() } else { i.str()? };
                Msg::HelloOk { major, minor, pid, build }
            }
            T_SPAWNED => Msg::Spawned { id: i.str()?, pid: i.u32()? },
            T_REPLAY => {
                let (id, bytes) = (i.str()?, i.bytes()?);
                // Daemons from protocol 1.4 on append the terminal's pid, size and state.
                if i.0.is_empty() {
                    Msg::Replay { id, bytes, pid: 0, cols: 0, rows: 0, alive: true }
                } else {
                    Msg::Replay { id, bytes, pid: i.u32()?, cols: i.u16()?, rows: i.u16()?, alive: i.u8()? != 0 }
                }
            }
            T_OUTPUT => Msg::Output { id: i.str()?, bytes: i.bytes()? },
            T_EXITED => Msg::Exited { id: i.str()?, code: i.u32()?, signal: i.opt_str()? },
            T_LISTING => {
                let n = i.u32()? as usize;
                let mut entries = Vec::with_capacity(n.min(body.len() / 16));
                for _ in 0..n {
                    let id = i.str()?;
                    let pid = i.u32()?;
                    let cwd = i.opt_str()?;
                    let alive = i.u8()? != 0;
                    let cols = i.u16()?;
                    let rows = i.u16()?;
                    let exit_code = if i.u8()? != 0 { Some(i.u32()?) } else { None };
                    entries.push(Entry {
                        id,
                        pid,
                        cwd,
                        alive,
                        cols,
                        rows,
                        exit_code,
                        clients: CLIENTS_UNKNOWN,
                        fg_pid: 0,
                        fg_name: String::new(),
                        fg_cmd: String::new(),
                    });
                }
                // Daemons from protocol 1.1 on append each entry's client count.
                if !i.0.is_empty() {
                    for entry in &mut entries {
                        entry.clients = i.u16()?;
                    }
                }
                // Daemons from protocol 1.2 on append each entry's foreground process.
                if !i.0.is_empty() {
                    for entry in &mut entries {
                        entry.fg_pid = i.u32()?;
                        entry.fg_name = i.str()?;
                        entry.fg_cmd = i.str()?;
                    }
                }
                Msg::Listing(entries)
            }
            T_INFO => Msg::Info(Info { id: i.str()?, fg_pid: i.i32()?, cwd: i.opt_str()?, echo: i.u8()? }),
            T_PONG => Msg::Pong,
            T_ERROR => Msg::Error { id: i.opt_str()?, message: i.str()? },
            _ => return Err(bad("unknown frame type")),
        };
        if !i.0.is_empty() {
            return Err(bad("trailing bytes in frame"));
        }
        Ok(msg)
    }
}

/// Writes one frame.
pub fn write_msg(w: &mut impl Write, msg: &Msg) -> io::Result<()> {
    w.write_all(&msg.encode())
}

fn bytes_frame(kind: u8, id: &str, bytes: &[u8]) -> Vec<u8> {
    let mut o = Out(Vec::with_capacity(13 + id.len() + bytes.len()));
    o.u32(0);
    o.u8(kind);
    o.str(id);
    o.bytes(bytes);
    let len = (o.0.len() - 4) as u32;
    o.0[..4].copy_from_slice(&len.to_be_bytes());
    o.0
}

/// Writes a [`Msg::Output`] frame without building the message (no copy of `bytes` first).
pub fn write_output(w: &mut impl Write, id: &str, bytes: &[u8]) -> io::Result<()> {
    w.write_all(&bytes_frame(T_OUTPUT, id, bytes))
}

/// Writes a [`Msg::Input`] frame without building the message.
pub fn write_input(w: &mut impl Write, id: &str, bytes: &[u8]) -> io::Result<()> {
    w.write_all(&bytes_frame(T_INPUT, id, bytes))
}

/// Reads one frame. `None` on a clean end of stream between frames.
pub fn read_msg(r: &mut impl Read) -> io::Result<Option<Msg>> {
    let mut len = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        match r.read(&mut len[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let len = u32::from_be_bytes(len) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(bad("frame length out of range"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    Msg::decode(&body).map(Some)
}

/// Incremental decoder for a byte stream delivered in arbitrary pieces.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole frame, or `None` until more bytes arrive.
    pub fn next_msg(&mut self) -> io::Result<Option<Msg>> {
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_be_bytes(self.buf[..4].try_into().expect("4 bytes")) as usize;
        if len == 0 || len > MAX_FRAME {
            return Err(bad("frame length out of range"));
        }
        if self.buf.len() < 4 + len {
            return Ok(None);
        }
        let msg = Msg::decode(&self.buf[4..4 + len])?;
        self.buf.drain(..4 + len);
        Ok(Some(msg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Vec<Msg> {
        vec![
            Msg::Hello { major: MAJOR, minor: MINOR },
            Msg::Spawn(SpawnReq {
                id: "t1".into(),
                program: "/bin/sh".into(),
                args: vec!["-c".into(), "echo hi".into()],
                cwd: Some("/tmp".into()),
                env: vec![("A".into(), "b".into()), ("BOO_TERM".into(), "1".into())],
                cols: 120,
                rows: 40,
            }),
            Msg::Spawn(SpawnReq::default()),
            Msg::Attach { id: "t1".into(), cols: 80, rows: 24 },
            Msg::Input { id: "t1".into(), bytes: vec![0, 1, 2, 255, b'\n'] },
            Msg::Resize { id: "t1".into(), cols: 100, rows: 30 },
            Msg::Kill { id: "t1".into(), signal: 9 },
            Msg::Detach { id: "t1".into() },
            Msg::List,
            Msg::Query { id: "t1".into() },
            Msg::Ping,
            Msg::Shutdown,
            Msg::HelloOk { major: 1, minor: 3, pid: 4242, build: "1.4.0".into() },
            Msg::Spawned { id: "t1".into(), pid: 77 },
            Msg::Replay {
                id: "t1".into(),
                bytes: b"\x1b[1mhi\x1b[0m".to_vec(),
                pid: 77,
                cols: 80,
                rows: 24,
                alive: true,
            },
            Msg::Output { id: "t1".into(), bytes: vec![] },
            Msg::Exited { id: "t1".into(), code: 3, signal: None },
            Msg::Exited { id: "t1".into(), code: 1, signal: Some("Killed".into()) },
            Msg::Listing(vec![]),
            Msg::Listing(vec![
                Entry {
                    id: "a".into(),
                    pid: 1,
                    cwd: Some("/x".into()),
                    alive: true,
                    cols: 80,
                    rows: 24,
                    exit_code: None,
                    clients: 2,
                    fg_pid: 99,
                    fg_name: "claude".into(),
                    fg_cmd: "claude --resume".into(),
                },
                Entry {
                    id: "b".into(),
                    pid: 2,
                    cwd: None,
                    alive: false,
                    cols: 1,
                    rows: 2,
                    exit_code: Some(130),
                    clients: 0,
                    fg_pid: 0,
                    fg_name: String::new(),
                    fg_cmd: String::new(),
                },
            ]),
            Msg::Info(Info { id: "t1".into(), fg_pid: -1, cwd: Some("/home/ü".into()), echo: 2 }),
            Msg::Pong,
            Msg::Error { id: None, message: "nope".into() },
            Msg::Error { id: Some("t1".into()), message: "gone".into() },
        ]
    }

    #[test]
    fn every_frame_round_trips() {
        for msg in samples() {
            let frame = msg.encode();
            let len = u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize;
            assert_eq!(len, frame.len() - 4);
            assert_eq!(Msg::decode(&frame[4..]).unwrap(), msg);
            assert_eq!(read_msg(&mut &frame[..]).unwrap(), Some(msg));
        }
    }

    #[test]
    fn direct_writers_match_encode() {
        let mut out = Vec::new();
        write_output(&mut out, "t1", b"abc").unwrap();
        assert_eq!(out, Msg::Output { id: "t1".into(), bytes: b"abc".to_vec() }.encode());
        out.clear();
        write_input(&mut out, "t1", b"xyz").unwrap();
        assert_eq!(out, Msg::Input { id: "t1".into(), bytes: b"xyz".to_vec() }.encode());
    }

    #[test]
    fn decoder_handles_byte_by_byte_and_coalesced_input() {
        let msgs = samples();
        let stream: Vec<u8> = msgs.iter().flat_map(Msg::encode).collect();
        let mut decoder = Decoder::default();
        let mut got = Vec::new();
        for byte in &stream {
            decoder.push(std::slice::from_ref(byte));
            while let Some(msg) = decoder.next_msg().unwrap() {
                got.push(msg);
            }
        }
        assert_eq!(got, msgs);

        let mut decoder = Decoder::default();
        decoder.push(&stream);
        let mut got = Vec::new();
        while let Some(msg) = decoder.next_msg().unwrap() {
            got.push(msg);
        }
        assert_eq!(got, msgs);
    }

    #[test]
    fn read_msg_reports_clean_eof_and_truncation() {
        assert_eq!(read_msg(&mut &[][..]).unwrap(), None);
        let frame = Msg::Ping.encode();
        assert!(read_msg(&mut &frame[..2]).is_err());
        let frame = Msg::Input { id: "x".into(), bytes: vec![1; 10] }.encode();
        assert!(read_msg(&mut &frame[..frame.len() - 1]).is_err());
    }

    fn entry_with_foreground() -> Entry {
        Entry {
            id: "a".into(),
            pid: 1,
            cwd: None,
            alive: true,
            cols: 80,
            rows: 24,
            exit_code: None,
            clients: 3,
            fg_pid: 321,
            fg_name: "codex".into(),
            fg_cmd: "codex --yolo".into(),
        }
    }

    fn fg_block_len(entry: &Entry) -> usize {
        4 + (4 + entry.fg_name.len()) + (4 + entry.fg_cmd.len())
    }

    /// `frame` without its last `cut` bytes, length prefix fixed.
    fn truncated(frame: &[u8], cut: usize) -> Vec<u8> {
        let mut old = frame[..frame.len() - cut].to_vec();
        let len = (old.len() - 4) as u32;
        old[..4].copy_from_slice(&len.to_be_bytes());
        old
    }

    #[test]
    fn a_listing_from_an_older_daemon_has_unknown_client_counts() {
        let entry = entry_with_foreground();
        let frame = Msg::Listing(vec![entry.clone()]).encode();
        // A 1.0 daemon's frame ends after the entries: drop the client and foreground blocks.
        let old = truncated(&frame, 2 + fg_block_len(&entry));
        let Msg::Listing(entries) = Msg::decode(&old[4..]).unwrap() else { panic!("not a listing") };
        assert_eq!(
            entries,
            vec![Entry { clients: CLIENTS_UNKNOWN, fg_pid: 0, fg_name: String::new(), fg_cmd: String::new(), ..entry }]
        );
    }

    #[test]
    fn a_listing_from_a_1_1_daemon_has_no_foreground() {
        let entry = entry_with_foreground();
        let frame = Msg::Listing(vec![entry.clone()]).encode();
        let old = truncated(&frame, fg_block_len(&entry));
        let Msg::Listing(entries) = Msg::decode(&old[4..]).unwrap() else { panic!("not a listing") };
        assert_eq!(entries, vec![Entry { fg_pid: 0, fg_name: String::new(), fg_cmd: String::new(), ..entry }]);
    }

    #[test]
    fn an_older_peer_gets_a_listing_it_can_read() {
        let entry = entry_with_foreground();
        let listing = Msg::Listing(vec![entry.clone()]);
        let Msg::Listing(v0) = Msg::decode(&listing.encode_for(0)[4..]).unwrap() else { panic!() };
        assert_eq!(v0[0].clients, CLIENTS_UNKNOWN);
        assert_eq!(v0[0].fg_pid, 0);
        let Msg::Listing(v1) = Msg::decode(&listing.encode_for(1)[4..]).unwrap() else { panic!() };
        assert_eq!(v1[0].clients, entry.clients);
        assert!(v1[0].fg_name.is_empty());
    }

    #[test]
    fn a_hello_from_an_older_daemon_has_no_build() {
        let hello = Msg::HelloOk { major: 1, minor: 3, pid: 9, build: "1.4.0".into() };
        let Msg::HelloOk { build, .. } = Msg::decode(&hello.encode_for(2)[4..]).unwrap() else { panic!() };
        assert!(build.is_empty());
        let Msg::HelloOk { build, .. } = Msg::decode(&hello.encode_for(3)[4..]).unwrap() else { panic!() };
        assert_eq!(build, "1.4.0");
    }

    #[test]
    fn a_replay_from_an_older_daemon_has_no_size() {
        let replay = Msg::Replay { id: "t1".into(), bytes: b"hi".to_vec(), pid: 7, cols: 80, rows: 24, alive: false };
        let Msg::Replay { cols, alive, .. } = Msg::decode(&replay.encode_for(3)[4..]).unwrap() else { panic!() };
        assert_eq!((cols, alive), (0, true));
        assert_eq!(Msg::decode(&replay.encode_for(4)[4..]).unwrap(), replay);
    }

    #[test]
    fn a_half_written_foreground_block_is_rejected() {
        let frame = Msg::Listing(vec![entry_with_foreground()]).encode();
        let cut = truncated(&frame, 3);
        assert!(Msg::decode(&cut[4..]).is_err());
    }

    #[test]
    fn rejects_garbage() {
        assert!(Msg::decode(&[200]).is_err());
        assert!(Msg::decode(&[]).is_err());
        // Trailing bytes after a complete message.
        assert!(Msg::decode(&[T_PING, 0]).is_err());
        // A hostile list count with no items behind it.
        let mut body = vec![T_LISTING];
        body.extend_from_slice(&u32::MAX.to_be_bytes());
        assert!(Msg::decode(&body).is_err());
        // Oversized and zero lengths.
        assert!(read_msg(&mut &u32::MAX.to_be_bytes()[..]).is_err());
        assert!(read_msg(&mut &0u32.to_be_bytes()[..]).is_err());
    }
}
