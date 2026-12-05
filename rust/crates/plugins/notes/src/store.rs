//! Per-workspace markdown notes in `~/.boo/notes/` (Swift's `NotesStore`).
//! A note is keyed by the workspace id, not its folder: workspaces often
//! share a folder and must still each have their own note. `scratch.md` is
//! one global note shared by all workspaces. `titles.json` maps file names
//! to workspace names, since id file names say nothing.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use boo_plugin::serde_json::{self, Value};

pub const SCRATCH_TITLE: &str = "Scratch";
pub const SCRATCH_FILE: &str = "scratch.md";
const INDEX_FILE: &str = "titles.json";
/// Search stops after this many matching lines.
pub const SEARCH_LIMIT: usize = 200;

/// A note file and the name it is listed under.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteFile {
    pub path: PathBuf,
    pub title: String,
    pub modified: SystemTime,
}

/// One line of a note that matched a search.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteMatch {
    pub path: PathBuf,
    pub title: String,
    /// 1-based.
    pub line: usize,
    pub text: String,
}

/// File name (without directory) of the note for a workspace id.
pub fn file_name(workspace_id: &str) -> String {
    format!("{}.md", workspace_id.to_lowercase())
}

pub fn path(dir: &Path, workspace_id: &str) -> PathBuf {
    dir.join(file_name(workspace_id))
}

pub fn scratch_path(dir: &Path) -> PathBuf {
    dir.join(SCRATCH_FILE)
}

pub fn is_scratch(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == SCRATCH_FILE)
}

/// File name to title, from `titles.json`.
pub fn titles(dir: &Path) -> BTreeMap<String, String> {
    fs::read(dir.join(INDEX_FILE)).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
}

/// Records the workspace names notes are listed under, as `(path, title)`
/// pairs: one index read and at most one write per directory. The scratch
/// note keeps its fixed title. Returns whether any index was written.
pub fn remember_titles(pairs: &[(PathBuf, String)]) -> io::Result<bool> {
    let mut by_dir: BTreeMap<PathBuf, Vec<(String, &str)>> = BTreeMap::new();
    for (path, title) in pairs {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { continue };
        by_dir.entry(dir.to_path_buf()).or_default().push((name.to_string_lossy().into_owned(), title));
    }
    let mut wrote = false;
    for (dir, pairs) in by_dir {
        let mut index = titles(&dir);
        let mut changed = false;
        for (name, title) in pairs {
            if name == SCRATCH_FILE || index.get(&name).is_some_and(|t| t == title) {
                continue;
            }
            index.insert(name, title.to_string());
            changed = true;
        }
        if changed {
            fs::create_dir_all(&dir)?;
            let value = serde_json::to_value(&index).map_err(io::Error::other)?;
            write_atomic(&dir.join(INDEX_FILE), swift_pretty(&value).as_bytes())?;
            wrote = true;
        }
    }
    Ok(wrote)
}

/// All notes, scratch first, then most recently modified.
pub fn list(dir: &Path) -> Vec<NoteFile> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let index = titles(dir);
    let mut notes: Vec<NoteFile> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".md")?;
            let modified = entry.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            let title = if name == SCRATCH_FILE {
                SCRATCH_TITLE.to_string()
            } else {
                index.get(&name).cloned().unwrap_or_else(|| stem.to_string())
            };
            Some(NoteFile { path: entry.path(), title, modified })
        })
        .collect();
    notes.sort_by(|a, b| {
        let (sa, sb) = (a.title == SCRATCH_TITLE, b.title == SCRATCH_TITLE);
        sb.cmp(&sa).then(b.modified.cmp(&a.modified))
    });
    notes
}

/// Lines containing `query` (case- and diacritic-insensitive) across all
/// notes, in `list` order, at most `limit`.
pub fn search(dir: &Path, query: &str, limit: usize) -> Vec<NoteMatch> {
    let needle = fold(query.trim_matches([' ', '\t']));
    if needle.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for note in list(dir) {
        let Ok(text) = fs::read_to_string(&note.path) else { continue };
        for (i, line) in text.split('\n').enumerate() {
            if !fold(line).contains(&needle) {
                continue;
            }
            let trimmed = line.trim_matches([' ', '\t']);
            matches.push(NoteMatch {
                path: note.path.clone(),
                title: note.title.clone(),
                line: i + 1,
                text: trimmed.chars().take(200).collect(),
            });
            if matches.len() >= limit {
                return matches;
            }
        }
    }
    matches
}

/// Lowercased, with Latin diacritics removed, for matching.
pub fn fold(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).map(strip_diacritic).collect()
}

fn strip_diacritic(c: char) -> char {
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' | 'ħ' => 'h',
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' | 'ŧ' => 't',
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    }
}

/// `text` in a fence longer than any backtick run inside (`AgentHandoff.fenced`).
pub fn fenced(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}\n{text}\n{fence}\n")
}

/// `text` as a markdown block to append: a fenced block under a `stamp`
/// line (`yyyy-MM-dd HH:mm`, see [`format_stamp`]) naming `cwd`, with `~`
/// for `home`. With `command`, the block starts with `$ command`.
pub fn append_block(text: &str, command: Option<&str>, cwd: Option<&str>, stamp: &str, home: &str) -> String {
    let mut body = text.trim_matches(['\n', '\r']).to_string();
    if let Some(command) = command.filter(|c| !c.is_empty()) {
        body = format!("$ {command}\n{body}");
    }
    let mut line = format!("_{stamp}_");
    if let Some(cwd) = cwd.filter(|c| !c.is_empty()) {
        line.push_str(&format!(" · `{}`", abbreviate(cwd, home)));
    }
    format!("{line}\n\n{}", fenced(&body))
}

/// Appends `block` to the note at `path`, separated from existing content
/// by a blank line. Creates the file when missing.
pub fn append(path: &Path, block: &str) -> io::Result<()> {
    let existing = fs::read_to_string(path).unwrap_or_default();
    let separator = if existing.is_empty() || existing.ends_with("\n\n") {
        ""
    } else if existing.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    write_atomic(path, format!("{existing}{separator}{block}").as_bytes())
}

/// `path` with `home` shown as `~`.
pub fn abbreviate(path: &str, home: &str) -> String {
    if home.is_empty() || home == "/" {
        return path.to_string();
    }
    let home = home.trim_end_matches('/');
    match path.strip_prefix(home) {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// The current local time as [`format_stamp`] writes it.
pub fn now_stamp() -> String {
    let unix =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    format_stamp(unix, local_utc_offset(unix))
}

/// Seconds east of UTC at `unix` in the local time zone.
#[cfg(unix)]
fn local_utc_offset(unix: i64) -> i64 {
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
fn local_utc_offset(_unix: i64) -> i64 {
    0
}

/// `yyyy-MM-dd HH:mm` for `unix` seconds at `offset` seconds east of UTC.
pub fn format_stamp(unix: i64, offset: i64) -> String {
    let local = unix + offset;
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}", secs / 3600, secs % 3600 / 60)
}

/// Writes a sibling file and renames it over `path`, like `.atomic`.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)
}

pub fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// JSON as Foundation's `JSONEncoder` writes it with `.prettyPrinted` and
/// `.sortedKeys`: two-space indent, `" : "` between key and value.
pub fn swift_pretty(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, 0);
    out
}

fn write_value(out: &mut String, value: &Value, depth: usize) {
    let pad = |out: &mut String, depth: usize| out.push_str(&"  ".repeat(depth));
    match value {
        Value::Array(items) if !items.is_empty() => {
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                pad(out, depth + 1);
                write_value(out, item, depth + 1);
                out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
            }
            pad(out, depth);
            out.push(']');
        }
        Value::Object(map) if !map.is_empty() => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push_str("{\n");
            for (i, key) in keys.iter().enumerate() {
                pad(out, depth + 1);
                out.push_str(&Value::from(key.as_str()).to_string());
                out.push_str(" : ");
                write_value(out, &map[key.as_str()], depth + 1);
                out.push_str(if i + 1 < keys.len() { ",\n" } else { "\n" });
            }
            pad(out, depth);
            out.push('}');
        }
        other => out.push_str(&other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-notes-{}", boo_plugin::Id::new()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path, text: &str, age: u64) {
        fs::write(path, text).unwrap();
        let time = SystemTime::now() - Duration::from_secs(age);
        fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
    }

    #[test]
    fn file_names_are_lowercase_ids() {
        assert_eq!(file_name("3B8E6C9B-57C2-4006-9B9B-508EC8586BEB"), "3b8e6c9b-57c2-4006-9b9b-508ec8586beb.md");
        assert!(is_scratch(&scratch_path(Path::new("/n"))));
        assert!(!is_scratch(&path(Path::new("/n"), "A")));
    }

    #[test]
    fn lists_scratch_first_then_newest_with_titles() {
        let dir = temp_dir();
        touch(&dir.join("old.md"), "a", 300);
        touch(&dir.join("new.md"), "b", 10);
        touch(&dir.join(SCRATCH_FILE), "c", 1000);
        touch(&dir.join("other.txt"), "d", 0);
        remember_titles(&[(dir.join("new.md"), "Boo".into()), (dir.join(SCRATCH_FILE), "Nope".into())]).unwrap();
        let titles: Vec<String> = list(&dir).into_iter().map(|n| n.title).collect();
        assert_eq!(titles, vec!["Scratch", "Boo", "old"]);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn titles_index_is_swift_json_and_written_on_change_only() {
        let dir = temp_dir();
        let pairs = vec![(dir.join("b.md"), "Beta".to_string()), (dir.join("a.md"), "Alpha".to_string())];
        assert!(remember_titles(&pairs).unwrap());
        assert_eq!(
            fs::read_to_string(dir.join("titles.json")).unwrap(),
            "{\n  \"a.md\" : \"Alpha\",\n  \"b.md\" : \"Beta\"\n}"
        );
        assert!(!remember_titles(&pairs).unwrap());
        assert!(remember_titles(&[(dir.join("a.md"), "A2".into())]).unwrap());
        assert_eq!(titles(&dir)["a.md"], "A2");
        assert_eq!(titles(&dir)["b.md"], "Beta");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn search_is_case_and_diacritic_insensitive() {
        let dir = temp_dir();
        touch(&dir.join("w.md"), "# Plan\n  Café opens at 9  \nnothing\nCAFE again", 5);
        touch(&dir.join(SCRATCH_FILE), "cafe in scratch", 100);
        let found = search(&dir, " cafe ", SEARCH_LIMIT);
        let lines: Vec<(String, usize, String)> = found.into_iter().map(|m| (m.title, m.line, m.text)).collect();
        assert_eq!(
            lines,
            vec![
                ("Scratch".into(), 1, "cafe in scratch".into()),
                ("w".into(), 2, "Café opens at 9".into()),
                ("w".into(), 4, "CAFE again".into()),
            ]
        );
        assert_eq!(search(&dir, "cafe", 2).len(), 2);
        assert!(search(&dir, "  ", SEARCH_LIMIT).is_empty());
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn search_cuts_long_lines() {
        let dir = temp_dir();
        touch(&dir.join("w.md"), &format!("x{}", "é".repeat(300)), 5);
        assert_eq!(search(&dir, "x", 10)[0].text.chars().count(), 200);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn append_block_matches_swift() {
        assert_eq!(
            append_block("\nout\n", Some("ls"), Some("/Users/me/dev"), "2026-01-02 03:04", "/Users/me"),
            "_2026-01-02 03:04_ · `~/dev`\n\n```\n$ ls\nout\n```\n"
        );
        assert_eq!(append_block("a ```` b", None, None, "s", "/h"), "_s_\n\n`````\na ```` b\n`````\n");
    }

    #[test]
    fn append_separates_with_blank_line() {
        let dir = temp_dir();
        let note = dir.join("sub").join("n.md");
        append(&note, "A\n").unwrap();
        assert_eq!(fs::read_to_string(&note).unwrap(), "A\n");
        append(&note, "B\n").unwrap();
        assert_eq!(fs::read_to_string(&note).unwrap(), "A\n\nB\n");
        fs::write(&note, "C").unwrap();
        append(&note, "D").unwrap();
        assert_eq!(fs::read_to_string(&note).unwrap(), "C\n\nD");
        fs::write(&note, "E\n\n").unwrap();
        append(&note, "F").unwrap();
        assert_eq!(fs::read_to_string(&note).unwrap(), "E\n\nF");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn abbreviates_home() {
        assert_eq!(abbreviate("/Users/me", "/Users/me/"), "~");
        assert_eq!(abbreviate("/Users/me/x", "/Users/me"), "~/x");
        assert_eq!(abbreviate("/Users/meow", "/Users/me"), "/Users/meow");
    }

    #[test]
    fn stamps() {
        assert_eq!(format_stamp(0, 0), "1970-01-01 00:00");
        assert_eq!(format_stamp(1_767_225_600 + 3600 + 120, 3600), "2026-01-01 02:02");
        assert_eq!(format_stamp(951_782_400, 0), "2000-02-29 00:00");
        assert_eq!(format_stamp(-60, 0), "1969-12-31 23:59");
    }
}
