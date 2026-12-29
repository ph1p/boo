//! Pure model of the remote explorer: the POSIX scripts it runs remotely,
//! the parsers for their output, path helpers and the browse history. No
//! I/O and no egui here.
//!
//! Scripts run as `sh -c <script>` and always `exit 0`: a non-zero exit is
//! indistinguishable from "unreachable", so per-item failures travel
//! in-band as marker lines instead.

/// Separates the per-directory sections of a batched listing.
pub const SECTION_MARKER: char = '\u{1E}';
/// A section holding only this line is a directory that can't be read.
pub const UNREADABLE_MARKER: &str = "\u{15}";
/// Prefix of the line a file operation prints when it failed (then stderr).
pub const FAILURE_MARKER: &str = "\u{1D}FAIL";
/// Marks the name a duplicate script chose.
pub const NAME_MARKER: char = '\u{1E}';

/// One item of a remote folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

impl Entry {
    pub fn is_hidden(&self) -> bool {
        self.name.starts_with('.')
    }
}

/// `value` quoted for a POSIX shell when it holds a special character.
/// `~` counts as special, so a name never expands.
pub fn shell_escape(value: &str) -> String {
    const SPECIAL: &str = " '\"\\$`!#&|;(){}[]<>*?~\t\n";
    if value.is_empty() {
        return "''".into();
    }
    if value.chars().any(|c| SPECIAL.contains(c)) {
        return format!("'{}'", value.replace('\'', "'\\''"));
    }
    value.to_string()
}

/// A remote path for a script: a leading `~` stays unquoted so the remote
/// shell expands it, the rest is quoted per component.
pub fn shell_esc_path(path: &str) -> String {
    if path == "~" {
        return "~".into();
    }
    if let Some(relative) = path.strip_prefix("~/") {
        if relative.is_empty() {
            return "~/".into();
        }
        let parts: Vec<String> = relative.split('/').map(shell_escape).collect();
        return format!("~/{}", parts.join("/"));
    }
    shell_escape(path)
}

pub fn child_path(dir: &str, name: &str) -> String {
    if dir == "/" {
        format!("/{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// The parent folder (`/a/b` -> `/a`, `/a` -> `/`, `a` -> ``).
pub fn parent(path: &str) -> String {
    let trimmed = if path.len() > 1 { path.trim_end_matches('/') } else { path };
    match trimmed.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => trimmed[..i].to_string(),
        None => String::new(),
    }
}

/// The last path component (`/a/b/` -> `b`, `/` -> ``).
pub fn last_component(path: &str) -> String {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string()
}

/// `name.ext` -> (`name`, `ext`); dot files and names without a dot have no
/// extension.
pub fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => (&name[..i], &name[i + 1..]),
        _ => (name, ""),
    }
}

/// `path` with `~` replaced by `home`; `None` while the home is unknown.
pub fn resolve_tilde(path: &str, home: Option<&str>) -> Option<String> {
    let home = home?;
    if path == "~" {
        return Some(home.to_string());
    }
    if let Some(rest) = path.strip_prefix("~/") {
        return Some(format!("{home}/{rest}"));
    }
    Some(path.to_string())
}

/// The terminal's remote cwd, `~` when unknown.
pub fn remote_root_path(cwd: &str) -> String {
    let cwd = cwd.trim();
    if cwd.is_empty() {
        "~".into()
    } else {
        cwd.to_string()
    }
}

/// The navigation bar's label: relative to the terminal folder when inside
/// it, else abbreviated against the remote home.
pub fn display_path(root: &str, cwd: &str, home: Option<&str>) -> String {
    if root == cwd {
        return last_component(root);
    }
    if !cwd.is_empty() {
        if let Some(rest) = root.strip_prefix(&format!("{cwd}/")) {
            return format!("./{rest}");
        }
    }
    if let Some(home) = home {
        if root == home {
            return "~".into();
        }
        if let Some(rest) = root.strip_prefix(&format!("{home}/")) {
            return format!("~/{rest}");
        }
    }
    root.to_string()
}

/// The key a tree is cached under: `target:path`.
pub fn cache_key(target: &str, path: &str) -> String {
    format!("{target}:{path}")
}

/// The local mirror of a remote file under `temp`, by target and path.
pub fn cache_path(temp: &str, target: &str, remote: &str) -> String {
    let host: String =
        target.chars().map(|c| if c.is_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    let relative = remote.strip_prefix('/').unwrap_or(remote);
    format!("{}/Boo-remote/{host}/{relative}", temp.trim_end_matches('/'))
}

/// `name`, or `name 2`, `name 3`... (before the extension): the first free one.
pub fn unique_path(dir: &str, name: &str, exists: impl Fn(&str) -> bool) -> String {
    let first = child_path(dir, name);
    if !exists(&first) {
        return first;
    }
    let (stem, ext) = split_extension(name);
    let suffix = if ext.is_empty() { String::new() } else { format!(".{ext}") };
    (2..).map(|n| child_path(dir, &format!("{stem} {n}{suffix}"))).find(|candidate| !exists(candidate)).unwrap_or(first)
}

/// Paths grouped by parent folder, in first-seen order: one tar stream each.
pub fn group_by_parent(paths: &[String]) -> Vec<(String, Vec<String>)> {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for path in paths {
        let name = last_component(path);
        if name.is_empty() {
            continue;
        }
        let mut dir = parent(path);
        if dir.is_empty() {
            dir = "/".into();
        }
        match groups.iter_mut().find(|(p, _)| *p == dir) {
            Some((_, names)) => names.push(name),
            None => groups.push((dir, vec![name])),
        }
    }
    groups
}

/// A typed name, cleaned. With
/// `allow_nesting`, `a/b/c.txt` is a path; `None` for empty input, `.`/`..`
/// components or a `/` without nesting.
pub fn clean_name(input: &str, allow_nesting: bool) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() || (!allow_nesting && trimmed.contains('/')) {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('/').filter(|p| !p.is_empty()).map(str::trim).collect();
    if parts.is_empty() || parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains('\0')) {
        return None;
    }
    Some(parts.join("/"))
}

pub const HOME_SCRIPT: &str = "echo ~";

/// Lists each of `paths` in one round-trip, one marked section per folder.
pub fn list_script(paths: &[String]) -> String {
    let quoted: Vec<String> = paths.iter().map(|p| shell_esc_path(p)).collect();
    format!(
        "for d in {}; do printf '\\036\\n'; if [ -d \"$d\" ] && [ -r \"$d\" ] && [ -x \"$d\" ]; then ls -1Ap \"$d\" \
         2>/dev/null; else printf '\\025\\n'; fi; done; exit 0",
        quoted.join(" ")
    )
}

/// Wraps a file-operation body so a failure prints the marker and stderr.
pub fn operation_script(body: &str) -> String {
    format!("err=$( {{ {body} ; }} 2>&1 >/dev/null ) || printf '\\035FAIL%s' \"$err\"; exit 0")
}

/// What [`move_script`] and [`create_script`] print when the name is taken;
/// [`failure`] reads it as [`OpError::NameTaken`].
pub const NAME_TAKEN: &str = "boo:name-taken";

/// Why a file operation failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpError {
    NameTaken,
    Failed(String),
}

impl std::fmt::Display for OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::NameTaken => "An item with that name already exists",
            Self::Failed(message) => message,
        })
    }
}

pub fn move_script(from: &str, to: &str) -> String {
    let dest = shell_esc_path(to);
    operation_script(&format!(
        "if [ -e {dest} ] || [ -L {dest} ]; then echo '{NAME_TAKEN}' >&2; false; else mv -- \
         {} {dest}; fi",
        shell_esc_path(from)
    ))
}

/// Moves `from` over the existing `to`. The old item steps aside first and
/// comes back when the move fails.
pub fn replace_script(from: &str, to: &str) -> String {
    let (from, dest) = (shell_esc_path(from), shell_esc_path(to));
    let aside = shell_esc_path(&child_path(&parent(to), ".boo-replaced-"));
    operation_script(&format!(
        "old={aside}$$ && [ ! -e \"$old\" ] && mv -- {dest} \"$old\" && if mv -- {from} {dest}; then rm -rf -- \"$old\"; \
         else mv -- \"$old\" {dest}; false; fi"
    ))
}

/// Whether dragging `path` onto the folder `dir` moves anything: not into
/// the folder it is in, and not into itself.
pub fn can_move(path: &str, dir: &str) -> bool {
    parent(path) != dir && !is_within(dir, path)
}

/// Whether `path` is `folder` or lies below it.
pub fn is_within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || folder.ends_with('/'))
}

/// Creates `relative` (`a/b/c.txt` makes the missing folders) in `parent`.
pub fn create_script(parent: &str, relative: &str, is_dir: bool) -> String {
    let n = shell_escape(relative);
    let make =
        if is_dir { format!("mkdir -p -- {n}") } else { format!("mkdir -p -- \"$(dirname -- {n})\" && : > {n}") };
    operation_script(&format!(
        "cd {} && if [ -e {n} ] || [ -L {n} ]; then echo '{NAME_TAKEN}' >&2; false; else \
         {make}; fi",
        shell_esc_path(parent)
    ))
}

/// `name copy.ext`, then `name copy 2.ext`...; reports the name after
/// [`NAME_MARKER`] on fd 3 (the body's own stdout is discarded).
pub fn duplicate_script(path: &str) -> String {
    let name = last_component(path);
    let (stem, ext) = split_extension(&name);
    let s = shell_escape(stem);
    let x = shell_escape(&if ext.is_empty() { String::new() } else { format!(".{ext}") });
    format!(
        "exec 3>&1; {}",
        operation_script(&format!(
            "cd {} && s={s} && x={x} && n=\"$s copy$x\" && i=2 && while [ -e \"$n\" ] || [ -L \"$n\" ]; do n=\"$s \
             copy $i$x\"; i=$((i+1)); done && cp -R -- {} \"$n\" && printf '\\036%s' \"$n\" >&3",
            shell_esc_path(&parent(path)),
            shell_escape(&name)
        ))
    )
}

pub fn delete_script(paths: &[String]) -> String {
    let quoted: Vec<String> = paths.iter().map(|p| shell_esc_path(p)).collect();
    operation_script(&format!("rm -rf -- {}", quoted.join(" ")))
}

/// Prints which of `names` already exist in `dir`.
pub fn existing_names_script(names: &[String], dir: &str) -> String {
    let quoted: Vec<String> = names.iter().map(|n| shell_escape(n)).collect();
    format!(
        "cd {} 2>/dev/null || exit 0; for n in {}; do if [ -e \"$n\" ] || [ -L \"$n\" ]; then printf '%s\\n' \"$n\"; \
         fi; done; exit 0",
        shell_esc_path(dir),
        quoted.join(" ")
    )
}

/// `./name` so a leading `-` can't read as a tar option.
pub fn download_script(parent: &str, names: &[String]) -> String {
    let items: Vec<String> = names.iter().map(|n| shell_escape(&format!("./{n}"))).collect();
    format!("cd {} && exec tar -cf - {}", shell_esc_path(parent), items.join(" "))
}

pub fn upload_script(dest: &str) -> String {
    format!("cd {} && exec tar -xf -", shell_esc_path(dest))
}

/// Directories first, then by name, case-insensitive.
pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
}

/// One listing per path: `None` for an unreadable folder or a missing section.
pub fn parse_listing(output: &str, paths: &[String]) -> Vec<Option<Vec<Entry>>> {
    let marker = format!("{SECTION_MARKER}\n");
    // Anything before the first marker is shell noise (motd, rc output).
    let sections: Vec<&str> = output.split(marker.as_str()).skip(1).collect();
    paths
        .iter()
        .enumerate()
        .map(|(i, dir)| {
            let section = sections.get(i)?;
            let lines: Vec<&str> = section.split('\n').filter(|l| !l.is_empty()).collect();
            if lines.first() == Some(&UNREADABLE_MARKER) {
                return None;
            }
            let mut entries: Vec<Entry> = lines
                .iter()
                .filter_map(|line| {
                    let is_dir = line.ends_with('/');
                    let name = line.strip_suffix('/').unwrap_or(line);
                    (!name.is_empty()).then(|| Entry { name: name.into(), path: child_path(dir, name), is_dir })
                })
                .collect();
            sort_entries(&mut entries);
            Some(entries)
        })
        .collect()
}

/// Why an operation failed, `None` when it succeeded.
pub fn failure(output: &str) -> Option<OpError> {
    let at = output.find(FAILURE_MARKER)?;
    let detail = output[at + FAILURE_MARKER.len()..].trim();
    if detail.contains(NAME_TAKEN) {
        return Some(OpError::NameTaken);
    }
    Some(OpError::Failed(if detail.is_empty() {
        "Remote command failed".into()
    } else {
        detail.chars().take(200).collect()
    }))
}

/// The name a script reported after [`NAME_MARKER`].
pub fn reported_name(output: &str) -> Option<String> {
    let at = output.rfind(NAME_MARKER)?;
    let name = output[at + NAME_MARKER.len_utf8()..].trim_matches(['\n', '\r']);
    (!name.is_empty()).then(|| name.to_string())
}

/// The remote home from `echo ~`, when it is an absolute path.
pub fn parse_home(output: &str) -> Option<String> {
    let home = output.trim();
    home.starts_with('/').then(|| home.to_string())
}

/// The names `existing_names_script` printed.
pub fn parse_names(output: &str) -> Vec<String> {
    output.split('\n').filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// Extensions and names that open in an editor: Swift's built-in
/// `builtInEditorFilePatterns`. The `*` patterns are name prefixes.
const EDITOR_NAMES: &[&str] = &[
    "swift",
    "m",
    "mm",
    "h",
    "hh",
    "hpp",
    "c",
    "cc",
    "cpp",
    "cxx",
    "cs",
    "js",
    "ts",
    "jsx",
    "tsx",
    "mjs",
    "cjs",
    "mts",
    "cts",
    "py",
    "rb",
    "go",
    "rs",
    "java",
    "kt",
    "kts",
    "scala",
    "groovy",
    "gradle",
    "php",
    "pl",
    "pm",
    "lua",
    "r",
    "dart",
    "zig",
    "nix",
    "ex",
    "exs",
    "erl",
    "hs",
    "ml",
    "clj",
    "sh",
    "bash",
    "zsh",
    "fish",
    "ps1",
    "bat",
    "cmd",
    "sql",
    "graphql",
    "gql",
    "proto",
    "tf",
    "hcl",
    "html",
    "css",
    "scss",
    "sass",
    "less",
    "vue",
    "svelte",
    "astro",
    "mdx",
    "json",
    "jsonc",
    "json5",
    "jsonl",
    "ndjson",
    "yaml",
    "yml",
    "toml",
    "xml",
    "plist",
    "properties",
    "lock",
    "csv",
    "tsv",
    "diff",
    "patch",
    "rst",
    "adoc",
    "tex",
    "txt",
    "log",
    "conf",
    "cfg",
    "ini",
    "env",
    ".gitignore",
    ".gitmodules",
    ".gitattributes",
    "dockerfile",
    "makefile",
    "justfile",
    "procfile",
    "gemfile",
    "rakefile",
    "podfile",
    "brewfile",
    "vagrantfile",
    ".editorconfig",
    ".npmrc",
    ".yarnrc",
    ".nvmrc",
];
const EDITOR_PREFIXES: &[&str] =
    &["license", "licence", "copying", "notice", "authors", "contributors", "readme", "changelog", ".env"];

/// Whether a remote file named `name` is text worth opening in a terminal
/// editor (judged by name: the file isn't local).
pub fn is_editor_file(name: &str) -> bool {
    let name = name.to_lowercase();
    let (_, ext) = split_extension(&name);
    EDITOR_NAMES.iter().any(|n| *n == name || (!ext.is_empty() && *n == ext))
        || EDITOR_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// When to retry a listing that failed at the transport level: SSH
/// targets poll a while for the connection to come up, others get a short
/// fixed budget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    retries_left: u32,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self { retries_left: 15 }
    }
}

impl RetryPolicy {
    /// Seconds to wait before the next attempt, or `None` to give up.
    pub fn next(&mut self, ssh_based: bool) -> Option<u64> {
        let floor = if ssh_based { 5 } else { 10 };
        if self.retries_left <= floor {
            return None;
        }
        self.retries_left -= 1;
        Some(2)
    }
}

/// Where one terminal's explorer browses, independent of the shell's cwd.
/// Attached (`detached == None`) it shows the cwd; browsing elsewhere detaches it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowseState {
    detached: Option<String>,
    back: Vec<String>,
    forward: Vec<String>,
    last_cwd: Option<String>,
}

const HISTORY_LIMIT: usize = 50;

impl BrowseState {
    pub fn root(&self, cwd: &str) -> String {
        self.detached.clone().unwrap_or_else(|| cwd.to_string())
    }

    pub fn is_detached(&self) -> bool {
        self.detached.is_some()
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn browse(&mut self, path: &str, cwd: &str) {
        let current = self.root(cwd);
        if path == current {
            return;
        }
        push(&mut self.back, current);
        self.forward.clear();
        self.detached = Some(path.to_string());
    }

    pub fn go_back(&mut self, cwd: &str) {
        if let Some(target) = self.back.pop() {
            let current = self.root(cwd);
            push(&mut self.forward, current);
            self.detached = Some(target);
        }
    }

    pub fn go_forward(&mut self, cwd: &str) {
        if let Some(target) = self.forward.pop() {
            let current = self.root(cwd);
            push(&mut self.back, current);
            self.detached = Some(target);
        }
    }

    pub fn attach(&mut self, cwd: &str) {
        let Some(current) = self.detached.take() else { return };
        if current != cwd {
            push(&mut self.back, current);
            self.forward.clear();
        }
    }

    /// The per-frame step: with `follow`, a detached explorer re-attaches
    /// once the shell changed directory. Returns whether the root changed.
    pub fn reconcile(&mut self, cwd: &str, follow: bool) -> bool {
        let moved = self.last_cwd.as_deref().is_some_and(|last| last != cwd);
        self.last_cwd = Some(cwd.to_string());
        if self.detached.is_some() && follow && moved {
            self.attach(cwd);
            return true;
        }
        false
    }
}

fn push(stack: &mut Vec<String>, path: String) {
    if stack.last() == Some(&path) {
        return;
    }
    stack.push(path);
    if stack.len() > HISTORY_LIMIT {
        stack.drain(..stack.len() - HISTORY_LIMIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn escapes_like_swift() {
        assert_eq!(shell_escape("/tmp/a"), "/tmp/a");
        assert_eq!(shell_escape("a b"), "'a b'");
        assert_eq!(shell_escape("it's"), "'it'\\''s'");
        assert_eq!(shell_escape("~x"), "'~x'");
        assert_eq!(shell_escape(""), "''");
    }

    #[test]
    fn escapes_paths_keeping_tilde() {
        assert_eq!(shell_esc_path("~"), "~");
        assert_eq!(shell_esc_path("~/"), "~/");
        assert_eq!(shell_esc_path("~/my dir/x"), "~/'my dir'/x");
        assert_eq!(shell_esc_path("/a b"), "'/a b'");
    }

    #[test]
    fn path_helpers() {
        assert_eq!(child_path("/", "a"), "/a");
        assert_eq!(child_path("/a", "b"), "/a/b");
        assert_eq!(parent("/a/b"), "/a");
        assert_eq!(parent("/a"), "/");
        assert_eq!(parent("/a/b/"), "/a");
        assert_eq!(parent("a"), "");
        assert_eq!(last_component("/a/b/"), "b");
        assert_eq!(split_extension("x.tar.gz"), ("x.tar", "gz"));
        assert_eq!(split_extension(".bashrc"), (".bashrc", ""));
        assert_eq!(split_extension("Makefile"), ("Makefile", ""));
    }

    #[test]
    fn resolves_tilde() {
        assert_eq!(resolve_tilde("~", None), None);
        assert_eq!(resolve_tilde("~", Some("/home/u")).as_deref(), Some("/home/u"));
        assert_eq!(resolve_tilde("~/x", Some("/home/u")).as_deref(), Some("/home/u/x"));
        assert_eq!(resolve_tilde("/etc", Some("/home/u")).as_deref(), Some("/etc"));
        assert_eq!(remote_root_path("  "), "~");
    }

    #[test]
    fn display_paths() {
        let home = Some("/home/u");
        assert_eq!(display_path("/srv/app", "/srv/app", home), "app");
        assert_eq!(display_path("/srv/app/src", "/srv/app", home), "./src");
        assert_eq!(display_path("/home/u", "/srv", home), "~");
        assert_eq!(display_path("/home/u/x", "/srv", home), "~/x");
        assert_eq!(display_path("/etc", "/srv", home), "/etc");
    }

    #[test]
    fn cache_and_unique_paths() {
        assert_eq!(cache_path("/tmp/", "me@host:22", "/etc/hosts"), "/tmp/Boo-remote/me_host_22/etc/hosts");
        let taken = ["/d/a.txt", "/d/a 2.txt"];
        assert_eq!(unique_path("/d", "a.txt", |p| taken.contains(&p)), "/d/a 3.txt");
        assert_eq!(unique_path("/d", "b", |p| taken.contains(&p)), "/d/b");
    }

    #[test]
    fn groups_by_parent_in_order() {
        let groups = group_by_parent(&s(&["/a/x", "/b/y", "/a/z", "/top"]));
        assert_eq!(
            groups,
            vec![("/a".to_string(), s(&["x", "z"])), ("/b".to_string(), s(&["y"])), ("/".to_string(), s(&["top"]))]
        );
    }

    #[test]
    fn cleans_names() {
        assert_eq!(clean_name(" a.txt ", false).as_deref(), Some("a.txt"));
        assert_eq!(clean_name("a/b", false), None);
        assert_eq!(clean_name("a//b/", true).as_deref(), Some("a/b"));
        assert_eq!(clean_name("../x", true), None);
        assert_eq!(clean_name("  ", true), None);
    }

    #[test]
    fn parses_listing_sections() {
        let out = "motd noise\n\u{1E}\nsrc/\nb.txt\nA.md\n.git/\n\u{1E}\n\u{15}\n";
        let parsed = parse_listing(out, &s(&["/r", "/locked", "/missing"]));
        let first = parsed[0].as_ref().unwrap();
        let names: Vec<&str> = first.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, [".git", "src", "A.md", "b.txt"]);
        assert_eq!(first[1].path, "/r/src");
        assert!(first[1].is_dir && !first[2].is_dir);
        assert!(first[0].is_hidden());
        assert_eq!(parsed[1], None);
        assert_eq!(parsed[2], None);
    }

    #[test]
    fn parses_empty_folder() {
        let parsed = parse_listing("\u{1E}\n", &s(&["/"]));
        assert_eq!(parsed, vec![Some(vec![])]);
    }

    #[test]
    fn list_script_quotes_each_path() {
        let script = list_script(&s(&["~", "/a b"]));
        assert!(script.starts_with("for d in ~ '/a b'; do"), "{script}");
        assert!(script.ends_with("exit 0"));
    }

    #[test]
    fn operation_results() {
        assert_eq!(failure("ok"), None);
        assert_eq!(failure("\u{1D}FAIL mv: denied\n"), Some(OpError::Failed("mv: denied".into())));
        assert_eq!(failure(&format!("\u{1D}FAILrc noise\n{NAME_TAKEN}\n")), Some(OpError::NameTaken));
        assert_eq!(failure("\u{1D}FAIL"), Some(OpError::Failed("Remote command failed".into())));
        assert_eq!(reported_name("\u{1E}a copy.txt\n").as_deref(), Some("a copy.txt"));
        assert_eq!(reported_name("nothing"), None);
        assert_eq!(parse_home("/home/u\n").as_deref(), Some("/home/u"));
        assert_eq!(parse_home("~\n"), None);
        assert_eq!(parse_names("a\nb c\n"), s(&["a", "b c"]));
    }

    #[test]
    fn operation_scripts() {
        assert_eq!(
            move_script("/a", "/b c"),
            "err=$( { if [ -e '/b c' ] || [ -L '/b c' ]; then echo 'boo:name-taken' >&2; \
             false; else mv -- /a '/b c'; fi ; } 2>&1 >/dev/null ) || printf '\\035FAIL%s' \"$err\"; exit 0"
        );
        let create = create_script("/d", "x/y.txt", false);
        assert!(create.contains("cd /d && if [ -e x/y.txt ]"), "{create}");
        assert!(create.contains("mkdir -p -- \"$(dirname -- x/y.txt)\" && : > x/y.txt"), "{create}");
        let dup = duplicate_script("/d/a b.txt");
        assert!(dup.starts_with("exec 3>&1; err=$("), "{dup}");
        assert!(dup.contains("s='a b' && x=.txt"), "{dup}");
        assert!(dup.contains("cp -R -- 'a b.txt' \"$n\""), "{dup}");
        assert!(delete_script(&s(&["/a", "~/b c"])).contains("rm -rf -- /a ~/'b c'"));
        assert!(existing_names_script(&s(&["x y"]), "/d").contains("for n in 'x y'; do"));
        assert_eq!(download_script("/d", &s(&["-x", "a b"])), "cd /d && exec tar -cf - ./-x './a b'");
        assert_eq!(upload_script("~/up"), "cd ~/up && exec tar -xf -");
    }

    #[test]
    fn editor_files_by_name() {
        assert!(is_editor_file("main.RS"));
        assert!(is_editor_file("Makefile"));
        assert!(is_editor_file("README.md"));
        assert!(is_editor_file(".env.local"));
        assert!(!is_editor_file("photo.png"));
        assert!(!is_editor_file("archive.tar.gz"));
    }

    #[test]
    fn retry_budgets() {
        let mut ssh = RetryPolicy::default();
        assert_eq!((0..20).filter_map(|_| ssh.next(true)).count(), 10);
        let mut container = RetryPolicy::default();
        assert_eq!((0..20).filter_map(|_| container.next(false)).count(), 5);
    }

    #[test]
    fn browse_history() {
        let mut state = BrowseState::default();
        assert!(!state.reconcile("/a", true));
        state.browse("/b", "/a");
        assert_eq!(state.root("/a"), "/b");
        assert!(state.can_go_back());
        state.go_back("/a");
        assert_eq!(state.root("/a"), "/a");
        assert!(state.can_go_forward());
        state.go_forward("/a");
        assert_eq!(state.root("/a"), "/b");
        // The shell moving re-attaches with follow on.
        assert!(state.reconcile("/c", true));
        assert_eq!(state.root("/c"), "/c");
        assert!(!state.is_detached());
        // Without follow the browsed folder stays.
        state.browse("/x", "/c");
        assert!(!state.reconcile("/d", false));
        assert_eq!(state.root("/d"), "/x");
        state.attach("/d");
        assert_eq!(state.root("/d"), "/d");
    }
}
