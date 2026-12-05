//! Shell history files: zsh, bash and fish parsers and a loader. Pure apart
//! from [`load`], which reads the files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    Zsh,
    Bash,
    Fish,
}

impl Shell {
    pub fn name(self) -> &'static str {
        match self {
            Self::Zsh => "zsh",
            Self::Bash => "bash",
            Self::Fish => "fish",
        }
    }
}

/// One command from a history file.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub command: String,
    /// Unix seconds, when the file records it.
    pub time: Option<i64>,
    pub shell: Shell,
}

/// zsh's metafied bytes: 0x83 marks that the next byte was XORed with 0x20.
fn unmetafy(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut iter = bytes.iter();
    while let Some(&b) = iter.next() {
        if b == 0x83 {
            if let Some(&next) = iter.next() {
                out.push(next ^ 0x20);
            }
        } else {
            out.push(b);
        }
    }
    out
}

/// Parses `~/.zsh_history`: plain lines or the extended `: <ts>:<dur>;cmd`
/// format; a line that ends in a backslash continues on the next.
pub fn parse_zsh(bytes: &[u8]) -> Vec<Entry> {
    let text = String::from_utf8_lossy(&unmetafy(bytes)).into_owned();
    let mut entries = Vec::new();
    let mut pending: Option<(String, Option<i64>)> = None;
    for line in text.lines() {
        let (mut command, time) = match pending.take() {
            Some((mut command, time)) => {
                command.push('\n');
                command.push_str(line);
                (command, time)
            }
            None => match parse_zsh_extended(line) {
                Some((time, command)) => (command.to_string(), Some(time)),
                None => (line.to_string(), None),
            },
        };
        if command.ends_with('\\') && !command.ends_with("\\\\") {
            command.pop();
            pending = Some((command, time));
            continue;
        }
        push(&mut entries, command, time, Shell::Zsh);
    }
    if let Some((command, time)) = pending {
        push(&mut entries, command, time, Shell::Zsh);
    }
    entries
}

fn parse_zsh_extended(line: &str) -> Option<(i64, &str)> {
    let rest = line.strip_prefix(": ")?;
    let (meta, command) = rest.split_once(';')?;
    let (time, duration) = meta.split_once(':')?;
    duration.trim().parse::<i64>().ok()?;
    Some((time.trim().parse().ok()?, command))
}

/// Parses `~/.bash_history`: one command per line, with `#<ts>` lines
/// (HISTTIMEFORMAT) giving the time of the next command.
pub fn parse_bash(text: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut time = None;
    for line in text.lines() {
        if let Some(ts) = line.strip_prefix('#').and_then(|t| t.trim().parse::<i64>().ok()) {
            time = Some(ts);
            continue;
        }
        push(&mut entries, line.to_string(), time.take(), Shell::Bash);
    }
    entries
}

/// Parses fish's YAML-like history: `- cmd: ...` then `  when: <ts>`.
pub fn parse_fish(text: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for line in text.lines() {
        if let Some(command) = line.strip_prefix("- cmd: ") {
            push(&mut entries, unescape_fish(command), None, Shell::Fish);
        } else if let Some(when) = line.trim_start().strip_prefix("when: ") {
            if let Some(last) = entries.last_mut() {
                if last.time.is_none() {
                    last.time = when.trim().parse().ok();
                }
            }
        }
    }
    entries
}

fn unescape_fish(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn push(entries: &mut Vec<Entry>, command: String, time: Option<i64>, shell: Shell) {
    let command = command.trim_end_matches(['\r', '\n']).to_string();
    if !command.trim().is_empty() {
        entries.push(Entry { command, time, shell });
    }
}

/// Merges per-shell lists (each oldest first, as files store them) into one
/// list, newest first, each command once at its newest place. An entry
/// without a time takes the time of the entry before it in its file (0 if
/// none), so files without times sort after timed ones, in file order.
pub fn merge(lists: Vec<Vec<Entry>>) -> Vec<Entry> {
    let mut all: Vec<(i64, usize, Entry)> = Vec::new();
    for list in lists {
        let len = list.len();
        let mut last = 0;
        for (i, entry) in list.into_iter().enumerate() {
            last = entry.time.unwrap_or(last);
            all.push((last, len - i, entry));
        }
    }
    all.sort_by(|(ta, ra, _), (tb, rb, _)| tb.cmp(ta).then(ra.cmp(rb)));
    let mut seen = HashSet::new();
    all.into_iter().map(|(_, _, e)| e).filter(|e| seen.insert(e.command.clone())).collect()
}

/// The history files to read, for `home` and the relevant env vars.
pub fn files(home: &Path, histfile: Option<&str>, xdg_data: Option<&str>) -> Vec<(Shell, PathBuf)> {
    let mut files = Vec::new();
    let zsh = home.join(".zsh_history");
    let bash = home.join(".bash_history");
    if let Some(histfile) = histfile.filter(|h| !h.is_empty()) {
        let path = PathBuf::from(histfile);
        if path != zsh && path != bash {
            let shell = if histfile.contains("bash") { Shell::Bash } else { Shell::Zsh };
            files.push((shell, path));
        }
    }
    files.push((Shell::Zsh, zsh));
    files.push((Shell::Bash, bash));
    let data = xdg_data.filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
    files.push((Shell::Fish, data.join("fish/fish_history")));
    files
}

/// Reads every history file that exists, merged newest first, capped.
pub fn load(limit: usize) -> Vec<Entry> {
    let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) else {
        return Vec::new();
    };
    let histfile = std::env::var("HISTFILE").ok();
    let xdg = std::env::var("XDG_DATA_HOME").ok();
    let lists = files(Path::new(&home), histfile.as_deref(), xdg.as_deref())
        .into_iter()
        .filter_map(|(shell, path)| {
            let bytes = std::fs::read(path).ok()?;
            Some(match shell {
                Shell::Zsh => parse_zsh(&bytes),
                Shell::Bash => parse_bash(&String::from_utf8_lossy(&bytes)),
                Shell::Fish => parse_fish(&String::from_utf8_lossy(&bytes)),
            })
        })
        .collect();
    let mut merged = merge(lists);
    merged.truncate(limit);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.command.as_str()).collect()
    }

    #[test]
    fn zsh_extended_and_plain() {
        let text = b": 1700000000:0;git status\nls -la\n: 1700000005:2;cargo test\n";
        let entries = parse_zsh(text);
        assert_eq!(commands(&entries), vec!["git status", "ls -la", "cargo test"]);
        assert_eq!(entries[0].time, Some(1_700_000_000));
        assert_eq!(entries[1].time, None);
        assert_eq!(entries[2].time, Some(1_700_000_005));
    }

    #[test]
    fn zsh_multiline_commands() {
        let text = b": 1700000000:0;for f in *; do\\\necho $f\\\ndone\n: 1700000001:0;pwd\n";
        let entries = parse_zsh(text);
        assert_eq!(commands(&entries), vec!["for f in *; do\necho $f\ndone", "pwd"]);
    }

    #[test]
    fn zsh_unmetafies() {
        // "é" is 0xC3 0xA9; zsh writes 0xA9 as 0x83 0x89.
        let text = [b": 1:0;echo \xC3".as_slice(), &[0x83, 0xA9 ^ 0x20], b"\n"].concat();
        assert_eq!(commands(&parse_zsh(&text)), vec!["echo \u{e9}"]);
    }

    #[test]
    fn zsh_skips_blank_lines() {
        assert_eq!(commands(&parse_zsh(b"\n  \nls\n")), vec!["ls"]);
    }

    #[test]
    fn bash_with_timestamps() {
        let entries = parse_bash("#1700000000\nmake build\nls\n#1700000009\nexit\n");
        assert_eq!(commands(&entries), vec!["make build", "ls", "exit"]);
        assert_eq!(entries[0].time, Some(1_700_000_000));
        assert_eq!(entries[1].time, None);
        assert_eq!(entries[2].time, Some(1_700_000_009));
        assert_eq!(commands(&parse_bash("#not a time\n")), vec!["#not a time"]);
    }

    #[test]
    fn fish_entries() {
        let text =
            "- cmd: echo a\\nb\n  when: 1700000000\n- cmd: ls C:\\\\x\n  when: 1700000002\n  paths:\n    - C:\\x\n";
        let entries = parse_fish(text);
        assert_eq!(commands(&entries), vec!["echo a\nb", "ls C:\\x"]);
        assert_eq!(entries[1].time, Some(1_700_000_002));
        assert!(entries.iter().all(|e| e.shell == Shell::Fish));
    }

    #[test]
    fn merge_dedupes_newest_first() {
        let zsh = parse_zsh(b": 10:0;a\n: 20:0;b\n: 30:0;a\n");
        let fish = parse_fish("- cmd: c\n  when: 25\n");
        let merged = merge(vec![zsh, fish]);
        assert_eq!(commands(&merged), vec!["a", "c", "b"]);
        assert_eq!(merged[0].time, Some(30));
    }

    #[test]
    fn merge_keeps_file_order_without_times() {
        let merged = merge(vec![parse_bash("x\ny\nx\nz\n")]);
        assert_eq!(commands(&merged), vec!["z", "x", "y"]);
    }

    #[test]
    fn history_files() {
        let home = Path::new("/home/u");
        let files = files(home, Some("/tmp/h"), None);
        assert_eq!(files[0], (Shell::Zsh, PathBuf::from("/tmp/h")));
        assert_eq!(files.last().unwrap().1, PathBuf::from("/home/u/.local/share/fish/fish_history"));
        let files = super::files(home, Some("/home/u/.zsh_history"), Some("/xdg"));
        assert_eq!(files.len(), 3, "HISTFILE equal to a default is read once");
        assert_eq!(files[2].1, PathBuf::from("/xdg/fish/fish_history"));
    }
}
