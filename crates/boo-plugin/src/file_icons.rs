//! File-type icons: every name maps to a [`Family`], and each family has a
//! Lucide icon and a muted tint from the theme. Pure, so the mapping is
//! unit-tested.

use boo_plugin::egui::Color32;
use boo_plugin::style::Icon;
use boo_plugin::{files, Theme};

/// A group of file types that share an icon and a tint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Folder,
    Code,
    /// HTML, CSS, XML, SVG, Vue.
    Markup,
    /// JSON, CSV.
    Data,
    /// TOML, YAML, dotfiles, build files.
    Config,
    /// Markdown, text, PDF, licenses.
    Doc,
    Image,
    /// Audio and video.
    Media,
    Archive,
    Shell,
    Database,
    Diff,
    /// Lock files, keys and certificates.
    Lock,
    Other,
}

const CODE: &[&str] = &[
    "c", "cc", "cpp", "cs", "cxx", "dart", "ex", "exs", "go", "h", "hpp", "hs", "java", "jl", "js", "jsx", "kt", "kts",
    "lua", "m", "mjs", "cjs", "ml", "mm", "php", "pl", "py", "r", "rb", "rs", "scala", "swift", "ts", "tsx", "zig",
    "wasm", "wat", "nim", "clj", "erl", "elm", "fs", "gd", "glsl", "wgsl", "metal",
];
const MARKUP: &[&str] =
    &["html", "htm", "xml", "svg", "vue", "svelte", "astro", "css", "scss", "sass", "less", "xhtml"];
const DATA: &[&str] = &["json", "jsonc", "json5", "jsonl", "ndjson", "csv", "tsv", "parquet", "xlsx", "xls"];
const CONFIG: &[&str] = &["toml", "yaml", "yml", "ini", "conf", "cfg", "plist", "env", "properties", "editorconfig"];
const DOC: &[&str] = &["md", "markdown", "mdx", "txt", "rst", "adoc", "org", "pdf", "rtf", "doc", "docx", "tex"];
const MEDIA: &[&str] = &["mp4", "mov", "mkv", "webm", "avi", "m4v", "mp3", "wav", "flac", "ogg", "m4a", "aac", "opus"];
const ARCHIVE: &[&str] = &["zip", "tar", "gz", "tgz", "bz2", "xz", "zst", "7z", "rar", "dmg", "iso", "jar", "whl"];
const SHELL: &[&str] = &["sh", "bash", "zsh", "fish", "ps1", "bat", "cmd", "nu"];
const DATABASE: &[&str] = &["sqlite", "sqlite3", "db", "sql"];
const DIFF: &[&str] = &["diff", "patch"];
const LOCK: &[&str] = &["lock", "pem", "key", "crt", "cer", "p12", "pfx", "gpg", "asc"];
/// Whole names that say more than their extension.
const NAMED: &[(&str, Family)] = &[
    ("package-lock.json", Family::Lock),
    ("pnpm-lock.yaml", Family::Lock),
    ("Dockerfile", Family::Config),
    ("Makefile", Family::Config),
    ("CMakeLists.txt", Family::Config),
    ("Justfile", Family::Config),
    ("justfile", Family::Config),
    ("Procfile", Family::Config),
    ("LICENSE", Family::Doc),
    ("README", Family::Doc),
    ("CHANGELOG", Family::Doc),
];

/// The family of a file or folder called `name`.
pub fn family(name: &str, is_dir: bool) -> Family {
    if is_dir {
        return Family::Folder;
    }
    if let Some((_, family)) = NAMED.iter().find(|(n, _)| *n == name) {
        return *family;
    }
    if name.starts_with(".env") || (name.starts_with('.') && files::extension(name).is_empty()) {
        return Family::Config;
    }
    if files::is_image(name) {
        return Family::Image;
    }
    let ext = files::extension(name);
    let ext = ext.as_str();
    let table: &[(&[&str], Family)] = &[
        (CODE, Family::Code),
        (MARKUP, Family::Markup),
        (DATA, Family::Data),
        (CONFIG, Family::Config),
        (DOC, Family::Doc),
        (MEDIA, Family::Media),
        (ARCHIVE, Family::Archive),
        (SHELL, Family::Shell),
        (DATABASE, Family::Database),
        (DIFF, Family::Diff),
        (LOCK, Family::Lock),
    ];
    table.iter().find(|(exts, _)| exts.contains(&ext)).map_or(Family::Other, |(_, family)| *family)
}

/// The icon for a row of `family`; `open` picks the open folder.
pub fn icon(family: Family, open: bool) -> Icon {
    match family {
        Family::Folder if open => Icon::FolderOpen,
        Family::Folder => Icon::Folder,
        Family::Code => Icon::FileCode,
        Family::Markup => Icon::CodeXml,
        Family::Data => Icon::Braces,
        Family::Config => Icon::Settings,
        Family::Doc => Icon::FileText,
        Family::Image => Icon::FileImage,
        Family::Media => Icon::Film,
        Family::Archive => Icon::Archive,
        Family::Shell => Icon::Terminal,
        Family::Database => Icon::Database,
        Family::Diff => Icon::FileDiff,
        Family::Lock => Icon::Lock,
        Family::Other => Icon::File,
    }
}

/// How far a family's tint leans from the secondary text color to its hue:
/// enough to tell families apart, quiet enough to leave the names in front.
const TINT: f32 = 0.55;

/// The muted color `family`'s icon is drawn in.
pub fn tint(family: Family, theme: &Theme) -> Color32 {
    let hue = match family {
        Family::Folder => theme.blue,
        Family::Code => theme.accent,
        Family::Markup => theme.red,
        Family::Data | Family::Config => theme.yellow,
        Family::Image | Family::Media => theme.green,
        Family::Archive => theme.red,
        Family::Shell => theme.green,
        Family::Database | Family::Diff => theme.blue,
        Family::Doc | Family::Lock | Family::Other => return theme.text_secondary,
    };
    theme.text_secondary.lerp_to_gamma(hue, TINT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_by_name_and_extension() {
        assert_eq!(family("src", true), Family::Folder);
        assert_eq!(family("main.rs", false), Family::Code);
        assert_eq!(family("App.TSX", false), Family::Code);
        assert_eq!(family("index.html", false), Family::Markup);
        assert_eq!(family("data.json", false), Family::Data);
        assert_eq!(family("Cargo.toml", false), Family::Config);
        assert_eq!(family("Cargo.lock", false), Family::Lock);
        assert_eq!(family("package-lock.json", false), Family::Lock);
        assert_eq!(family("Dockerfile", false), Family::Config);
        assert_eq!(family(".gitignore", false), Family::Config);
        assert_eq!(family(".env.local", false), Family::Config);
        assert_eq!(family("README.md", false), Family::Doc);
        assert_eq!(family("LICENSE", false), Family::Doc);
        assert_eq!(family("logo.png", false), Family::Image);
        assert_eq!(family("clip.mov", false), Family::Media);
        assert_eq!(family("dist.tar.gz", false), Family::Archive);
        assert_eq!(family("build.sh", false), Family::Shell);
        assert_eq!(family("app.sqlite", false), Family::Database);
        assert_eq!(family("fix.patch", false), Family::Diff);
        assert_eq!(family("notes", false), Family::Other);
    }

    #[test]
    fn folders_open_and_every_family_has_an_icon() {
        assert_eq!(icon(Family::Folder, false), Icon::Folder);
        assert_eq!(icon(Family::Folder, true), Icon::FolderOpen);
        assert_eq!(icon(Family::Other, false), Icon::File);
        assert_eq!(icon(Family::Code, true), Icon::FileCode);
    }

    #[test]
    fn tints_come_from_the_theme_and_stay_muted() {
        let theme = Theme::default();
        assert_eq!(tint(Family::Other, &theme), theme.text_secondary);
        let folder = tint(Family::Folder, &theme);
        assert_ne!(folder, theme.blue);
        assert_ne!(folder, theme.text_secondary);
    }
}
