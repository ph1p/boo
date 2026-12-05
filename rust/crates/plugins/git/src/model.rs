//! Pure git state: parsers for porcelain output and the changes the panel
//! makes to it. No I/O, no egui.

use boo_plugin::style::Icon;

/// One changed path from `git status --porcelain=v2`. The status columns use
/// the v1 alphabet (`' '` for unmodified, `?` for untracked), as Swift does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    /// Relative to the repository root.
    pub path: String,
    /// The source of a rename or copy.
    pub orig_path: Option<String>,
    /// Index (staged) column.
    pub x: char,
    /// Work tree column.
    pub y: char,
    /// An unmerged path.
    pub conflict: bool,
}

impl FileChange {
    pub fn new(path: &str, x: char, y: char) -> Self {
        Self { path: path.to_string(), orig_path: None, x, y, conflict: false }
    }

    fn with_status(&self, x: char, y: char) -> Self {
        Self { x, y, ..self.clone() }
    }

    /// The one letter the list shows.
    pub fn status(&self) -> char {
        if self.x == '?' {
            '?'
        } else if self.x != ' ' {
            self.x
        } else {
            self.y
        }
    }

    pub fn is_staged(&self) -> bool {
        self.x != ' ' && self.x != '?'
    }

    pub fn is_unstaged(&self) -> bool {
        self.y != ' ' && self.y != '?'
    }

    pub fn is_untracked(&self) -> bool {
        self.x == '?' && self.y == '?'
    }

    /// The file name, without its folder.
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// The folder part of the path, `""` at the root.
    pub fn dir(&self) -> &str {
        self.path.rfind('/').map_or("", |i| &self.path[..i])
    }
}

/// The three lists the panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Staged,
    Unstaged,
    Untracked,
}

/// Branch and file state from `git status --porcelain=v2 --branch -z`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// The branch name, or a short commit id when detached.
    pub branch: String,
    pub detached: bool,
    /// The commit id, `None` before the first commit.
    pub oid: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub stash_count: u32,
    pub files: Vec<FileChange>,
}

impl Status {
    pub fn in_section(&self, section: Section) -> impl Iterator<Item = &FileChange> {
        self.files.iter().filter(move |f| match section {
            Section::Staged => f.is_staged(),
            Section::Unstaged => f.is_unstaged() && !f.is_untracked(),
            Section::Untracked => f.is_untracked(),
        })
    }

    pub fn staged_count(&self) -> usize {
        self.in_section(Section::Staged).count()
    }
}

fn column(c: char) -> char {
    if c == '.' {
        ' '
    } else {
        c
    }
}

fn xy(field: &str) -> (char, char) {
    let mut chars = field.chars();
    let x = chars.next().map_or(' ', column);
    let y = chars.next().map_or(' ', column);
    (x, y)
}

/// Parses `git status --porcelain=v2 --branch --show-stash -z`.
pub fn parse_status(output: &str) -> Status {
    let mut status = Status::default();
    let mut records = output.split('\0').filter(|r| !r.is_empty());
    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix("# ") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
            match key {
                "branch.oid" => status.oid = (value != "(initial)").then(|| value.to_string()),
                "branch.head" => {
                    status.detached = value == "(detached)";
                    status.branch = value.to_string();
                }
                "branch.upstream" => status.upstream = Some(value.to_string()),
                "branch.ab" => {
                    for part in value.split(' ') {
                        if let Some(n) = part.strip_prefix('+') {
                            status.ahead = n.parse().unwrap_or(0);
                        } else if let Some(n) = part.strip_prefix('-') {
                            status.behind = n.parse().unwrap_or(0);
                        }
                    }
                }
                "stash" => status.stash_count = value.parse().unwrap_or(0),
                _ => {}
            }
            continue;
        }
        let kind = record.chars().next().unwrap_or(' ');
        match kind {
            '1' => {
                let fields: Vec<&str> = record.splitn(9, ' ').collect();
                if fields.len() == 9 {
                    let (x, y) = xy(fields[1]);
                    status.files.push(FileChange::new(fields[8], x, y));
                }
            }
            '2' => {
                let fields: Vec<&str> = record.splitn(10, ' ').collect();
                let orig = records.next();
                if fields.len() == 10 {
                    let (x, y) = xy(fields[1]);
                    let mut file = FileChange::new(fields[9], x, y);
                    file.orig_path = orig.map(str::to_string);
                    status.files.push(file);
                }
            }
            'u' => {
                let fields: Vec<&str> = record.splitn(11, ' ').collect();
                if fields.len() == 11 {
                    let (x, y) = xy(fields[1]);
                    let mut file = FileChange::new(fields[10], x, y);
                    file.conflict = true;
                    status.files.push(file);
                }
            }
            '?' => {
                if let Some(path) = record.strip_prefix("? ") {
                    status.files.push(FileChange::new(path, '?', '?'));
                }
            }
            _ => {}
        }
    }
    if status.detached {
        status.branch = status.oid.as_deref().map_or("(detached)".into(), |o| o.chars().take(7).collect());
    }
    status
}

/// The status bar text, as Swift writes it: `main ^1v2, 3 changed`. A
/// branch longer than `max_branch` characters is cut with an ellipsis
/// (Settings > Status Bar > Branch name length).
pub fn status_text(status: &Status, max_branch: usize) -> String {
    let mut text = cut_branch(&status.branch, max_branch);
    if let Some(counts) = ahead_behind(status.ahead, status.behind) {
        text.push(' ');
        text.push_str(&counts);
    }
    if !status.files.is_empty() {
        text.push_str(&format!(", {} changed", status.files.len()));
    }
    text
}

/// `branch` cut to `max` characters plus an ellipsis.
fn cut_branch(branch: &str, max: usize) -> String {
    if branch.chars().count() <= max {
        return branch.to_string();
    }
    let mut cut: String = branch.chars().take(max).collect();
    cut.push('\u{2026}');
    cut
}

/// One commit of `git log`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub short: String,
    pub author: String,
    /// `2 hours ago`.
    pub when: String,
    pub subject: String,
}

/// The `--format` [`parse_log`] reads.
pub const LOG_FORMAT: &str = "--format=%H%x1f%h%x1f%an%x1f%ar%x1f%s";

pub fn parse_log(output: &str) -> Vec<Commit> {
    output
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.splitn(5, '\x1f').collect();
            (f.len() == 5).then(|| Commit {
                hash: f[0].into(),
                short: f[1].into(),
                author: f[2].into(),
                when: f[3].into(),
                subject: f[4].into(),
            })
        })
        .collect()
}

/// One local branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub current: bool,
    pub upstream: Option<String>,
    /// `[ahead 1, behind 2]`, `[gone]` or `""`.
    pub track: String,
}

/// The `--format` [`parse_branches`] reads (`git for-each-ref refs/heads`).
pub const BRANCH_FORMAT: &str = "--format=%(HEAD)%09%(refname:short)%09%(upstream:short)%09%(upstream:track)";

pub fn parse_branches(output: &str) -> Vec<Branch> {
    output
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.splitn(4, '\t').collect();
            (f.len() >= 2 && !f[1].is_empty()).then(|| Branch {
                name: f[1].into(),
                current: f[0] == "*",
                upstream: f.get(2).filter(|u| !u.is_empty()).map(|u| u.to_string()),
                track: f.get(3).unwrap_or(&"").to_string(),
            })
        })
        .collect()
}

/// The `--format` [`parse_remote_branches`] reads (`git for-each-ref refs/remotes`).
pub const REMOTE_BRANCH_FORMAT: &str = "--format=%(refname:short)%09%(symref)";

/// Remote-tracking branches (`origin/main`), without the `origin/HEAD`
/// pointers.
pub fn parse_remote_branches(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let (name, symref) = line.split_once('\t').unwrap_or((line, ""));
            let pointer = !symref.is_empty() || name.ends_with("/HEAD") || !name.contains('/');
            (!name.is_empty() && !pointer).then(|| name.to_string())
        })
        .collect()
}

/// The `--format` [`parse_recent_branches`] reads (`git reflog`).
pub const REFLOG_FORMAT: &str = "--format=%gs";

/// The branches recently switched away from, newest first and distinct,
/// read from reflog lines like `checkout: moving from a to b`.
pub fn parse_recent_branches(output: &str, limit: usize) -> Vec<String> {
    let mut recent: Vec<String> = Vec::new();
    for line in output.lines() {
        let Some(rest) = line.strip_prefix("checkout: moving from ") else { continue };
        let Some((from, _)) = rest.split_once(" to ") else { continue };
        if !from.is_empty() && !recent.iter().any(|r| r == from) {
            recent.push(from.to_string());
            if recent.len() >= limit {
                break;
            }
        }
    }
    recent
}

/// `2` ahead and `1` behind as Lucide arrows and counts (`↑2 ↓1`), or
/// `None` when level. The bundled UI font has no arrow glyphs; the icon
/// font, last in the proportional family, draws these.
pub fn ahead_behind(ahead: u32, behind: u32) -> Option<String> {
    let mut parts = Vec::new();
    if ahead > 0 {
        parts.push(format!("{}{ahead}", Icon::ArrowUp));
    }
    if behind > 0 {
        parts.push(format!("{}{behind}", Icon::ArrowDown));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// `[ahead 1, behind 2]` as `↑1 ↓2` (Lucide arrows), `[gone]` as `gone`.
pub fn track_label(track: &str) -> String {
    let inner = track.trim().trim_start_matches('[').trim_end_matches(']');
    inner
        .split(", ")
        .filter_map(|part| {
            if let Some(n) = part.strip_prefix("ahead ") {
                Some(format!("{}{n}", Icon::ArrowUp))
            } else if let Some(n) = part.strip_prefix("behind ") {
                Some(format!("{}{n}", Icon::ArrowDown))
            } else {
                (!part.is_empty()).then(|| part.to_string())
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One `git stash list` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    /// `stash@{0}`.
    pub reference: String,
    pub message: String,
}

pub const STASH_FORMAT: &str = "--format=%gd%x1f%s";

pub fn parse_stashes(output: &str) -> Vec<Stash> {
    output
        .lines()
        .filter_map(|line| {
            let (reference, message) = line.split_once('\x1f')?;
            Some(Stash { reference: reference.into(), message: message.into() })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub url: String,
}

/// Parses `git remote -v`: one entry per name, the fetch URL preferred,
/// sorted by name.
pub fn parse_remotes(output: &str) -> Vec<Remote> {
    let mut seen: Vec<Remote> = Vec::new();
    for line in output.lines() {
        let Some((name, rest)) = line.split_once('\t') else { continue };
        let url = rest.split(' ').next().unwrap_or(rest).to_string();
        match seen.iter_mut().find(|r| r.name == name) {
            Some(remote) if rest.contains("(fetch)") => remote.url = url,
            Some(_) => {}
            None => seen.push(Remote { name: name.into(), url }),
        }
    }
    seen.sort_by(|a, b| a.name.cmp(&b.name));
    seen
}

impl Remote {
    /// The https page of an ssh or git remote URL, `None` for anything else.
    pub fn web_url(&self) -> Option<String> {
        let mut url = self.url.clone();
        if let Some(rest) = url.strip_prefix("git@") {
            url = match rest.split_once(':') {
                Some((host, path)) if host.contains('.') => format!("https://{host}/{path}"),
                _ => format!("https://{rest}"),
            };
        }
        if let Some(rest) = url.strip_prefix("ssh://") {
            let rest = rest.split_once('@').map_or(rest, |(_, r)| r);
            url = format!("https://{rest}");
        }
        if let Some(stripped) = url.strip_suffix(".git") {
            url = stripped.to_string();
        }
        (url.starts_with("https://") || url.starts_with("http://")).then_some(url)
    }

    /// The host of [`Remote::web_url`], or the raw URL.
    pub fn host(&self) -> String {
        self.web_url()
            .and_then(|u| u.split("://").nth(1).and_then(|r| r.split('/').next()).map(str::to_string))
            .unwrap_or_else(|| self.url.clone())
    }
}

/// Updates `files` at once for a git command the panel runs, so the list
/// reacts before git returns (Swift's `applyOptimisticGitAction`).
pub fn apply_optimistic(files: &mut Vec<FileChange>, args: &[String]) {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["add", "-u"] => {
            for f in files.iter_mut() {
                if f.is_unstaged() && !f.is_untracked() {
                    *f = f.with_status(f.y, ' ');
                }
            }
        }
        ["add", "-A"] => {
            for f in files.iter_mut() {
                *f = stage(f);
            }
        }
        ["add", "--", targets @ ..] => {
            for f in files.iter_mut().filter(|f| targets.contains(&f.path.as_str())) {
                *f = stage(f);
            }
        }
        ["restore", "--staged", "--", targets @ ..] => {
            let all = targets == ["."];
            for f in files.iter_mut().filter(|f| f.is_staged() && (all || targets.contains(&f.path.as_str()))) {
                *f = unstage(f);
            }
        }
        ["checkout", "--", target] => files.retain(|f| f.path != *target),
        _ => {}
    }
}

fn stage(f: &FileChange) -> FileChange {
    if f.is_untracked() {
        f.with_status('A', ' ')
    } else if f.is_unstaged() {
        f.with_status(f.y, ' ')
    } else {
        f.clone()
    }
}

fn unstage(f: &FileChange) -> FileChange {
    // A file staged as new with no work-tree change goes back to untracked.
    if f.x == 'A' && f.y == ' ' {
        f.with_status('?', '?')
    } else {
        f.with_status(' ', f.x)
    }
}

/// `value` quoted for a POSIX shell.
pub fn shell_quote(value: &str) -> String {
    boo_plugin::host::shell_quote(value)
}

/// The shell line that shows the diff of `file`: the custom `diff_tool`
/// (with `{file}` replaced by the full path, or the path appended), else
/// `git diff`.
pub fn diff_command(file: &FileChange, section: Section, full_path: &str, diff_tool: &str, context: u32) -> String {
    let tool = diff_tool.trim();
    if !tool.is_empty() {
        let quoted = shell_quote(full_path);
        return if tool.contains("{file}") { tool.replace("{file}", &quoted) } else { format!("{tool} {quoted}") };
    }
    let cached = if section == Section::Staged { " --cached" } else { "" };
    format!("git diff{cached} -U{context} -- {}", shell_quote(&file.path))
}

/// The diff context setting as git takes it, clamped like Swift's
/// `DiffSettings.clampedContext`.
pub fn clamp_context(value: f64) -> u32 {
    if !value.is_finite() {
        return 3;
    }
    value.round().clamp(0.0, 20.0) as u32
}

/// A branch name git would accept, roughly (`git check-ref-format`).
pub fn valid_branch_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.starts_with('/')
        && !name.ends_with('/')
        && !name.ends_with('.')
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains("//")
        && name != "@"
        && !name.chars().any(|c| c.is_control() || " ~^:?*[\\".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = concat!(
        "# branch.oid 1234567890abcdef\0",
        "# branch.head main\0",
        "# branch.upstream origin/main\0",
        "# branch.ab +2 -1\0",
        "# stash 3\0",
        "1 M. N... 100644 100644 100644 aaa bbb src/lib.rs\0",
        "1 .M N... 100644 100644 100644 aaa bbb dir with space/file name.txt\0",
        "1 MM N... 100644 100644 100644 aaa bbb both.rs\0",
        "2 R. N... 100644 100644 100644 aaa bbb R100 new.rs\0old.rs\0",
        "u UU N... 100644 100644 100644 100644 a b c conflict.rs\0",
        "? untracked.txt\0",
    );

    #[test]
    fn parses_branch_headers() {
        let s = parse_status(STATUS);
        assert_eq!(s.branch, "main");
        assert_eq!(s.oid.as_deref(), Some("1234567890abcdef"));
        assert_eq!(s.upstream.as_deref(), Some("origin/main"));
        assert_eq!((s.ahead, s.behind, s.stash_count), (2, 1, 3));
        assert!(!s.detached);
    }

    #[test]
    fn parses_files_with_spaces_renames_and_conflicts() {
        let s = parse_status(STATUS);
        assert_eq!(s.files.len(), 6);
        assert_eq!(s.files[1].path, "dir with space/file name.txt");
        assert_eq!(s.files[1].name(), "file name.txt");
        assert_eq!(s.files[1].dir(), "dir with space");
        assert_eq!(s.files[3].path, "new.rs");
        assert_eq!(s.files[3].orig_path.as_deref(), Some("old.rs"));
        assert!(s.files[4].conflict);
        assert_eq!(s.files[5], FileChange::new("untracked.txt", '?', '?'));
    }

    #[test]
    fn sorts_files_into_sections() {
        let s = parse_status(STATUS);
        let names = |sec| s.in_section(sec).map(|f| f.path.clone()).collect::<Vec<_>>();
        assert_eq!(names(Section::Staged), ["src/lib.rs", "both.rs", "new.rs", "conflict.rs"]);
        assert_eq!(names(Section::Unstaged), ["dir with space/file name.txt", "both.rs", "conflict.rs"]);
        assert_eq!(names(Section::Untracked), ["untracked.txt"]);
        assert_eq!(s.files[1].status(), 'M');
        assert_eq!(s.files[5].status(), '?');
    }

    #[test]
    fn detached_and_initial() {
        let s = parse_status("# branch.oid abcdef1234\0# branch.head (detached)\0");
        assert!(s.detached);
        assert_eq!(s.branch, "abcdef1");
        let s = parse_status("# branch.oid (initial)\0# branch.head main\0");
        assert_eq!(s.oid, None);
        assert_eq!(s.branch, "main");
    }

    #[test]
    fn status_text_matches_swift() {
        let mut s = parse_status(STATUS);
        let (up, down) = (Icon::ArrowUp, Icon::ArrowDown);
        assert_eq!(status_text(&s, 20), format!("main {up}2 {down}1, 6 changed"));
        s.files.clear();
        s.behind = 0;
        assert_eq!(status_text(&s, 20), format!("main {up}2"));
        s.ahead = 0;
        assert_eq!(status_text(&s, 20), "main");
    }

    #[test]
    fn long_branches_are_cut_to_the_setting() {
        let mut s = parse_status(STATUS);
        s.files.clear();
        s.ahead = 0;
        s.behind = 0;
        s.branch = "feature/a-very-long-branch-name".into();
        assert_eq!(status_text(&s, 9), "feature/a\u{2026}");
        assert_eq!(status_text(&s, 80), "feature/a-very-long-branch-name");
    }

    #[test]
    fn parses_log_branches_stashes() {
        let log = parse_log("abc123\x1fabc\x1fAda\x1f2 hours ago\x1ffix: a | b\n");
        assert_eq!(log[0].short, "abc");
        assert_eq!(log[0].subject, "fix: a | b");
        let branches = parse_branches("*\tmain\torigin/main\t[ahead 1]\n \tfeature/x\t\t\n");
        assert_eq!(branches.len(), 2);
        assert!(branches[0].current);
        assert_eq!(branches[0].upstream.as_deref(), Some("origin/main"));
        assert_eq!(branches[1].upstream, None);
        assert_eq!(branches[1].name, "feature/x");
        let stashes = parse_stashes("stash@{0}\x1fWIP on main: abc msg\n");
        assert_eq!(stashes[0].reference, "stash@{0}");
    }

    #[test]
    fn parses_remote_and_recent_branches() {
        let remotes =
            parse_remote_branches("origin/HEAD\trefs/remotes/origin/main\norigin\t\norigin/main\t\nup/x/y\t\n");
        assert_eq!(remotes, vec!["origin/main", "up/x/y"]);
        let reflog = "checkout: moving from b to main\ncommit: x\ncheckout: moving from main to b\n\
                      checkout: moving from c to main\ncheckout: moving from b to c\n";
        assert_eq!(parse_recent_branches(reflog, 5), vec!["b", "main", "c"]);
        assert_eq!(parse_recent_branches(reflog, 2), vec!["b", "main"]);
        assert_eq!(track_label("[ahead 1, behind 2]"), format!("{}1 {}2", Icon::ArrowUp, Icon::ArrowDown));
        assert_eq!(track_label("[gone]"), "gone");
        assert_eq!(track_label(""), "");
    }

    #[test]
    fn remotes_prefer_fetch_and_map_to_web() {
        let remotes = parse_remotes(
            "upstream\thttps://x.org/a/b.git (fetch)\norigin\tgit@github.com:me/repo.git (push)\norigin\tgit@github.com:me/repo.git (fetch)\n",
        );
        assert_eq!(remotes.len(), 2);
        assert_eq!(remotes[0].name, "origin");
        assert_eq!(remotes[0].web_url().as_deref(), Some("https://github.com/me/repo"));
        assert_eq!(remotes[0].host(), "github.com");
        assert_eq!(remotes[1].web_url().as_deref(), Some("https://x.org/a/b"));
        let ssh = Remote { name: "o".into(), url: "ssh://git@host.io/p/r.git".into() };
        assert_eq!(ssh.web_url().as_deref(), Some("https://host.io/p/r"));
        let local = Remote { name: "o".into(), url: "/srv/repo.git".into() };
        assert_eq!(local.web_url(), None);
        assert_eq!(local.host(), "/srv/repo.git");
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn optimistic_stage_and_unstage() {
        let mut files = vec![
            FileChange::new("a", ' ', 'M'),
            FileChange::new("b", '?', '?'),
            FileChange::new("c", 'A', ' '),
            FileChange::new("d", 'M', ' '),
        ];
        apply_optimistic(&mut files, &args(&["add", "--", "a", "b"]));
        assert_eq!((files[0].x, files[0].y), ('M', ' '));
        assert_eq!((files[1].x, files[1].y), ('A', ' '));
        apply_optimistic(&mut files, &args(&["restore", "--staged", "--", "c"]));
        assert!(files[2].is_untracked());
        apply_optimistic(&mut files, &args(&["restore", "--staged", "--", "."]));
        assert_eq!((files[3].x, files[3].y), (' ', 'M'));
        assert!(files[1].is_untracked());
        apply_optimistic(&mut files, &args(&["add", "-u"]));
        assert_eq!((files[3].x, files[3].y), ('M', ' '));
        assert!(files[1].is_untracked(), "add -u leaves untracked files");
        apply_optimistic(&mut files, &args(&["checkout", "--", "a"]));
        assert!(files.iter().all(|f| f.path != "a"));
    }

    #[test]
    fn diff_commands() {
        let f = FileChange::new("a b.rs", 'M', ' ');
        assert_eq!(diff_command(&f, Section::Staged, "/r/a b.rs", "", 3), "git diff --cached -U3 -- 'a b.rs'");
        assert_eq!(diff_command(&f, Section::Unstaged, "/r/a b.rs", "", 0), "git diff -U0 -- 'a b.rs'");
        assert_eq!(diff_command(&f, Section::Unstaged, "/r/a b.rs", "code -d {file}", 3), "code -d '/r/a b.rs'");
        assert_eq!(diff_command(&f, Section::Unstaged, "/r/x", "difft", 3), "difft /r/x");
        assert_eq!(clamp_context(25.0), 20);
        assert_eq!(clamp_context(f64::NAN), 3);
    }

    #[test]
    fn branch_names() {
        assert!(valid_branch_name("feature/x-1"));
        for bad in ["", "-x", "a b", "a..b", "x.lock", "a~1", "x/", "@"] {
            assert!(!valid_branch_name(bad), "{bad}");
        }
    }
}
