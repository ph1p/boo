//! Pure model: the ssh config parser, the ssh command line reader, and the
//! grouping and filtering of the host list.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// One concrete `Host` alias from an ssh config file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshHost {
    pub alias: String,
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    /// From a `# boo: group=… tags=a,b` comment.
    pub group: Option<String>,
    pub tags: Vec<String>,
    /// File and 1-based line of the `Host` line.
    pub file: String,
    pub line: usize,
}

impl SshHost {
    /// `user@host:port` as ssh will resolve it, for display.
    pub fn address(&self) -> String {
        let mut s = self.user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
        s.push_str(self.host_name.as_deref().unwrap_or(&self.alias));
        if let Some(port) = self.port.filter(|p| *p != 22) {
            s.push_str(&format!(":{port}"));
        }
        s
    }

    /// The command that connects to this host.
    pub fn command(&self) -> String {
        format!("ssh {}", shell_quote(&self.alias))
    }
}

/// `value` in single quotes for a POSIX shell, unquoted when safe.
pub fn shell_quote(value: &str) -> String {
    if !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+:@%~=,".contains(c)) {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshConfig {
    pub hosts: Vec<SshHost>,
    /// Every file read, the root first; watch these for changes.
    pub files: Vec<String>,
}

pub const MAX_INCLUDE_DEPTH: usize = 16;

/// Reads `Host` blocks from the ssh config at `path`, following `Include`.
/// Only what the Hosts list needs: wildcard and negated patterns are
/// skipped, `Match` blocks are ignored, and the first value of a keyword
/// wins (as in ssh). Relative includes resolve against `ssh_dir`.
pub fn parse_config(path: &Path, ssh_dir: &Path) -> SshConfig {
    let mut config = SshConfig::default();
    let mut seen = HashSet::new();
    read(path, ssh_dir, 0, &mut config, &mut seen, &|p| fs::read_to_string(p).ok());
    config
}

/// [`parse_config`] over an in-memory file system, for tests.
pub fn parse_config_with(path: &Path, ssh_dir: &Path, load: &dyn Fn(&Path) -> Option<String>) -> SshConfig {
    let mut config = SshConfig::default();
    let mut seen = HashSet::new();
    read(path, ssh_dir, 0, &mut config, &mut seen, load);
    config
}

type Meta = (Option<String>, Vec<String>);

fn apply(hosts: &mut [SshHost], meta: &Meta, indices: &[usize]) {
    for &i in indices {
        if let Some(group) = &meta.0 {
            hosts[i].group = Some(group.clone());
        }
        if !meta.1.is_empty() {
            hosts[i].tags = meta.1.clone();
        }
    }
}

fn read(
    path: &Path,
    ssh_dir: &Path,
    depth: usize,
    config: &mut SshConfig,
    seen: &mut HashSet<PathBuf>,
    load: &dyn Fn(&Path) -> Option<String>,
) {
    let path = normalize(path);
    if depth > MAX_INCLUDE_DEPTH || !seen.insert(path.clone()) {
        return;
    }
    let file = path.to_string_lossy().into_owned();
    config.files.push(file.clone());
    let Some(text) = load(&path) else { return };

    // Indices into config.hosts of the block being read.
    let mut current: Vec<usize> = Vec::new();
    let mut pending: Option<Meta> = None;
    let mut aliases: HashSet<String> = config.hosts.iter().map(|h| h.alias.clone()).collect();

    for (offset, raw) in text.lines().enumerate() {
        let line = raw.trim_matches([' ', '\t', '\r']);
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            if let Some(meta) = boo_meta(line) {
                pending = Some(meta);
            }
            continue;
        }
        let Some((key, value)) = keyword(line) else { continue };
        match key.as_str() {
            "host" => {
                current.clear();
                for pattern in words(&value, false) {
                    if is_pattern(&pattern) || !aliases.insert(pattern.clone()) {
                        continue;
                    }
                    config.hosts.push(SshHost {
                        alias: pattern,
                        file: file.clone(),
                        line: offset + 1,
                        ..Default::default()
                    });
                    current.push(config.hosts.len() - 1);
                }
                // A `# boo:` comment right above a Host line belongs to it.
                if let Some(meta) = &pending {
                    apply(&mut config.hosts, meta, &current);
                }
            }
            "match" => current.clear(),
            "include" => {
                for target in words(&value, false) {
                    for included in expand_include(&target, ssh_dir) {
                        read(&included, ssh_dir, depth + 1, config, seen, load);
                    }
                }
                aliases = config.hosts.iter().map(|h| h.alias.clone()).collect();
            }
            _ => {
                if let Some(meta) = &pending {
                    apply(&mut config.hosts, meta, &current);
                }
                let first = words(&value, false).into_iter().next();
                for &i in &current {
                    let host = &mut config.hosts[i];
                    match key.as_str() {
                        "hostname" if host.host_name.is_none() => host.host_name = first.clone(),
                        "user" if host.user.is_none() => host.user = first.clone(),
                        "port" if host.port.is_none() => host.port = first.as_deref().and_then(|p| p.parse().ok()),
                        _ => {}
                    }
                }
            }
        }
        pending = None;
    }
    if let Some(meta) = &pending {
        apply(&mut config.hosts, meta, &current);
    }
}

/// Removes `.` and resolves `..` lexically (as `standardizingPath`).
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// `Key value` or `Key=value`, key lowercased; `None` for a bare word.
pub fn keyword(line: &str) -> Option<(String, String)> {
    let split = line.find([' ', '\t', '='])?;
    let key = line[..split].to_lowercase();
    let mut rest = line[split..].trim_start_matches([' ', '\t']);
    if let Some(after) = rest.strip_prefix('=') {
        rest = after.trim_start_matches([' ', '\t']);
    }
    Some((key, rest.to_string()))
}

/// Whitespace-separated words; double quotes (and single quotes, for shell
/// command lines) group, a `#` that starts a word ends the line.
pub fn words(value: &str, single_quotes: bool) -> Vec<String> {
    let mut result = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut in_word = false;
    for ch in value.chars() {
        if Some(ch) == quote {
            quote = None;
        } else if quote.is_none() && (ch == '"' || (single_quotes && ch == '\'')) {
            quote = Some(ch);
            in_word = true;
        } else if quote.is_some() {
            word.push(ch);
        } else if ch == ' ' || ch == '\t' {
            if in_word {
                result.push(std::mem::take(&mut word));
            }
            word.clear();
            in_word = false;
        } else if ch == '#' && !in_word {
            break;
        } else {
            word.push(ch);
            in_word = true;
        }
    }
    if in_word {
        result.push(word);
    }
    result
}

pub fn is_pattern(alias: &str) -> bool {
    alias.contains(['*', '?', '!'])
}

/// `# boo: group=prod tags=db,eu`.
pub fn boo_meta(comment: &str) -> Option<Meta> {
    let body = comment.trim_start_matches('#').trim_matches([' ', '\t']);
    if body.len() < 4 || !body[..4].eq_ignore_ascii_case("boo:") {
        return None;
    }
    let mut group = None;
    let mut tags = Vec::new();
    for part in words(&body[4..], false) {
        let Some((key, value)) = part.split_once('=') else { continue };
        if value.is_empty() {
            continue;
        }
        match key.to_lowercase().as_str() {
            "group" => group = Some(value.to_string()),
            "tags" | "tag" => {
                tags = value.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
            }
            _ => {}
        }
    }
    (group.is_some() || !tags.is_empty()).then_some((group, tags))
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

/// Relative includes resolve against `ssh_dir`; globs expand sorted.
pub fn expand_include(target: &str, ssh_dir: &Path) -> Vec<PathBuf> {
    let expanded = match target.strip_prefix("~/") {
        Some(rest) => home_dir().map_or_else(|| PathBuf::from(target), |h| h.join(rest)),
        None => PathBuf::from(target),
    };
    let path = if expanded.is_absolute() { expanded } else { ssh_dir.join(expanded) };
    let text = path.to_string_lossy();
    if !text.contains(['*', '?', '[']) {
        return vec![path];
    }
    let mut found = glob(&path);
    found.sort();
    found
}

/// Expands a path whose components may hold `*`, `?` and `[...]`.
fn glob(path: &Path) -> Vec<PathBuf> {
    let mut bases = vec![PathBuf::new()];
    for component in path.components() {
        let part = component.as_os_str().to_string_lossy();
        if !part.contains(['*', '?', '[']) {
            for base in &mut bases {
                base.push(component.as_os_str());
            }
            continue;
        }
        let mut next = Vec::new();
        for base in &bases {
            let Ok(entries) = fs::read_dir(base) else { continue };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') && !part.starts_with('.') {
                    continue;
                }
                if wildcard_match(&part, &name) {
                    next.push(base.join(&name));
                }
            }
        }
        bases = next;
    }
    bases.into_iter().filter(|p| p.exists()).collect()
}

/// fnmatch for one path component: `*`, `?` and `[abc]`/`[a-z]`/`[!a]`.
pub fn wildcard_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    fn class(p: &[char], c: char) -> Option<(bool, usize)> {
        // Returns (matched, length of the class incl. brackets).
        let mut i = 1;
        let negate = matches!(p.get(1), Some('!') | Some('^'));
        if negate {
            i += 1;
        }
        let mut matched = false;
        let start = i;
        while i < p.len() && (p[i] != ']' || i == start) {
            if i + 2 < p.len() && p[i + 1] == '-' && p[i + 2] != ']' {
                matched |= p[i] <= c && c <= p[i + 2];
                i += 3;
            } else {
                matched |= p[i] == c;
                i += 1;
            }
        }
        (i < p.len()).then_some((matched != negate, i + 1))
    }
    fn go(p: &[char], n: &[char]) -> bool {
        match p.first() {
            None => n.is_empty(),
            Some('*') => (0..=n.len()).any(|k| go(&p[1..], &n[k..])),
            Some('?') => !n.is_empty() && go(&p[1..], &n[1..]),
            Some('[') => match (n.first(), class(p, n.first().copied().unwrap_or('\0'))) {
                (Some(_), Some((true, len))) => go(&p[len..], &n[1..]),
                (Some(c), None) => *c == '[' && go(&p[1..], &n[1..]),
                _ => false,
            },
            Some(c) => n.first() == Some(c) && go(&p[1..], &n[1..]),
        }
    }
    go(&p, &n)
}

/// Options of ssh(1) that take an argument.
const WITH_ARGUMENT: &str = "BbcDEeFIiJLlmOoPpQRSWw";

/// `user@host` or `host` for `ssh [opts] dest [cmd]`; `None` when not ssh.
pub fn ssh_destination(command: &str) -> Option<String> {
    let tokens = words(command, true);
    let first = tokens.first()?;
    if first.rsplit('/').next() != Some("ssh") {
        return None;
    }
    let mut i = 1;
    while i < tokens.len() {
        let token = &tokens[i];
        if token == "--" {
            return tokens.get(i + 1).cloned();
        }
        if !token.starts_with('-') || token.chars().count() < 2 {
            return Some(token.clone());
        }
        // `-p22` carries its value; `-p 22` takes the next token.
        let flags: Vec<char> = token.chars().skip(1).collect();
        if let Some(index) = flags.iter().position(|c| WITH_ARGUMENT.contains(*c)) {
            if index == flags.len() - 1 {
                i += 1;
            }
        }
        i += 1;
    }
    None
}

/// The host part of `user@host` / `ssh://user@host:port`.
pub fn ssh_host(destination: &str) -> &str {
    let mut d = destination;
    if let Some(rest) = d.strip_prefix("ssh://") {
        d = rest.rsplit_once(':').map_or(rest, |(head, _)| head);
    }
    d.rsplit_once('@').map_or(d, |(_, host)| host)
}

/// The alias a destination (`user@host`) refers to, matched by alias first,
/// then by HostName.
pub fn alias_for<'a>(hosts: &'a [SshHost], destination: &str) -> Option<&'a str> {
    let host = ssh_host(destination);
    hosts
        .iter()
        .find(|h| h.alias == host)
        .or_else(|| hosts.iter().find(|h| h.host_name.as_deref() == Some(host)))
        .map(|h| h.alias.as_str())
}

/// Whether `host` matches the filter text (alias, address, group, tags).
pub fn matches(host: &SshHost, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    host.alias.to_lowercase().contains(&q)
        || host.address().to_lowercase().contains(&q)
        || host.group.as_deref().is_some_and(|g| g.to_lowercase().contains(&q))
        || host.tags.iter().any(|t| t.to_lowercase().contains(&q))
}

/// One group of the list: `None` is the ungrouped rest ("Other").
#[derive(Debug, PartialEq)]
pub struct Group<'a> {
    pub name: Option<String>,
    pub hosts: Vec<&'a SshHost>,
}

/// Filters and groups `hosts`: named groups alphabetically, ungrouped last.
/// Within a group the most recently connected come first, then file order.
pub fn grouped<'a>(hosts: &'a [SshHost], query: &str, recent: &HashMap<String, u64>) -> Vec<Group<'a>> {
    let mut groups: Vec<Group<'a>> = Vec::new();
    for host in hosts.iter().filter(|h| matches(h, query)) {
        match groups.iter_mut().find(|g| g.name == host.group) {
            Some(group) => group.hosts.push(host),
            None => groups.push(Group { name: host.group.clone(), hosts: vec![host] }),
        }
    }
    groups.sort_by(|a, b| match (&a.name, &b.name) {
        (Some(x), Some(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    for group in &mut groups {
        // Stable: equal recency keeps file order.
        group.hosts.sort_by_key(|h| std::cmp::Reverse(recent.get(&h.alias).copied().unwrap_or(0)));
    }
    groups
}

/// `now`, `5m`, `3h`, `2d`, `4w`, `1y` for an age in seconds.
pub fn compact_age(seconds: u64) -> String {
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        86_400..1_209_600 => format!("{}d", seconds / 86_400),
        1_209_600..31_536_000 => format!("{}w", seconds / 604_800),
        _ => format!("{}y", seconds / 31_536_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(files: &[(&str, &str)]) -> SshConfig {
        let map: HashMap<PathBuf, String> = files.iter().map(|(p, t)| (PathBuf::from(p), t.to_string())).collect();
        parse_config_with(Path::new(files[0].0), Path::new("/h/.ssh"), &move |p| map.get(p).cloned())
    }

    #[test]
    fn reads_hosts_and_first_value_wins() {
        let c = parse(&[(
            "/h/.ssh/config",
            "Host web db\n  HostName 10.0.0.1\n  HostName ignored\n  User=root\n  Port 2222\nHost *\n  User x\n",
        )]);
        assert_eq!(c.hosts.len(), 2);
        assert_eq!(c.hosts[0].alias, "web");
        assert_eq!(c.hosts[0].host_name.as_deref(), Some("10.0.0.1"));
        assert_eq!(c.hosts[1].user.as_deref(), Some("root"));
        assert_eq!(c.hosts[1].port, Some(2222));
        assert_eq!(c.hosts[1].line, 1);
        assert_eq!(c.hosts[0].address(), "root@10.0.0.1:2222");
    }

    #[test]
    fn skips_patterns_negations_and_match_blocks() {
        let c = parse(&[("/h/.ssh/config", "Host a* !b c?\nHost real\nMatch host real\n  User nope\n")]);
        assert_eq!(c.hosts.iter().map(|h| h.alias.as_str()).collect::<Vec<_>>(), vec!["real"]);
        assert_eq!(c.hosts[0].user, None);
    }

    #[test]
    fn follows_includes_once_and_skips_duplicates() {
        let c = parse(&[
            ("/h/.ssh/config", "Include conf.d/a\nInclude /h/.ssh/config\nHost a\n  User root\n"),
            ("/h/.ssh/conf.d/a", "Host a\n  User inc\nHost b\n"),
        ]);
        // Paths come back with native separators.
        let files: Vec<&Path> = c.files.iter().map(Path::new).collect();
        assert_eq!(files, vec![Path::new("/h/.ssh/config"), Path::new("/h/.ssh/conf.d/a")]);
        assert_eq!(c.hosts.len(), 2);
        assert_eq!(c.hosts[0].user.as_deref(), Some("inc"));
        assert_eq!(Path::new(&c.hosts[0].file), Path::new("/h/.ssh/conf.d/a"));
    }

    #[test]
    fn include_loops_stop() {
        let c = parse(&[("/h/.ssh/config", "Include config\nHost a\n")]);
        assert_eq!(c.hosts.len(), 1);
        assert_eq!(c.files.len(), 1);
    }

    #[test]
    fn boo_meta_applies_to_next_host_or_current_block() {
        let c = parse(&[(
            "/h/.ssh/config",
            "# boo: group=prod tags=db,eu\nHost a\n  HostName x\nHost b\n  # boo: tag=web\n  User u\n",
        )]);
        assert_eq!(c.hosts[0].group.as_deref(), Some("prod"));
        assert_eq!(c.hosts[0].tags, vec!["db", "eu"]);
        assert_eq!(c.hosts[1].tags, vec!["web"]);
        assert_eq!(c.hosts[1].group, None);
        assert_eq!(boo_meta("# not boo"), None);
        assert_eq!(boo_meta("#boo: group="), None);
    }

    #[test]
    fn keyword_and_words() {
        assert_eq!(keyword("Host = a"), Some(("host".into(), "a".into())));
        assert_eq!(keyword("HostName\tx"), Some(("hostname".into(), "x".into())));
        assert_eq!(keyword("bare"), None);
        assert_eq!(words("a \"b c\" d#x # comment", false), vec!["a", "b c", "d#x"]);
        assert_eq!(words("ssh 'a b'", true), vec!["ssh", "a b"]);
        assert_eq!(words("ssh 'a b'", false), vec!["ssh", "'a", "b'"]);
    }

    #[test]
    fn wildcards() {
        assert!(wildcard_match("*.conf", "a.conf"));
        assert!(!wildcard_match("*.conf", "a.cfg"));
        assert!(wildcard_match("h?st", "host"));
        assert!(wildcard_match("[a-c]x", "bx"));
        assert!(!wildcard_match("[!a-c]x", "bx"));
    }

    #[test]
    fn glob_include_expands_sorted() {
        let dir = std::env::temp_dir().join(format!("boo-hosts-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("conf.d")).unwrap();
        fs::write(dir.join("conf.d/b.conf"), "Host b\n").unwrap();
        fs::write(dir.join("conf.d/a.conf"), "Host a\n").unwrap();
        fs::write(dir.join("conf.d/skip.txt"), "Host s\n").unwrap();
        fs::write(dir.join("config"), "Include conf.d/*.conf\n").unwrap();
        let c = parse_config(&dir.join("config"), &dir);
        assert_eq!(c.hosts.iter().map(|h| h.alias.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn destination_of_ssh_commands() {
        assert_eq!(ssh_destination("ssh web").as_deref(), Some("web"));
        assert_eq!(ssh_destination("ssh -p 22 -v root@web uptime").as_deref(), Some("root@web"));
        assert_eq!(ssh_destination("ssh -p22 web").as_deref(), Some("web"));
        assert_eq!(ssh_destination("ssh -vJ jump web").as_deref(), Some("web"));
        assert_eq!(ssh_destination("ssh -- web").as_deref(), Some("web"));
        assert_eq!(ssh_destination("/usr/bin/ssh 'my host'").as_deref(), Some("my host"));
        assert_eq!(ssh_destination("sshfs web"), None);
        assert_eq!(ssh_destination("ssh -v"), None);
    }

    #[test]
    fn host_of_destination() {
        assert_eq!(ssh_host("root@web"), "web");
        assert_eq!(ssh_host("ssh://root@web:2222"), "web");
        assert_eq!(ssh_host("web"), "web");
    }

    fn host(alias: &str, group: Option<&str>) -> SshHost {
        SshHost { alias: alias.into(), group: group.map(Into::into), ..Default::default() }
    }

    #[test]
    fn alias_matches_alias_then_hostname() {
        let mut b = host("b", None);
        b.host_name = Some("a".into());
        let hosts = vec![b, host("a", None)];
        assert_eq!(alias_for(&hosts, "u@a"), Some("a"));
        let mut c = host("c", None);
        c.host_name = Some("10.0.0.9".into());
        assert_eq!(alias_for(&[c], "10.0.0.9"), Some("c"));
    }

    #[test]
    fn groups_sort_and_filter() {
        let mut tagged = host("t", None);
        tagged.tags = vec!["eu".into()];
        let hosts = vec![host("x", None), host("y", Some("zeta")), host("z", Some("Alpha")), tagged, host("w", None)];
        let recent = HashMap::from([("w".to_string(), 10)]);
        let groups = grouped(&hosts, "", &recent);
        let names: Vec<_> = groups.iter().map(|g| g.name.as_deref()).collect();
        assert_eq!(names, vec![Some("Alpha"), Some("zeta"), None]);
        let other: Vec<_> = groups[2].hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(other, vec!["w", "x", "t"]);
        let filtered = grouped(&hosts, "EU", &recent);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].hosts[0].alias, "t");
        assert_eq!(grouped(&hosts, "alp", &recent)[0].hosts[0].alias, "z");
    }

    #[test]
    fn command_and_age() {
        assert_eq!(host("web", None).command(), "ssh web");
        assert_eq!(host("a b", None).command(), "ssh 'a b'");
        assert_eq!(compact_age(5), "now");
        assert_eq!(compact_age(120), "2m");
        assert_eq!(compact_age(7200), "2h");
        assert_eq!(compact_age(86_400 * 3), "3d");
        assert_eq!(compact_age(86_400 * 21), "3w");
        assert_eq!(compact_age(31_536_000 * 2), "2y");
    }
}
