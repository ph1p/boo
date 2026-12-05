//! A small syntax highlighter: comments, strings, numbers and keywords for
//! common languages, picked by file extension. No grammar, no egui.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Plain,
    Comment,
    String,
    Number,
    Keyword,
}

/// How one language marks comments, strings and keywords.
#[derive(Debug, PartialEq, Eq)]
pub struct Language {
    pub name: &'static str,
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    quotes: &'static [char],
    keywords: &'static [&'static str],
}

const C_LIKE: &[&str] = &[
    "break",
    "case",
    "const",
    "continue",
    "default",
    "do",
    "else",
    "enum",
    "extern",
    "for",
    "goto",
    "if",
    "inline",
    "return",
    "sizeof",
    "static",
    "struct",
    "switch",
    "typedef",
    "union",
    "void",
    "volatile",
    "while",
    "class",
    "namespace",
    "public",
    "private",
    "protected",
    "virtual",
    "template",
    "typename",
    "new",
    "delete",
    "this",
    "true",
    "false",
    "nullptr",
    "auto",
    "int",
    "char",
    "float",
    "double",
    "long",
    "short",
    "unsigned",
    "signed",
    "bool",
    "using",
    "include",
    "define",
    "import",
    "package",
    "interface",
    "extends",
    "implements",
    "final",
    "throw",
    "throws",
    "try",
    "catch",
    "finally",
    "null",
    "abstract",
    "synchronized",
    "fun",
    "val",
    "var",
    "object",
    "when",
    "is",
    "in",
    "override",
];

static LANGUAGES: &[(&[&str], Language)] = &[
    (
        &["rs"],
        Language {
            name: "Rust",
            line_comments: &["//"],
            block_comment: Some(("/*", "*/")),
            quotes: &['"'],
            keywords: &[
                "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
                "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
                "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use",
                "where", "while", "Some", "None", "Ok", "Err",
            ],
        },
    ),
    (
        &["swift"],
        Language {
            name: "Swift",
            line_comments: &["//"],
            block_comment: Some(("/*", "*/")),
            quotes: &['"'],
            keywords: &[
                "actor",
                "as",
                "async",
                "await",
                "break",
                "case",
                "catch",
                "class",
                "continue",
                "default",
                "defer",
                "deinit",
                "do",
                "else",
                "enum",
                "extension",
                "false",
                "fileprivate",
                "final",
                "for",
                "func",
                "guard",
                "if",
                "import",
                "in",
                "init",
                "inout",
                "internal",
                "is",
                "lazy",
                "let",
                "nil",
                "open",
                "override",
                "private",
                "protocol",
                "public",
                "repeat",
                "return",
                "self",
                "Self",
                "static",
                "struct",
                "subscript",
                "super",
                "switch",
                "throw",
                "throws",
                "true",
                "try",
                "typealias",
                "var",
                "weak",
                "where",
                "while",
            ],
        },
    ),
    (
        &["js", "mjs", "cjs", "jsx", "ts", "tsx", "mts", "cts"],
        Language {
            name: "JavaScript",
            line_comments: &["//"],
            block_comment: Some(("/*", "*/")),
            quotes: &['"', '\'', '`'],
            keywords: &[
                "as",
                "async",
                "await",
                "break",
                "case",
                "catch",
                "class",
                "const",
                "continue",
                "debugger",
                "default",
                "delete",
                "do",
                "else",
                "enum",
                "export",
                "extends",
                "false",
                "finally",
                "for",
                "from",
                "function",
                "if",
                "implements",
                "import",
                "in",
                "instanceof",
                "interface",
                "let",
                "new",
                "null",
                "of",
                "private",
                "protected",
                "public",
                "readonly",
                "return",
                "static",
                "super",
                "switch",
                "this",
                "throw",
                "true",
                "try",
                "type",
                "typeof",
                "undefined",
                "var",
                "void",
                "while",
                "yield",
            ],
        },
    ),
    (
        &["py", "pyi"],
        Language {
            name: "Python",
            line_comments: &["#"],
            block_comment: None,
            quotes: &['"', '\''],
            keywords: &[
                "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def",
                "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is",
                "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "self", "try", "while", "with", "yield",
            ],
        },
    ),
    (
        &["go"],
        Language {
            name: "Go",
            line_comments: &["//"],
            block_comment: Some(("/*", "*/")),
            quotes: &['"', '\'', '`'],
            keywords: &[
                "break",
                "case",
                "chan",
                "const",
                "continue",
                "default",
                "defer",
                "else",
                "fallthrough",
                "false",
                "for",
                "func",
                "go",
                "goto",
                "if",
                "import",
                "interface",
                "map",
                "nil",
                "package",
                "range",
                "return",
                "select",
                "struct",
                "switch",
                "true",
                "type",
                "var",
            ],
        },
    ),
    (
        &["c", "h", "cc", "cpp", "cxx", "hpp", "hh", "m", "mm", "java", "kt", "kts", "cs", "scala", "dart"],
        Language {
            name: "C",
            line_comments: &["//"],
            block_comment: Some(("/*", "*/")),
            quotes: &['"', '\''],
            keywords: C_LIKE,
        },
    ),
    (
        &["sh", "bash", "zsh", "fish", "ksh"],
        Language {
            name: "Shell",
            line_comments: &["#"],
            block_comment: None,
            quotes: &['"', '\''],
            keywords: &[
                "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac", "in",
                "function", "return", "local", "export", "readonly", "set", "unset", "source", "echo", "exit",
            ],
        },
    ),
    (
        &["rb"],
        Language {
            name: "Ruby",
            line_comments: &["#"],
            block_comment: None,
            quotes: &['"', '\''],
            keywords: &[
                "begin", "class", "def", "do", "else", "elsif", "end", "ensure", "false", "for", "if", "in", "module",
                "next", "nil", "not", "require", "rescue", "return", "self", "then", "true", "unless", "until", "when",
                "while", "yield",
            ],
        },
    ),
    (
        &["toml", "yaml", "yml", "ini", "conf", "cfg", "env", "properties", "gitignore", "dockerignore"],
        Language {
            name: "Config",
            line_comments: &["#"],
            block_comment: None,
            quotes: &['"', '\''],
            keywords: &["true", "false", "null", "yes", "no", "on", "off"],
        },
    ),
    (
        &["json", "jsonc", "json5"],
        Language {
            name: "JSON",
            line_comments: &["//"],
            block_comment: Some(("/*", "*/")),
            quotes: &['"'],
            keywords: &["true", "false", "null"],
        },
    ),
    (
        &["css", "scss", "less"],
        Language {
            name: "CSS",
            line_comments: &[],
            block_comment: Some(("/*", "*/")),
            quotes: &['"', '\''],
            keywords: &["important", "inherit", "initial", "none", "auto"],
        },
    ),
    (
        &["html", "htm", "xml", "svg", "plist", "vue"],
        Language {
            name: "Markup",
            line_comments: &[],
            block_comment: Some(("<!--", "-->")),
            quotes: &['"', '\''],
            keywords: &[],
        },
    ),
    (
        &["sql"],
        Language {
            name: "SQL",
            line_comments: &["--"],
            block_comment: Some(("/*", "*/")),
            quotes: &['\''],
            keywords: &[
                "select", "from", "where", "insert", "into", "values", "update", "set", "delete", "create", "table",
                "drop", "alter", "and", "or", "not", "null", "join", "left", "right", "inner", "on", "as", "group",
                "by", "order", "limit", "having", "SELECT", "FROM", "WHERE", "INSERT", "INTO", "VALUES", "UPDATE",
                "SET", "DELETE", "CREATE", "TABLE", "DROP", "ALTER", "AND", "OR", "NOT", "NULL", "JOIN", "ON", "AS",
                "GROUP", "BY", "ORDER", "LIMIT",
            ],
        },
    ),
    (
        &["lua"],
        Language {
            name: "Lua",
            line_comments: &["--"],
            block_comment: Some(("--[[", "]]")),
            quotes: &['"', '\''],
            keywords: &[
                "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in", "local", "nil",
                "not", "or", "repeat", "return", "then", "true", "until", "while",
            ],
        },
    ),
];

/// The language for a file name by extension (or a few known names).
pub fn language_for(path: &str) -> Option<&'static Language> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let ext = match name {
        "Makefile" | "makefile" | "Dockerfile" | ".bashrc" | ".zshrc" | ".profile" => "sh",
        _ => &name[name.rfind('.')? + 1..],
    };
    let ext = ext.to_ascii_lowercase();
    LANGUAGES.iter().find(|(exts, _)| exts.contains(&ext.as_str())).map(|(_, lang)| lang)
}

/// Splits `text` into byte ranges with a token kind each. Ranges cover the
/// whole text in order; neighbours of the same kind are merged.
pub fn tokenize(text: &str, lang: &Language) -> Vec<(Range<usize>, Token)> {
    let bytes = text.as_bytes();
    let mut out: Vec<(Range<usize>, Token)> = Vec::new();
    let mut push = |range: Range<usize>, token: Token| {
        if range.is_empty() {
            return;
        }
        if let Some(last) = out.last_mut() {
            if last.1 == token && last.0.end == range.start {
                last.0.end = range.end;
                return;
            }
        }
        out.push((range, token));
    };
    let mut i = 0;
    let mut plain_start = 0;
    while i < bytes.len() {
        let rest = &text[i..];
        let (end, token) = if let Some((open, close)) = lang.block_comment.filter(|(open, _)| rest.starts_with(open)) {
            let end = rest[open.len()..].find(close).map_or(text.len(), |at| i + open.len() + at + close.len());
            (end, Token::Comment)
        } else if lang.line_comments.iter().any(|c| rest.starts_with(c)) {
            (rest.find('\n').map_or(text.len(), |at| i + at), Token::Comment)
        } else if let Some(quote) = lang.quotes.iter().copied().find(|q| rest.starts_with(*q)) {
            (string_end(text, i, quote), Token::String)
        } else if bytes[i].is_ascii_digit() && (i == 0 || !is_word(bytes[i - 1])) {
            let mut end = i + 1;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'.')
            {
                end += 1;
            }
            (end, Token::Number)
        } else if is_word(bytes[i]) && (i == 0 || !is_word(bytes[i - 1])) {
            let mut end = i + 1;
            while end < bytes.len() && is_word(bytes[end]) {
                end += 1;
            }
            let token = if lang.keywords.contains(&&text[i..end]) { Token::Keyword } else { Token::Plain };
            (end, token)
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        if token != Token::Plain {
            push(plain_start..i, Token::Plain);
            push(i..end, token);
            plain_start = end;
        }
        i = end;
    }
    push(plain_start..text.len(), Token::Plain);
    out
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// End of the string opened by `quote` at `start`; backslash escapes, and
/// all but backtick strings end at a line break.
fn string_end(text: &str, start: usize, quote: char) -> usize {
    let bytes = text.as_bytes();
    let q = quote as u8;
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'\n' if quote != '`' => return i,
            b if b == q => return i + 1,
            _ => i += 1,
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds<'a>(text: &'a str, ext: &str) -> Vec<(&'a str, Token)> {
        let lang = language_for(&format!("x.{ext}")).unwrap();
        tokenize(text, lang).into_iter().map(|(r, t)| (&text[r], t)).collect()
    }

    #[test]
    fn picks_languages() {
        assert_eq!(language_for("/a/main.rs").unwrap().name, "Rust");
        assert_eq!(language_for("App.TSX").unwrap().name, "JavaScript");
        assert_eq!(language_for("Makefile").unwrap().name, "Shell");
        assert!(language_for("README").is_none());
        assert!(language_for("notes.txt").is_none());
    }

    #[test]
    fn rust_tokens() {
        assert_eq!(
            kinds("fn main() { let x = \"a\\\"b\"; // hi\n 42 }", "rs"),
            vec![
                ("fn", Token::Keyword),
                (" main() { ", Token::Plain),
                ("let", Token::Keyword),
                (" x = ", Token::Plain),
                ("\"a\\\"b\"", Token::String),
                ("; ", Token::Plain),
                ("// hi", Token::Comment),
                ("\n ", Token::Plain),
                ("42", Token::Number),
                (" }", Token::Plain),
            ]
        );
    }

    #[test]
    fn block_comments_span_lines_and_cover_everything() {
        let text = "a /* x\ny */ b2 'é'";
        let tokens = kinds(text, "c");
        assert_eq!(tokens[1], ("/* x\ny */", Token::Comment));
        assert_eq!(tokens.last(), Some(&("'é'", Token::String)));
        // Identifiers with digits are not numbers.
        assert!(tokens.iter().all(|(s, t)| !(*t == Token::Number && s.contains('2'))));
        let joined: String = tokens.iter().map(|(s, _)| *s).collect();
        assert_eq!(joined, text);
    }

    #[test]
    fn unterminated_things_stop_sanely() {
        assert_eq!(kinds("\"abc\nx", "py"), vec![("\"abc", Token::String), ("\nx", Token::Plain)]);
        assert_eq!(kinds("/* open", "rs"), vec![("/* open", Token::Comment)]);
    }
}
