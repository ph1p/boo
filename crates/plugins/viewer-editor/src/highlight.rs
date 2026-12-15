//! Syntax highlighting with tree-sitter: grammars picked by file extension,
//! capture names folded into a few colour roles. No egui.

use std::ops::Range;

use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

use crate::grammars;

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

/// A language the editor can highlight.
#[derive(Debug, PartialEq, Eq)]
pub struct Language {
    pub name: &'static str,
    /// The tree-sitter grammar, by its `boo_grammars` name.
    pub grammar: &'static str,
    extensions: &'static [&'static str],
    /// Whole file names (no extension) that belong to it.
    files: &'static [&'static str],
    /// What starts a line comment; empty when the language has none.
    pub comment: &'static str,
}

static LANGUAGES: &[Language] = &[
    Language { name: "Rust", grammar: "rust", extensions: &["rs"], files: &[], comment: "//" },
    Language {
        name: "JavaScript",
        grammar: "javascript",
        extensions: &["js", "mjs", "cjs", "jsx"],
        files: &[],
        comment: "//",
    },
    Language {
        name: "TypeScript",
        grammar: "typescript",
        extensions: &["ts", "mts", "cts"],
        files: &[],
        comment: "//",
    },
    Language { name: "TSX", grammar: "tsx", extensions: &["tsx"], files: &[], comment: "//" },
    Language { name: "Python", grammar: "python", extensions: &["py", "pyi", "pyw"], files: &[], comment: "#" },
    Language {
        name: "JSON",
        grammar: "json",
        extensions: &["json", "jsonc", "webmanifest"],
        files: &[],
        comment: "//",
    },
    Language { name: "TOML", grammar: "toml", extensions: &["toml"], files: &["Cargo.lock"], comment: "#" },
    Language { name: "Markdown", grammar: "markdown", extensions: &["md", "markdown", "mdx"], files: &[], comment: "" },
    Language {
        name: "Shell",
        grammar: "bash",
        extensions: &["sh", "bash", "zsh"],
        files: &[".bashrc", ".zshrc", ".bash_profile", ".zprofile", ".profile"],
        comment: "#",
    },
    Language { name: "Go", grammar: "go", extensions: &["go"], files: &[], comment: "//" },
    Language { name: "CSS", grammar: "css", extensions: &["css"], files: &[], comment: "" },
    Language { name: "HTML", grammar: "html", extensions: &["html", "htm"], files: &[], comment: "" },
    Language { name: "YAML", grammar: "yaml", extensions: &["yml", "yaml"], files: &[], comment: "#" },
    Language { name: "C", grammar: "c", extensions: &["c", "h"], files: &[], comment: "//" },
    Language {
        name: "C++",
        grammar: "cpp",
        extensions: &["cpp", "cc", "cxx", "c++", "hpp", "hh", "hxx", "h++", "ipp", "inl"],
        files: &[],
        comment: "//",
    },
    Language { name: "Java", grammar: "java", extensions: &["java"], files: &[], comment: "//" },
    Language {
        name: "Ruby",
        grammar: "ruby",
        extensions: &["rb", "rake", "gemspec", "ru"],
        files: &["Gemfile", "Rakefile", "Podfile", "Brewfile"],
        comment: "#",
    },
    Language { name: "Lua", grammar: "lua", extensions: &["lua"], files: &[], comment: "--" },
    Language { name: "PHP", grammar: "php", extensions: &["php", "phtml"], files: &[], comment: "//" },
    Language { name: "Swift", grammar: "swift", extensions: &["swift"], files: &[], comment: "//" },
    Language { name: "Kotlin", grammar: "kotlin", extensions: &["kt", "kts"], files: &[], comment: "//" },
    Language { name: "SQL", grammar: "sql", extensions: &["sql"], files: &[], comment: "--" },
    Language {
        name: "Dockerfile",
        grammar: "dockerfile",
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

pub(crate) fn build(grammar: &boo_grammars::Grammar) -> Option<HighlightConfiguration> {
    let mut config =
        HighlightConfiguration::new(grammar.language.into(), grammar.name, &grammar.highlights, grammar.injections, "")
            .ok()?;
    config.configure(NAMES);
    Some(config)
}

/// The compiled queries of the grammar `name`, built on first use. A grammar
/// that is missing now is looked up again once [`grammars::generation`]
/// moves, so a download takes effect without a restart.
/// The compiled queries of the grammar `name`, built on first use.
fn config(name: &str) -> Option<&'static HighlightConfiguration> {
    grammars::grammar(name)?.config()
}

/// The grammar an injection (a fenced code block, a `<script>`) names.
fn injected(name: &str) -> Option<&'static HighlightConfiguration> {
    let lower = name.to_ascii_lowercase();
    let grammar = match lower.as_str() {
        "rs" => "rust",
        "js" | "jsx" => "javascript",
        "ts" => "typescript",
        "py" => "python",
        "md" => "markdown",
        "sh" | "shell" | "zsh" => "bash",
        "yml" => "yaml",
        "h" => "c",
        "c++" | "cc" | "hpp" => "cpp",
        "rb" => "ruby",
        "kt" | "kts" => "kotlin",
        "docker" | "containerfile" => "dockerfile",
        other => other,
    };
    config(grammar)
}

/// Highlights `text`: ordered, non-overlapping byte ranges; plain stretches
/// have no span. A grammar that fails to load gives no spans. Brackets
/// outside strings and comments get [`Kind::Bracket`] by nesting depth,
/// except in Markdown, where they are prose.
pub fn highlight(language: &Language, text: &str) -> Vec<Span> {
    let Some(config) = config(language.grammar) else { return Vec::new() };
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
    if matches!(language.grammar, "markdown" | "markdown_inline") {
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

    /// Run with `BOO_TEST_GRAMMAR_LIB=<a boo-grammar-dylib build>`.
    #[test]
    #[ignore = "needs BOO_TEST_GRAMMAR_LIB"]
    fn a_grammar_library_loads_and_highlights() {
        let path = std::env::var("BOO_TEST_GRAMMAR_LIB").expect("BOO_TEST_GRAMMAR_LIB");
        let grammars = boo_grammars::load(std::path::Path::new(&path)).expect("loads");
        assert!(!grammars.is_empty());
        for grammar in &grammars {
            let config = build(grammar).unwrap_or_else(|| panic!("{} has broken queries", grammar.name));
            let mut highlighter = Highlighter::new();
            let events = highlighter.highlight(&config, b"SELECT 1 -- c", None, None, |_| None).expect("runs");
            assert!(events.count() > 1, "{}", grammar.name);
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
