//! Finds a `tmux -CC` control-mode stream in a program's output.

/// What [`ControlScanner`] found in a program's output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scanned {
    /// Ordinary output for the terminal.
    Bytes(Vec<u8>),
    /// tmux entered control mode (`ESC P 1000 p`).
    Enter,
    /// One control-mode line, without its line ending.
    Line(Vec<u8>),
    /// Control mode ended (`ESC \`); output after it is ordinary again.
    Exit,
}

const CONTROL_START: &[u8] = b"\x1bP1000p";

/// Splits a program's output into terminal bytes and the lines of a
/// `tmux -CC` control-mode stream. Keeps a marker or line that a chunk
/// boundary cut until the next chunk completes it.
#[derive(Debug, Default)]
pub struct ControlScanner {
    active: bool,
    pending: Vec<u8>,
}

impl ControlScanner {
    /// Whether the output is inside a control-mode stream.
    pub fn active(&self) -> bool {
        self.active
    }

    pub fn scan(&mut self, chunk: &[u8]) -> Vec<Scanned> {
        let mut out = Vec::new();
        // Plain output with nothing held back: the common case copies once.
        if !self.active && self.pending.is_empty() && !chunk.contains(&0x1B) {
            if !chunk.is_empty() {
                out.push(Scanned::Bytes(chunk.to_vec()));
            }
            return out;
        }
        let mut data = std::mem::take(&mut self.pending);
        data.extend_from_slice(chunk);
        let mut start = 0;
        while start < data.len() {
            let rest = &data[start..];
            if !self.active {
                if let Some(at) = find(rest, CONTROL_START) {
                    if at > 0 {
                        out.push(Scanned::Bytes(rest[..at].to_vec()));
                    }
                    start += at + CONTROL_START.len();
                    self.active = true;
                    out.push(Scanned::Enter);
                    continue;
                }
                let keep = partial_suffix(rest, CONTROL_START);
                if rest.len() > keep {
                    out.push(Scanned::Bytes(rest[..rest.len() - keep].to_vec()));
                }
                self.pending = rest[rest.len() - keep..].to_vec();
                return out;
            }
            match line_end(rest) {
                Some((at, LineEnd::Newline)) => {
                    let mut line = &rest[..at];
                    if line.last() == Some(&b'\r') {
                        line = &line[..line.len() - 1];
                    }
                    if !line.is_empty() {
                        out.push(Scanned::Line(line.to_vec()));
                    }
                    start += at + 1;
                }
                Some((at, LineEnd::Terminator)) => {
                    if at > 0 {
                        out.push(Scanned::Line(rest[..at].to_vec()));
                    }
                    start += at + 2;
                    self.active = false;
                    out.push(Scanned::Exit);
                }
                None => {
                    self.pending = rest.to_vec();
                    return out;
                }
            }
        }
        out
    }
}

enum LineEnd {
    Newline,
    Terminator,
}

/// Where the next control line ends: a newline, or the string terminator
/// that closes control mode. None while the end has not arrived, also when
/// the chunk stops right after an ESC.
fn line_end(data: &[u8]) -> Option<(usize, LineEnd)> {
    let mut at = 0;
    while at < data.len() {
        match data[at] {
            b'\n' => return Some((at, LineEnd::Newline)),
            0x1B => match data.get(at + 1) {
                Some(b'\\') => return Some((at, LineEnd::Terminator)),
                Some(_) => {}
                None => return None,
            },
            _ => {}
        }
        at += 1;
    }
    None
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// The length of the longest end of `data` that starts `marker`.
fn partial_suffix(data: &[u8], marker: &[u8]) -> usize {
    (1..marker.len().min(data.len() + 1)).rev().find(|&n| data.ends_with(&marker[..n])).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_all(chunks: &[&[u8]]) -> Vec<Scanned> {
        let mut scanner = ControlScanner::default();
        chunks.iter().flat_map(|chunk| scanner.scan(chunk)).collect()
    }

    fn bytes(text: &str) -> Scanned {
        Scanned::Bytes(text.as_bytes().to_vec())
    }

    fn ctl(text: &str) -> Scanned {
        Scanned::Line(text.as_bytes().to_vec())
    }

    #[test]
    fn passes_plain_output() {
        assert_eq!(scan_all(&[b"hello \x1b[1mworld"]), vec![bytes("hello \x1b[1mworld")]);
    }

    #[test]
    fn splits_control_mode() {
        let stream: &[u8] = b"$ tmux -CC\r\n\x1bP1000p%begin 1 1 0\n%end 1 1 0\r\n%exit\n\x1b\\$ ";
        assert_eq!(
            scan_all(&[stream]),
            vec![
                bytes("$ tmux -CC\r\n"),
                Scanned::Enter,
                ctl("%begin 1 1 0"),
                ctl("%end 1 1 0"),
                ctl("%exit"),
                Scanned::Exit,
                bytes("$ ")
            ]
        );
    }

    #[test]
    fn survives_every_chunk_boundary() {
        let stream: &[u8] = b"ab\x1bP1000p%output %1 hi\\015\n%exit\n\x1b\\cd";
        let whole = ControlScanner::default().scan(stream);
        for cut in 0..=stream.len() {
            let mut merged: Vec<Scanned> = Vec::new();
            for part in scan_all(&[&stream[..cut], &stream[cut..]]) {
                match (merged.last_mut(), part) {
                    (Some(Scanned::Bytes(held)), Scanned::Bytes(more)) => held.extend(more),
                    (_, part) => merged.push(part),
                }
            }
            assert_eq!(merged, whole, "cut at {cut}");
        }
    }

    #[test]
    fn keeps_an_escape_that_is_not_the_marker() {
        assert_eq!(scan_all(&[b"a\x1bP", b"q b"]), vec![bytes("a"), bytes("\x1bPq b")]);
    }
}
