//! Which way a file opens, from the plugin's open settings (Swift's
//! `LocalFileTreePlugin.openFile`). Pure: the caller carries out the action.

use boo_plugin::files;
use boo_plugin::ContentType;

/// The built-in "opens in the editor" patterns, kept identical to Swift's
/// `builtInEditorFilePatterns`.
pub const BUILT_IN_EDITOR_PATTERNS: &str = "swift,m,mm,h,hh,hpp,c,cc,cpp,cxx,cs,*.{js,ts,jsx,tsx,mjs,cjs,mts,cts},py,rb,go,rs,java,kt,kts,scala,groovy,gradle,php,pl,pm,lua,r,dart,zig,nix,ex,exs,erl,hs,ml,clj,sh,bash,zsh,fish,ps1,bat,cmd,sql,graphql,gql,proto,tf,hcl,html,css,scss,sass,less,vue,svelte,astro,mdx,json,jsonc,json5,jsonl,ndjson,yaml,yml,toml,xml,plist,properties,lock,csv,tsv,diff,patch,rst,adoc,tex,txt,log,conf,cfg,ini,env,.gitignore,.gitmodules,.gitattributes,dockerfile,makefile,justfile,procfile,gemfile,rakefile,podfile,brewfile,vagrantfile,license*,licence*,copying*,notice*,authors*,contributors*,readme*,changelog*,.editorconfig,.npmrc,.yarnrc,.nvmrc,.env*";

/// Extensions that are never worth sniffing for text.
const BINARY_EXTENSIONS: &[&str] = &[
    "zip", "gz", "tgz", "bz2", "xz", "7z", "rar", "tar", "dmg", "iso", "pkg", "exe", "dll", "so", "dylib", "a", "o",
    "class", "jar", "wasm", "bin", "dat", "db", "sqlite", "mp3", "wav", "flac", "aac", "ogg", "m4a", "avi", "mkv",
    "ttf", "otf", "woff", "woff2", "psd", "sketch", "fig", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "key",
    "numbers", "pages", "app",
];

/// The user's comma-separated pattern list, compiled. A pattern with `*` or
/// a `{a,b}` group is a glob over the whole lowercased file name; any other
/// pattern matches the lowercased name or the extension.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditorPatterns {
    exact: Vec<String>,
    globs: Vec<String>,
}

impl EditorPatterns {
    pub fn parse(list: &str) -> Self {
        let mut out = Self::default();
        out.add(list);
        out
    }

    /// The built-in list plus the user's, unless the user's is the built-in.
    pub fn with_user(user: &str) -> Self {
        let mut out = Self::parse(BUILT_IN_EDITOR_PATTERNS);
        if user.trim() != BUILT_IN_EDITOR_PATTERNS {
            out.add(user);
        }
        out
    }

    fn add(&mut self, list: &str) {
        for pattern in split_top_level(list) {
            let pattern = pattern.trim().to_lowercase();
            if pattern.is_empty() {
                continue;
            }
            if pattern.contains('*') || pattern.contains('{') {
                self.globs.extend(expand_braces(&pattern));
            } else {
                self.exact.push(pattern);
            }
        }
    }

    /// Whether the file named `name` (no folder) opens in an editor.
    pub fn matches(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        let ext = files::extension(&name);
        if self.exact.iter().any(|p| *p == name || (!ext.is_empty() && *p == ext)) {
            return true;
        }
        self.globs.iter().any(|g| glob_match(g, &name))
    }
}

/// `list` split on commas outside `{}` groups.
fn split_top_level(list: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, c) in list.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth = (depth - 1).max(0),
            ',' if depth == 0 => {
                out.push(&list[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&list[start..]);
    out
}

/// `*.{js,ts}` as `*.js`, `*.ts`. Expands the first group only.
fn expand_braces(pattern: &str) -> Vec<String> {
    let (Some(open), Some(close)) = (pattern.find('{'), pattern.find('}')) else {
        return vec![pattern.to_string()];
    };
    if close < open {
        return vec![pattern.to_string()];
    }
    let (head, tail) = (&pattern[..open], &pattern[close + 1..]);
    pattern[open + 1..close].split(',').map(|alt| format!("{head}{}{tail}", alt.trim())).collect()
}

/// Whether `text` matches `glob`, where `*` is any run of characters.
fn glob_match(glob: &str, text: &str) -> bool {
    let parts: Vec<&str> = glob.split('*').collect();
    if parts.len() == 1 {
        return glob == text;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !text.starts_with(first) || !text[first.len()..].ends_with(last) {
        return false;
    }
    let mut rest = &text[first.len()..text.len() - last.len()];
    for part in &parts[1..parts.len() - 1] {
        match rest.find(part) {
            Some(i) => rest = &rest[i + part.len()..],
            None => return false,
        }
    }
    true
}

/// Whether a file with extension `ext` could be text worth sniffing.
pub fn may_be_text(ext: &str) -> bool {
    !BINARY_EXTENSIONS.contains(&ext)
}

/// The open settings, read once per open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenSettings {
    pub html_in_browser: bool,
    pub pdf_in_browser: bool,
    /// `imageViewer`, `kitty`, `external` (`multiContent`: legacy viewer).
    pub image_mode: String,
    /// `editor`, `terminalEditor`, `external` (`multiContent`: legacy editor).
    pub text_mode: String,
    /// `preview`, `builtInEditor`, `editor` (terminal editor), `external`.
    pub markdown_mode: String,
    pub patterns: EditorPatterns,
}

impl Default for OpenSettings {
    fn default() -> Self {
        Self {
            html_in_browser: false,
            pdf_in_browser: true,
            image_mode: "imageViewer".into(),
            text_mode: "editor".into(),
            markdown_mode: "preview".into(),
            patterns: EditorPatterns::parse(BUILT_IN_EDITOR_PATTERNS),
        }
    }
}

/// What opening a file does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenAction {
    /// A Boo tab of this kind on the file path.
    Tab(ContentType),
    /// A browser tab on this `file://` URL.
    Browser(String),
    /// The system's default app.
    External,
    /// `$EDITOR` (or the configured command) in a terminal tab.
    TerminalEditor,
    /// Shown inline in the terminal with the kitty graphics protocol.
    Kitty,
}

/// How `path` opens. `is_text` sniffs the file and is only called for
/// files no rule claims by name.
pub fn decide(path: &str, settings: &OpenSettings, is_text: impl FnOnce() -> bool) -> OpenAction {
    let ext = files::extension(path);
    let name = path.rsplit('/').next().unwrap_or(path);
    if files::PDF_EXTENSIONS.contains(&ext.as_str()) {
        return if settings.pdf_in_browser { OpenAction::Tab(ContentType::PdfViewer) } else { OpenAction::External };
    }
    if files::is_html(path) && settings.html_in_browser {
        return OpenAction::Browser(file_url(path));
    }
    if files::is_image(path) {
        return match settings.image_mode.as_str() {
            "kitty" => OpenAction::Kitty,
            "external" => OpenAction::External,
            _ => OpenAction::Tab(ContentType::ImageViewer),
        };
    }
    if files::is_markdown(path) {
        return match settings.markdown_mode.as_str() {
            "builtInEditor" | "multiContent" => OpenAction::Tab(ContentType::Editor),
            "editor" => OpenAction::TerminalEditor,
            "external" => OpenAction::External,
            _ => OpenAction::Tab(ContentType::MarkdownPreview),
        };
    }
    if let Some(kind @ (ContentType::VideoPlayer | ContentType::CastPlayer)) = files::content_type_for(path) {
        return OpenAction::Tab(kind);
    }
    if settings.patterns.matches(name) || (may_be_text(&ext) && is_text()) {
        return match settings.text_mode.as_str() {
            "terminalEditor" => OpenAction::TerminalEditor,
            "external" => OpenAction::External,
            _ => OpenAction::Tab(ContentType::Editor),
        };
    }
    OpenAction::External
}

/// `path` as a `file://` URL, percent-encoding everything but unreserved
/// characters and `/`.
pub fn file_url(path: &str) -> String {
    let mut out = String::from("file://");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(f: impl FnOnce(&mut OpenSettings)) -> OpenSettings {
        let mut s = OpenSettings::default();
        f(&mut s);
        s
    }

    #[test]
    fn patterns_match_names_extensions_and_globs() {
        let p = EditorPatterns::parse(BUILT_IN_EDITOR_PATTERNS);
        assert!(p.matches("main.rs"));
        assert!(p.matches("App.TSX"));
        assert!(p.matches("Makefile"));
        assert!(p.matches(".gitignore"));
        assert!(p.matches("LICENSE-MIT"));
        assert!(p.matches(".env.local"));
        assert!(!p.matches("photo.png"));
        assert!(!p.matches("archive.zip"));
        let user = EditorPatterns::with_user("foo,*.{abc,def}");
        assert!(user.matches("x.foo") && user.matches("y.def") && user.matches("z.rs"));
        assert_eq!(EditorPatterns::with_user(BUILT_IN_EDITOR_PATTERNS), p);
    }

    #[test]
    fn globs() {
        assert!(glob_match("*.js", "a.js"));
        assert!(!glob_match("*.js", "a.jsx"));
        assert!(glob_match("license*", "license"));
        assert!(glob_match("a*b*c", "axxbyyc"));
        assert!(!glob_match("a*b*c", "acb"));
        assert_eq!(split_top_level("a,*.{b,c},d"), ["a", "*.{b,c}", "d"]);
    }

    #[test]
    fn default_policy() {
        let s = OpenSettings::default();
        let never = || panic!("no sniff expected");
        assert_eq!(decide("/a/x.pdf", &s, never), OpenAction::Tab(ContentType::PdfViewer));
        assert_eq!(decide("/a/x.html", &s, never), OpenAction::Tab(ContentType::Editor));
        assert_eq!(decide("/a/x.png", &s, never), OpenAction::Tab(ContentType::ImageViewer));
        assert_eq!(decide("/a/x.md", &s, never), OpenAction::Tab(ContentType::MarkdownPreview));
        assert_eq!(decide("/a/x.mp4", &s, never), OpenAction::Tab(ContentType::VideoPlayer));
        assert_eq!(decide("/a/x.rs", &s, never), OpenAction::Tab(ContentType::Editor));
        assert_eq!(decide("/a/x.zip", &s, never), OpenAction::External);
        assert_eq!(decide("/a/x.weird", &s, || true), OpenAction::Tab(ContentType::Editor));
        assert_eq!(decide("/a/x.weird", &s, || false), OpenAction::External);
    }

    #[test]
    fn settings_change_the_policy() {
        let s = with(|s| s.pdf_in_browser = false);
        assert_eq!(decide("/a/x.pdf", &s, || false), OpenAction::External);
        let s = with(|s| s.html_in_browser = true);
        assert_eq!(decide("/a b/x.html", &s, || false), OpenAction::Browser("file:///a%20b/x.html".into()));
        assert_eq!(decide("/x.png", &with(|s| s.image_mode = "kitty".into()), || false), OpenAction::Kitty);
        assert_eq!(decide("/x.png", &with(|s| s.image_mode = "external".into()), || false), OpenAction::External);
        assert_eq!(
            decide("/x.png", &with(|s| s.image_mode = "multiContent".into()), || false),
            OpenAction::Tab(ContentType::ImageViewer)
        );
        let s = with(|s| s.text_mode = "terminalEditor".into());
        assert_eq!(decide("/x.rs", &s, || false), OpenAction::TerminalEditor);
        assert_eq!(decide("/x.rs", &with(|s| s.text_mode = "external".into()), || false), OpenAction::External);
        assert_eq!(
            decide("/x.md", &with(|s| s.markdown_mode = "multiContent".into()), || false),
            OpenAction::Tab(ContentType::Editor)
        );
        assert_eq!(decide("/x.md", &with(|s| s.markdown_mode = "editor".into()), || false), OpenAction::TerminalEditor);
        assert_eq!(decide("/x.md", &with(|s| s.markdown_mode = "external".into()), || false), OpenAction::External);
    }
}
