//! Syntax highlighting with tree-sitter: grammars picked by file extension,
//! capture names folded into a few colour roles. No egui.

use std::ops::Range;
use std::sync::OnceLock;

use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

/// The colour role of a highlighted span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Comment,
    String,
    Escape,
    Number,
    Constant,
    Keyword,
    Function,
    Type,
    Property,
    Attribute,
    Tag,
    Operator,
    Punctuation,
    Heading,
    Link,
    Raw,
}

/// A highlighted byte range of the text it was computed for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lang {
    Rust,
    JavaScript,
    TypeScript,
    Tsx,
    Python,
    Json,
    Toml,
    Markdown,
    MarkdownInline,
    Bash,
    Go,
    Css,
    Html,
    Yaml,
}

const LANG_COUNT: usize = 14;

/// A language the editor can highlight.
#[derive(Debug, PartialEq, Eq)]
pub struct Language {
    pub name: &'static str,
    lang: Lang,
    extensions: &'static [&'static str],
    /// Whole file names (no extension) that belong to it.
    files: &'static [&'static str],
    /// What starts a line comment; empty when the language has none.
    pub comment: &'static str,
}

static LANGUAGES: &[Language] = &[
    Language { name: "Rust", lang: Lang::Rust, extensions: &["rs"], files: &[], comment: "//" },
    Language {
        name: "JavaScript",
        lang: Lang::JavaScript,
        extensions: &["js", "mjs", "cjs", "jsx"],
        files: &[],
        comment: "//",
    },
    Language {
        name: "TypeScript",
        lang: Lang::TypeScript,
        extensions: &["ts", "mts", "cts"],
        files: &[],
        comment: "//",
    },
    Language { name: "TSX", lang: Lang::Tsx, extensions: &["tsx"], files: &[], comment: "//" },
    Language { name: "Python", lang: Lang::Python, extensions: &["py", "pyi", "pyw"], files: &[], comment: "#" },
    Language {
        name: "JSON",
        lang: Lang::Json,
        extensions: &["json", "jsonc", "webmanifest"],
        files: &[],
        comment: "//",
    },
    Language { name: "TOML", lang: Lang::Toml, extensions: &["toml"], files: &["Cargo.lock"], comment: "#" },
    Language {
        name: "Markdown",
        lang: Lang::Markdown,
        extensions: &["md", "markdown", "mdx"],
        files: &[],
        comment: "",
    },
    Language {
        name: "Shell",
        lang: Lang::Bash,
        extensions: &["sh", "bash", "zsh"],
        files: &[".bashrc", ".zshrc", ".bash_profile", ".zprofile", ".profile"],
        comment: "#",
    },
    Language { name: "Go", lang: Lang::Go, extensions: &["go"], files: &[], comment: "//" },
    Language { name: "CSS", lang: Lang::Css, extensions: &["css"], files: &[], comment: "" },
    Language { name: "HTML", lang: Lang::Html, extensions: &["html", "htm"], files: &[], comment: "" },
    Language { name: "YAML", lang: Lang::Yaml, extensions: &["yml", "yaml"], files: &[], comment: "#" },
];

/// The language of the file at `path`, by extension or file name.
pub fn language_for(path: &str) -> Option<&'static Language> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    LANGUAGES
        .iter()
        .find(|l| l.files.contains(&name) || extension.as_deref().is_some_and(|e| l.extensions.contains(&e)))
}

/// The language a Markdown fence names, such as `rust`, `sh` or `ts`: its
/// name, one of its extensions or a common alias.
pub fn language_named(name: &str) -> Option<&'static Language> {
    let name = name.trim().to_ascii_lowercase();
    let extension = match name.as_str() {
        "rust" => "rs",
        "javascript" | "node" => "js",
        "typescript" => "ts",
        "python" | "python3" => "py",
        "shell" | "console" | "shellsession" | "fish" => "sh",
        "golang" => "go",
        other => other,
    };
    LANGUAGES.iter().find(|l| l.name.eq_ignore_ascii_case(&name) || l.extensions.contains(&extension))
}

/// Capture names the grammars'' queries are matched against. A capture such as
/// `keyword.control` takes the longest name here that is a dotted prefix of it.
const NAMES: &[&str] = &[
    "attribute",
    "boolean",
    "comment",
    "constant",
    "constant.builtin",
    "constructor",
    "embedded",
    "escape",
    "function",
    "function.builtin",
    "function.macro",
    "function.method",
    "keyword",
    "label",
    "markup.bold",
    "markup.heading",
    "markup.italic",
    "markup.link",
    "markup.link.url",
    "markup.list",
    "markup.quote",
    "markup.raw",
    "module",
    "number",
    "operator",
    "property",
    "punctuation",
    "punctuation.bracket",
    "punctuation.delimiter",
    "punctuation.special",
    "string",
    "string.escape",
    "string.regexp",
    "string.special",
    "tag",
    "text.emphasis",
    "text.literal",
    "text.reference",
    "text.strong",
    "text.title",
    "text.uri",
    "type",
    "type.builtin",
    "variable",
    "variable.builtin",
    "variable.parameter",
];

/// The colour role of a capture name from [`NAMES`].
fn kind_of(name: &str) -> Kind {
    match name {
        "comment" => Kind::Comment,
        "string.escape" | "escape" => Kind::Escape,
        "string" | "string.regexp" | "string.special" => Kind::String,
        "number" => Kind::Number,
        "boolean" | "constant" | "constant.builtin" | "variable.builtin" => Kind::Constant,
        "keyword" | "label" => Kind::Keyword,
        "function" | "function.builtin" | "function.macro" | "function.method" | "constructor" => Kind::Function,
        "type" | "type.builtin" | "module" => Kind::Type,
        "property" | "variable.parameter" => Kind::Property,
        "attribute" => Kind::Attribute,
        "tag" => Kind::Tag,
        "operator" => Kind::Operator,
        "punctuation"
        | "punctuation.bracket"
        | "punctuation.delimiter"
        | "punctuation.special"
        | "markup.list"
        | "markup.quote" => Kind::Punctuation,
        "markup.heading" | "text.title" | "markup.bold" | "text.strong" | "markup.italic" | "text.emphasis" => {
            Kind::Heading
        }
        "markup.link" | "markup.link.url" | "text.uri" | "text.reference" => Kind::Link,
        "markup.raw" | "text.literal" => Kind::Raw,
        _ => Kind::Plain,
    }
}

fn build(lang: Lang) -> Option<HighlightConfiguration> {
    use tree_sitter_md as md;
    let language: tree_sitter::Language;
    let name: &str;
    let highlights: String;
    let injections: &str;
    match lang {
        Lang::Rust => {
            language = tree_sitter_rust::LANGUAGE.into();
            name = "rust";
            highlights = tree_sitter_rust::HIGHLIGHTS_QUERY.into();
            injections = "";
        }
        Lang::JavaScript => {
            language = tree_sitter_javascript::LANGUAGE.into();
            name = "javascript";
            highlights =
                format!("{}\n{}", tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_javascript::JSX_HIGHLIGHT_QUERY);
            injections = "";
        }
        Lang::TypeScript | Lang::Tsx => {
            // The TypeScript query only adds to the JavaScript one.
            language = if lang == Lang::Tsx {
                tree_sitter_typescript::LANGUAGE_TSX.into()
            } else {
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
            };
            name = if lang == Lang::Tsx { "tsx" } else { "typescript" };
            highlights =
                format!("{}\n{}", tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_typescript::HIGHLIGHTS_QUERY);
            injections = "";
        }
        Lang::Python => {
            language = tree_sitter_python::LANGUAGE.into();
            name = "python";
            highlights = tree_sitter_python::HIGHLIGHTS_QUERY.into();
            injections = "";
        }
        Lang::Json => {
            language = tree_sitter_json::LANGUAGE.into();
            name = "json";
            highlights = tree_sitter_json::HIGHLIGHTS_QUERY.into();
            injections = "";
        }
        Lang::Toml => {
            language = tree_sitter_toml_ng::LANGUAGE.into();
            name = "toml";
            highlights = tree_sitter_toml_ng::HIGHLIGHTS_QUERY.into();
            injections = "";
        }
        Lang::Markdown => {
            language = md::LANGUAGE.into();
            name = "markdown";
            highlights = md::HIGHLIGHT_QUERY_BLOCK.into();
            injections = md::INJECTION_QUERY_BLOCK;
        }
        Lang::MarkdownInline => {
            language = md::INLINE_LANGUAGE.into();
            name = "markdown_inline";
            highlights = md::HIGHLIGHT_QUERY_INLINE.into();
            injections = md::INJECTION_QUERY_INLINE;
        }
        Lang::Bash => {
            language = tree_sitter_bash::LANGUAGE.into();
            name = "bash";
            highlights = tree_sitter_bash::HIGHLIGHT_QUERY.into();
            injections = "";
        }
        Lang::Go => {
            language = tree_sitter_go::LANGUAGE.into();
            name = "go";
            highlights = tree_sitter_go::HIGHLIGHTS_QUERY.into();
            injections = "";
        }
        Lang::Css => {
            language = tree_sitter_css::LANGUAGE.into();
            name = "css";
            highlights = tree_sitter_css::HIGHLIGHTS_QUERY.into();
            injections = "";
        }
        Lang::Html => {
            language = tree_sitter_html::LANGUAGE.into();
            name = "html";
            highlights = tree_sitter_html::HIGHLIGHTS_QUERY.into();
            injections = tree_sitter_html::INJECTIONS_QUERY;
        }
        Lang::Yaml => {
            language = tree_sitter_yaml::LANGUAGE.into();
            name = "yaml";
            highlights = tree_sitter_yaml::HIGHLIGHTS_QUERY.into();
            injections = "";
        }
    }
    let mut config = HighlightConfiguration::new(language, name, &highlights, injections, "").ok()?;
    config.configure(NAMES);
    Some(config)
}

/// The compiled queries of `lang`, built on first use.
fn config(lang: Lang) -> Option<&'static HighlightConfiguration> {
    static CONFIGS: [OnceLock<Option<HighlightConfiguration>>; LANG_COUNT] = [const { OnceLock::new() }; LANG_COUNT];
    CONFIGS[lang as usize].get_or_init(|| build(lang)).as_ref()
}

/// The language an injection (a fenced code block, a `<script>`) names.
fn injected(name: &str) -> Option<&'static HighlightConfiguration> {
    let lang = match name.to_ascii_lowercase().as_str() {
        "rust" | "rs" => Lang::Rust,
        "javascript" | "js" | "jsx" => Lang::JavaScript,
        "typescript" | "ts" => Lang::TypeScript,
        "tsx" => Lang::Tsx,
        "python" | "py" => Lang::Python,
        "json" => Lang::Json,
        "toml" => Lang::Toml,
        "markdown_inline" => Lang::MarkdownInline,
        "markdown" | "md" => Lang::Markdown,
        "bash" | "sh" | "shell" | "zsh" => Lang::Bash,
        "go" => Lang::Go,
        "css" => Lang::Css,
        "html" => Lang::Html,
        "yaml" | "yml" => Lang::Yaml,
        _ => return None,
    };
    config(lang)
}

/// Highlights `text`: ordered, non-overlapping byte ranges; plain stretches
/// have no span. A grammar that fails to load gives no spans.
pub fn highlight(language: &Language, text: &str) -> Vec<Span> {
    let Some(config) = config(language.lang) else { return Vec::new() };
    let mut highlighter = Highlighter::new();
    // A closure, not `injected` itself: the fn item would tie the callback to
    // `text`'s lifetime.
    #[allow(clippy::redundant_closure)]
    let Ok(events) = highlighter.highlight(config, text.as_bytes(), None, None, |name| injected(name)) else {
        return Vec::new();
    };
    let mut spans: Vec<Span> = Vec::new();
    let mut stack: Vec<Kind> = Vec::new();
    for event in events {
        match event {
            Ok(HighlightEvent::HighlightStart(h)) => stack.push(kind_of(NAMES.get(h.0).copied().unwrap_or(""))),
            Ok(HighlightEvent::HighlightEnd) => {
                stack.pop();
            }
            Ok(HighlightEvent::Source { start, end }) => {
                let Some(&kind) = stack.last() else { continue };
                if start >= end || kind == Kind::Plain {
                    continue;
                }
                match spans.last_mut() {
                    Some(last) if last.kind == kind && last.range.end == start => last.range.end = end,
                    _ => spans.push(Span { range: start..end, kind }),
                }
            }
            Err(_) => break,
        }
    }
    spans
}

/// The spans that overlap `range`.
pub fn spans_in(spans: &[Span], range: Range<usize>) -> &[Span] {
    let first = spans.partition_point(|s| s.range.end <= range.start);
    let last = spans.partition_point(|s| s.range.start < range.end);
    &spans[first..last.max(first)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(path: &str, text: &str) -> Vec<(String, Kind)> {
        let language = language_for(path).unwrap_or_else(|| panic!("no language for {path}"));
        highlight(language, text).into_iter().map(|s| (text[s.range].to_string(), s.kind)).collect()
    }

    fn has(found: &[(String, Kind)], text: &str, kind: Kind) -> bool {
        found.iter().any(|(t, k)| t.contains(text) && *k == kind)
    }

    #[test]
    fn picks_languages_by_extension_and_name() {
        assert_eq!(language_for("/a/b/main.rs").map(|l| l.name), Some("Rust"));
        assert_eq!(language_for("X.TSX").map(|l| l.name), Some("TSX"));
        assert_eq!(language_for("app.ts").map(|l| l.name), Some("TypeScript"));
        assert_eq!(language_for("/home/u/.zshrc").map(|l| l.name), Some("Shell"));
        assert_eq!(language_for("Cargo.lock").map(|l| l.name), Some("TOML"));
        assert!(language_for("notes.txt").is_none());
        assert!(language_for("Makefile").is_none());
    }

    #[test]
    fn every_grammar_loads_and_colours_something() {
        let samples: &[(&str, &str)] = &[
            ("a.rs", "fn main() { let s = \"x\"; } // hi"),
            ("a.js", "const f = (a) => { return 'x'; }; // hi"),
            ("a.ts", "interface A { b: string }\nconst x: number = 1;"),
            ("a.tsx", "const a = <div className=\"x\">hi</div>;"),
            ("a.py", "def f(x):\n    return 'a'  # hi\n"),
            ("a.json", "{\"a\": [1, true, null]}"),
            ("a.toml", "[package]\nname = \"x\"\nn = 3\n"),
            ("a.md", "# Title\n\nsome *text* and `code`\n"),
            ("a.sh", "if [ -f x ]; then echo \"hi\"; fi # c"),
            ("a.go", "package main\nfunc main() { x := \"a\" }"),
            ("a.css", "a { color: red; } /* c */"),
            ("a.html", "<div class=\"a\">hi</div>"),
            ("a.yaml", "a: b\nc: [1, 2]\n# c\n"),
        ];
        for (path, text) in samples {
            let found = kinds(path, text);
            assert!(!found.is_empty(), "{path} produced no spans");
        }
    }

    #[test]
    fn rust_spans_map_to_roles() {
        let found = kinds("a.rs", "fn main() { let s = \"x\"; } // hi");
        assert!(has(&found, "fn", Kind::Keyword), "{found:?}");
        assert!(has(&found, "\"x\"", Kind::String), "{found:?}");
        assert!(has(&found, "// hi", Kind::Comment), "{found:?}");
        assert!(has(&found, "main", Kind::Function), "{found:?}");
    }

    #[test]
    fn spans_are_ordered_and_disjoint() {
        let text = "fn a() {}\n// c\nstruct S { x: u8 }\n";
        let spans = highlight(language_for("a.rs").unwrap(), text);
        assert!(spans.windows(2).all(|w| w[0].range.end <= w[1].range.start));
        assert!(spans.iter().all(|s| s.range.end <= text.len()));
    }

    #[test]
    fn typescript_adds_types_to_javascript() {
        let found = kinds("a.ts", "const x: string = 'a';");
        assert!(has(&found, "const", Kind::Keyword), "{found:?}");
        assert!(has(&found, "'a'", Kind::String), "{found:?}");
        assert!(has(&found, "string", Kind::Type), "{found:?}");
    }

    #[test]
    fn markdown_fences_inject_their_language() {
        let found = kinds("a.md", "```rust\nfn main() {}\n```\n");
        assert!(has(&found, "fn", Kind::Keyword), "{found:?}");
    }

    #[test]
    fn range_lookup_returns_overlapping_spans() {
        let spans = vec![
            Span { range: 0..2, kind: Kind::Keyword },
            Span { range: 5..8, kind: Kind::String },
            Span { range: 10..12, kind: Kind::Comment },
        ];
        assert_eq!(spans_in(&spans, 2..5).len(), 0);
        assert_eq!(spans_in(&spans, 1..6).len(), 2);
        assert_eq!(spans_in(&spans, 11..20).len(), 1);
        assert!(spans_in(&spans, 20..30).is_empty());
    }
}
