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
    /// Macros, preprocessor directives and their names.
    Macro,
    Type,
    /// Built-in types and functions, and `self` / `this`.
    Builtin,
    Property,
    Parameter,
    Label,
    Attribute,
    Tag,
    Operator,
    Punctuation,
    Heading,
    Link,
    Raw,
    /// A bracket outside strings and comments, by nesting depth modulo
    /// [`BRACKET_DEPTHS`].
    Bracket(u8),
}

/// How many bracket colours repeat with nesting depth.
pub const BRACKET_DEPTHS: u8 = 3;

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
    C,
    Cpp,
    Java,
    Ruby,
    Lua,
    Php,
    Swift,
    Kotlin,
    Sql,
    Dockerfile,
}

const LANG_COUNT: usize = 24;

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
    Language { name: "C", lang: Lang::C, extensions: &["c", "h"], files: &[], comment: "//" },
    Language {
        name: "C++",
        lang: Lang::Cpp,
        extensions: &["cpp", "cc", "cxx", "c++", "hpp", "hh", "hxx", "h++", "ipp", "inl"],
        files: &[],
        comment: "//",
    },
    Language { name: "Java", lang: Lang::Java, extensions: &["java"], files: &[], comment: "//" },
    Language {
        name: "Ruby",
        lang: Lang::Ruby,
        extensions: &["rb", "rake", "gemspec", "ru"],
        files: &["Gemfile", "Rakefile", "Podfile", "Brewfile"],
        comment: "#",
    },
    Language { name: "Lua", lang: Lang::Lua, extensions: &["lua"], files: &[], comment: "--" },
    Language { name: "PHP", lang: Lang::Php, extensions: &["php", "phtml"], files: &[], comment: "//" },
    Language { name: "Swift", lang: Lang::Swift, extensions: &["swift"], files: &[], comment: "//" },
    Language { name: "Kotlin", lang: Lang::Kotlin, extensions: &["kt", "kts"], files: &[], comment: "//" },
    Language { name: "SQL", lang: Lang::Sql, extensions: &["sql"], files: &[], comment: "--" },
    Language {
        name: "Dockerfile",
        lang: Lang::Dockerfile,
        extensions: &["dockerfile", "containerfile"],
        files: &["Dockerfile", "Containerfile"],
        comment: "#",
    },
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
        "cplusplus" => "cpp",
        "ruby" => "rb",
        "kotlin" => "kt",
        "docker" => "dockerfile",
        "postgres" | "postgresql" | "mysql" | "sqlite" | "plsql" => "sql",
        other => other,
    };
    LANGUAGES.iter().find(|l| l.name.eq_ignore_ascii_case(&name) || l.extensions.contains(&extension))
}

/// Capture names the grammars' queries are matched against. A capture such as
/// `keyword.control` takes the longest name here that is a dotted prefix of it.
const NAMES: &[&str] = &[
    "attribute",
    "boolean",
    "character",
    "character.special",
    "comment",
    "conditional",
    "constant",
    "constant.builtin",
    "constant.macro",
    "constructor",
    "delimiter",
    "embedded",
    "escape",
    "exception",
    "field",
    "float",
    "function",
    "function.builtin",
    "function.macro",
    "function.method",
    "function.method.builtin",
    "include",
    "keyword",
    "keyword.directive",
    "label",
    "markup.bold",
    "markup.heading",
    "markup.italic",
    "markup.link",
    "markup.link.url",
    "markup.list",
    "markup.quote",
    "markup.raw",
    "method",
    "module",
    "module.builtin",
    "namespace",
    "number",
    "operator",
    "parameter",
    "preproc",
    "property",
    "punctuation",
    "punctuation.bracket",
    "punctuation.delimiter",
    "punctuation.special",
    "repeat",
    "storageclass",
    "string",
    "string.escape",
    "string.special",
    "string.special.symbol",
    "symbol",
    "tag",
    "text.emphasis",
    "text.literal",
    "text.reference",
    "text.strong",
    "text.title",
    "text.uri",
    "type",
    "type.builtin",
    "type.qualifier",
    "variable",
    "variable.builtin",
    "variable.member",
    "variable.parameter",
];

/// The colour role of a capture name from [`NAMES`].
fn kind_of(name: &str) -> Kind {
    match name {
        "comment" => Kind::Comment,
        "string.escape" | "escape" | "character.special" => Kind::Escape,
        "string" | "string.special" | "character" => Kind::String,
        "number" | "float" => Kind::Number,
        "boolean" | "constant" | "constant.builtin" | "string.special.symbol" | "symbol" => Kind::Constant,
        "keyword" | "conditional" | "repeat" | "include" | "exception" | "storageclass" | "type.qualifier" => {
            Kind::Keyword
        }
        "function.macro" | "constant.macro" | "keyword.directive" | "preproc" => Kind::Macro,
        "function.builtin" | "function.method.builtin" | "variable.builtin" | "type.builtin" | "module.builtin" => {
            Kind::Builtin
        }
        "function" | "function.method" | "method" | "constructor" => Kind::Function,
        "type" | "module" | "namespace" => Kind::Type,
        "property" | "field" | "variable.member" => Kind::Property,
        "variable.parameter" | "parameter" => Kind::Parameter,
        "label" => Kind::Label,
        "attribute" => Kind::Attribute,
        "tag" => Kind::Tag,
        "operator" => Kind::Operator,
        "punctuation"
        | "punctuation.bracket"
        | "punctuation.delimiter"
        | "punctuation.special"
        | "delimiter"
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
    let mut injections = "";
    match lang {
        Lang::Rust => {
            language = tree_sitter_rust::LANGUAGE.into();
            name = "rust";
            highlights = tree_sitter_rust::HIGHLIGHTS_QUERY.into();
        }
        Lang::JavaScript => {
            language = tree_sitter_javascript::LANGUAGE.into();
            name = "javascript";
            highlights =
                format!("{}\n{}", tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_javascript::JSX_HIGHLIGHT_QUERY);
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
        }
        Lang::Python => {
            language = tree_sitter_python::LANGUAGE.into();
            name = "python";
            highlights = tree_sitter_python::HIGHLIGHTS_QUERY.into();
        }
        Lang::Json => {
            language = tree_sitter_json::LANGUAGE.into();
            name = "json";
            highlights = tree_sitter_json::HIGHLIGHTS_QUERY.into();
        }
        Lang::Toml => {
            language = tree_sitter_toml_ng::LANGUAGE.into();
            name = "toml";
            highlights = tree_sitter_toml_ng::HIGHLIGHTS_QUERY.into();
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
        }
        Lang::Go => {
            language = tree_sitter_go::LANGUAGE.into();
            name = "go";
            highlights = tree_sitter_go::HIGHLIGHTS_QUERY.into();
        }
        Lang::Css => {
            language = tree_sitter_css::LANGUAGE.into();
            name = "css";
            highlights = tree_sitter_css::HIGHLIGHTS_QUERY.into();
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
        }
        Lang::C => {
            language = tree_sitter_c::LANGUAGE.into();
            name = "c";
            highlights = tree_sitter_c::HIGHLIGHT_QUERY.into();
        }
        Lang::Cpp => {
            // The C++ query only adds to the C one.
            language = tree_sitter_cpp::LANGUAGE.into();
            name = "cpp";
            highlights = format!("{}\n{}", tree_sitter_c::HIGHLIGHT_QUERY, tree_sitter_cpp::HIGHLIGHT_QUERY);
        }
        Lang::Java => {
            language = tree_sitter_java::LANGUAGE.into();
            name = "java";
            highlights = tree_sitter_java::HIGHLIGHTS_QUERY.into();
        }
        Lang::Ruby => {
            language = tree_sitter_ruby::LANGUAGE.into();
            name = "ruby";
            highlights = tree_sitter_ruby::HIGHLIGHTS_QUERY.into();
        }
        Lang::Lua => {
            language = tree_sitter_lua::LANGUAGE.into();
            name = "lua";
            highlights = tree_sitter_lua::HIGHLIGHTS_QUERY.into();
            injections = tree_sitter_lua::INJECTIONS_QUERY;
        }
        Lang::Php => {
            language = tree_sitter_php::LANGUAGE_PHP.into();
            name = "php";
            highlights = tree_sitter_php::HIGHLIGHTS_QUERY.into();
            injections = tree_sitter_php::INJECTIONS_QUERY;
        }
        Lang::Swift => {
            language = tree_sitter_swift::LANGUAGE.into();
            name = "swift";
            highlights = tree_sitter_swift::HIGHLIGHTS_QUERY.into();
            injections = tree_sitter_swift::INJECTIONS_QUERY;
        }
        Lang::Kotlin => {
            language = tree_sitter_kotlin_sg::LANGUAGE.into();
            name = "kotlin";
            highlights = tree_sitter_kotlin_sg::HIGHLIGHTS_QUERY.into();
        }
        Lang::Sql => {
            language = tree_sitter_sequel::LANGUAGE.into();
            name = "sql";
            highlights = tree_sitter_sequel::HIGHLIGHTS_QUERY.into();
        }
        Lang::Dockerfile => {
            language = tree_sitter_containerfile::LANGUAGE.into();
            name = "dockerfile";
            highlights = tree_sitter_containerfile::HIGHLIGHTS_QUERY.into();
            injections = tree_sitter_containerfile::INJECTIONS_QUERY;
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
        "c" | "h" => Lang::C,
        "cpp" | "c++" | "cc" | "hpp" => Lang::Cpp,
        "java" => Lang::Java,
        "ruby" | "rb" => Lang::Ruby,
        "lua" => Lang::Lua,
        "php" => Lang::Php,
        "swift" => Lang::Swift,
        "kotlin" | "kt" | "kts" => Lang::Kotlin,
        "sql" => Lang::Sql,
        "dockerfile" | "docker" | "containerfile" => Lang::Dockerfile,
        _ => return None,
    };
    config(lang)
}

/// Highlights `text`: ordered, non-overlapping byte ranges; plain stretches
/// have no span. A grammar that fails to load gives no spans. Brackets
/// outside strings and comments get [`Kind::Bracket`] by nesting depth,
/// except in Markdown, where they are prose.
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
    if matches!(language.lang, Lang::Markdown | Lang::MarkdownInline) {
        spans
    } else {
        with_brackets(text, spans)
    }
}

/// Whether a bracket inside a span of `kind` is code, not text.
fn bracket_in(kind: Option<Kind>) -> bool {
    matches!(kind, None | Some(Kind::Punctuation | Kind::Operator | Kind::Plain))
}

/// `spans` with every code bracket of `text` split out as its own
/// [`Kind::Bracket`] span, coloured by nesting depth.
fn with_brackets(text: &str, spans: Vec<Span>) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::with_capacity(spans.len());
    let mut depth: u32 = 0;
    let mut next = 0; // the first span that may still contain a later byte
                      // The part of the current span not yet copied to `out`.
    let mut rest: Option<Span> = None;
    for (at, byte) in text.bytes().enumerate() {
        let open = matches!(byte, b'(' | b'[' | b'{');
        if !open && !matches!(byte, b')' | b']' | b'}') {
            continue;
        }
        // Flush the spans that end before this byte.
        while next < spans.len() && spans[next].range.end <= at {
            out.extend(rest.take().or_else(|| Some(spans[next].clone())));
            next += 1;
        }
        let inside = spans.get(next).filter(|s| s.range.start <= at);
        if !bracket_in(inside.map(|s| s.kind)) {
            continue;
        }
        let level = if open {
            depth += 1;
            depth - 1
        } else {
            depth = depth.saturating_sub(1);
            depth
        };
        let bracket = Span { range: at..at + 1, kind: Kind::Bracket((level % u32::from(BRACKET_DEPTHS)) as u8) };
        if inside.is_some() {
            let current = rest.take().unwrap_or_else(|| spans[next].clone());
            if current.range.start < at {
                out.push(Span { range: current.range.start..at, kind: current.kind });
            }
            out.push(bracket);
            if at + 1 < current.range.end {
                rest = Some(Span { range: at + 1..current.range.end, kind: current.kind });
            } else {
                // The bracket ends the span: an empty remainder.
                rest = Some(Span { range: at + 1..at + 1, kind: current.kind });
            }
        } else {
            out.push(bracket);
        }
    }
    while next < spans.len() {
        out.extend(rest.take().or_else(|| Some(spans[next].clone())));
        next += 1;
    }
    out.retain(|s| !s.range.is_empty());
    out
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
        assert_eq!(language_for("/x/Dockerfile").map(|l| l.name), Some("Dockerfile"));
        assert_eq!(language_for("a.hpp").map(|l| l.name), Some("C++"));
        assert_eq!(language_for("Gemfile").map(|l| l.name), Some("Ruby"));
        assert_eq!(language_named("cpp").map(|l| l.name), Some("C++"));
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
            ("a.c", "#include <stdio.h>\nint main(void) { return 0; } // c"),
            ("a.cpp", "class A { public: int f() const { return 1; } };"),
            ("A.java", "class A { void f() { String s = \"x\"; } }"),
            ("a.rb", "def f(x)\n  puts \"hi\" # c\nend\n"),
            ("a.lua", "local function f(x) return \"a\" end -- c"),
            ("a.php", "<?php function f($x) { return \"a\"; } // c"),
            ("a.swift", "func f(x: Int) -> String { return \"a\" } // c"),
            ("a.kt", "fun f(x: Int): String { return \"a\" } // c"),
            ("a.sql", "SELECT a, 1 FROM t WHERE b = 'x'; -- c"),
            ("Dockerfile", "FROM alpine:3\nRUN echo hi\n# c\n"),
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
        assert!(has(&found, "string", Kind::Builtin), "{found:?}");
    }

    #[test]
    fn markdown_fences_inject_their_language() {
        let found = kinds("a.md", "```rust\nfn main() {}\n```\n");
        assert!(has(&found, "fn", Kind::Keyword), "{found:?}");
    }

    #[test]
    fn brackets_colour_by_depth_outside_strings() {
        let found = kinds("a.rs", "fn f() { g([1], \"(\"); }");
        let brackets: Vec<(String, Kind)> =
            found.iter().filter(|(_, k)| matches!(k, Kind::Bracket(_))).cloned().collect();
        let depth = |n: u8| Kind::Bracket(n);
        assert_eq!(
            brackets,
            vec![
                ("(".into(), depth(0)),
                (")".into(), depth(0)),
                ("{".into(), depth(0)),
                ("(".into(), depth(1)),
                ("[".into(), depth(2)),
                ("]".into(), depth(2)),
                (")".into(), depth(1)),
                ("}".into(), depth(0)),
            ]
        );
        assert!(has(&found, "\"(\"", Kind::String), "{found:?}");
        let md = kinds("a.md", "some (text)\n");
        assert!(!md.iter().any(|(_, k)| matches!(k, Kind::Bracket(_))), "{md:?}");
    }

    #[test]
    fn new_kinds_are_distinct() {
        let found = kinds("a.rs", "fn f(x: u8) -> Self { println!(\"a\"); self.y }");
        assert!(has(&found, "println", Kind::Macro), "{found:?}");
        assert!(has(&found, "u8", Kind::Builtin), "{found:?}");
        assert!(has(&found, "y", Kind::Property), "{found:?}");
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
