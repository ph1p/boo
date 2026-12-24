//! Masks secrets in terminal text that leaves the terminal: recordings,
//! Remote Control replies and what is handed to an agent.
//!
//! It knows common token formats, `NAME=value` pairs whose name says secret,
//! passwords in URLs, authorization headers and private key blocks. Masked
//! characters become `*`, one for one, so the layout stays. This is best
//! effort: a secret in an unknown format, or one that a program breaks up
//! with cursor movement, passes.

use regex::Regex;
use std::borrow::Cow;
use std::ops::Range;
use std::sync::OnceLock;

/// What may stand before a secret: a line start, a character that is not
/// part of a word, or an escape sequence (which ends in a letter).
const FRONT: &str = r"(?:^|[^A-Za-z0-9_]|\x1b\[[0-9;?]*[A-Za-z])";
/// The end of a name whose value is a secret.
const NAME: &str = r"[A-Za-z0-9_.-]*(?:(?:api|access|secret|private|auth|signing|encryption)[_-]?key|token|secret|password|passwd|passphrase)";
/// Colors a shell puts between a name and its value.
const COLORS: &str = r"(?:\x1b\[[0-9;]*m)*";
/// A value without quotes. One that starts with `$` is a variable.
const BARE: &str = r#"[^\s"'`;&|<>$\x1b\\][^\s"'`;&|<>\x1b\\]"#;
/// Token formats: the prefix that stays readable, the characters of the
/// token and how many of them there are at least.
const FORMATS: &[(&str, &str, usize)] = &[
    ("gh[pousr]_", "[A-Za-z0-9]", 20),
    ("github_pat_", "[A-Za-z0-9_]", 20),
    ("glpat-", "[A-Za-z0-9_-]", 16),
    ("xox[abeoprs]-", "[A-Za-z0-9-]", 10),
    ("sk-", "[A-Za-z0-9_-]", 20),
    ("[sr]k_live_", "[A-Za-z0-9]", 16),
    ("(?:AKIA|ASIA)", "[A-Z0-9]", 16),
    ("AIza", "[A-Za-z0-9_-]", 30),
    ("npm_", "[A-Za-z0-9]", 30),
    ("hf_", "[A-Za-z0-9]", 30),
];
const KEY_BEGIN: &str = "-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----";
/// The unencrypted headers of an encrypted key block.
const KEY_HEADERS: &str = r"(?:\s*(?:Proc-Type|DEK-Info):[^\r\n]*)*";

/// The most characters a [`Redactor`] holds back.
const HOLD_MAX: usize = 16 * 1024;
/// The most characters of the current line a [`Redactor`] looks back at.
const CONTEXT_MAX: usize = 512;

struct Rules {
    /// Group 1 is the secret.
    plain: Vec<Regex>,
    /// `name`, then `quoted` or `bare`.
    assignment: Regex,
    /// The start of a secret that may go on after the end of the text.
    unfinished: Regex,
    unfinished_key: Regex,
}

fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| {
        let regex = |pattern: String| Regex::new(&pattern).expect("a valid redaction pattern");
        let mut plain: Vec<Regex> = FORMATS
            .iter()
            .map(|(prefix, chars, least)| regex(format!("{FRONT}{prefix}({chars}{{{least},}})")))
            .collect();
        plain.push(regex(format!(r"{FRONT}eyJ([A-Za-z0-9_-]{{5,}}\.[A-Za-z0-9_-]{{5,}}\.[A-Za-z0-9_-]*)")));
        plain.push(regex(format!(r"(?i){FRONT}bearer[ \t]+{COLORS}([A-Za-z0-9._~+/=-]{{16,}})")));
        plain.push(regex(r"(?i)authorization:[ \t]*basic[ \t]+([A-Za-z0-9+/=]{6,})".into()));
        plain.push(regex(r"://[^\s/@:\x1b]*:([^\s/@\x1b]+)@".into()));
        plain.push(regex(format!(r"(?i){FRONT}--{NAME}[ \t]+{COLORS}([^-\s$][^\s\x1b]{{7,}})")));
        plain.push(regex(format!(
            r"{KEY_BEGIN}{KEY_HEADERS}((?:(?:\s|\\[rn])+[A-Za-z0-9+/=]{{20,}})+(?:(?:\s|\\[rn])+[A-Za-z0-9+/=]+)?)"
        )));
        let prefixes = FORMATS.iter().map(|(prefix, ..)| *prefix).collect::<Vec<_>>().join("|");
        let separator = r"[ \t]*(?:=>|[:=])[ \t]*";
        Rules {
            plain,
            assignment: regex(format!(
                r#"(?i){FRONT}(?P<name>{NAME})["']?{separator}{COLORS}(?:"(?P<double>[^"$\r\n][^"\r\n]{{7,}})|'(?P<single>[^'$\r\n][^'\r\n]{{7,}})|(?P<bare>{BARE}{{7,}}))"#
            )),
            unfinished: regex(format!(
                r#"(?:{FRONT}(?:(?:{prefixes}|eyJ)[A-Za-z0-9_.-]*|(?i:bearer|basic)[ \t]+{COLORS}[^\s\x1b]*|(?i:--{NAME})[ \t]+{COLORS}[^\s\x1b]+|(?i:{NAME})["']?{separator}{COLORS}(?:"[^"\r\n]*|'[^'\r\n]*|{BARE}*|[^\s"'`;&|<>$\x1b\\]))|://[^\s/@:\x1b]*:[^\s/@\x1b]*)$"#
            )),
            unfinished_key: regex(format!(r"{KEY_BEGIN}{KEY_HEADERS}[\sA-Za-z0-9+/=\\]*-{{0,5}}$")),
        }
    })
}

/// Whether `NAME=value` holds a secret and not a word about one, such as
/// `unexpected token: 'function'`.
fn is_secret(name: &str, value: &str, quoted: bool) -> bool {
    let constant = name.contains(|c: char| c.is_ascii_uppercase()) && !name.contains(|c: char| c.is_ascii_lowercase());
    constant || value.contains(|c: char| c.is_ascii_digit()) || (quoted && !name.eq_ignore_ascii_case("token"))
}

/// The byte ranges of `text` to mask, in order and apart.
fn secrets(text: &str) -> Vec<Range<usize>> {
    let rules = rules();
    let mut found: Vec<Range<usize>> = Vec::new();
    for rule in &rules.plain {
        found.extend(rule.captures_iter(text).filter_map(|c| Some(c.get(1)?.range())));
    }
    for captures in rules.assignment.captures_iter(text) {
        let quoted = captures.name("double").or_else(|| captures.name("single"));
        let Some(value) = quoted.or_else(|| captures.name("bare")) else { continue };
        if is_secret(&captures["name"], value.as_str(), quoted.is_some()) {
            found.push(value.range());
        }
    }
    found.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(found.len());
    for range in found {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

/// Appends `secret` to `out` with every visible character as `*`. White
/// space and escape sequences stay.
fn mask(secret: &str, out: &mut String) {
    let mut chars = secret.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            out.push(c);
            for c in chars.by_ref() {
                out.push(c);
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(if c.is_whitespace() { c } else { '*' });
        }
    }
}

/// `text[range]` with the `secrets` in it masked.
fn masked(text: &str, range: Range<usize>, secrets: &[Range<usize>]) -> String {
    let mut out = String::with_capacity(range.len());
    let mut at = range.start;
    for secret in secrets {
        let (start, end) = (secret.start.max(at), secret.end.min(range.end));
        if start < end {
            out.push_str(&text[at..start]);
            mask(&text[start..end], &mut out);
            at = end;
        }
    }
    out.push_str(&text[at..range.end]);
    out
}

/// `text` with its secrets masked.
pub fn redact(text: &str) -> Cow<'_, str> {
    let secrets = secrets(text);
    if secrets.is_empty() {
        return Cow::Borrowed(text);
    }
    Cow::Owned(masked(text, 0..text.len(), &secrets))
}

/// Masks secrets in every string of `value`; the keys of objects stay.
pub fn redact_json(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => {
            if let Cow::Owned(clean) = redact(text) {
                *text = clean;
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(redact_json),
        serde_json::Value::Object(fields) => fields.values_mut().for_each(redact_json),
        _ => {}
    }
}

/// [`redact`] for output that arrives in pieces, as a program prints it or a
/// user types it. The end of the text is held back while it may be the start
/// of a secret.
#[derive(Debug, Default)]
pub struct Redactor {
    /// The current line as it came, then what is held back.
    text: String,
    /// Where in `text` the part held back starts.
    released: usize,
}

impl Redactor {
    /// Takes the next piece and returns what is safe to pass on.
    pub fn push(&mut self, piece: &str) -> String {
        self.text.push_str(piece);
        let hold = self.unfinished().unwrap_or(self.text.len()).max(self.released);
        let hold = if self.text.len() - hold > HOLD_MAX { self.text.len() } else { hold };
        self.release(hold)
    }

    /// Returns what is still held back.
    pub fn flush(&mut self) -> String {
        let out = self.release(self.text.len());
        *self = Self::default();
        out
    }

    /// Where a secret starts that may go on in the next piece.
    fn unfinished(&self) -> Option<usize> {
        let rules = rules();
        if let Some(key) = rules.unfinished_key.find(&self.text) {
            return Some(key.start());
        }
        let line = self.text.rfind(['\n', '\r']).map_or(0, |at| at + 1);
        rules.unfinished.find(&self.text[line..]).map(|found| line + found.start())
    }

    fn release(&mut self, until: usize) -> String {
        let out = masked(&self.text, self.released..until, &secrets(&self.text));
        // Keep the line so far: a name there tells what its value is.
        let line = self.text[..until].rfind(['\n', '\r']).map_or(0, |at| at + 1);
        let mut keep = line.max(until.saturating_sub(CONTEXT_MAX));
        while !self.text.is_char_boundary(keep) {
            keep += 1;
        }
        self.text.drain(..keep);
        self.released = until - keep;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A token built at run time, so secret scanners do not flag this file.
    fn token(prefix: &str, len: usize) -> String {
        format!("{prefix}{}", "a1B2".repeat(len.div_ceil(4)))
    }

    fn stars(n: usize) -> String {
        "*".repeat(n)
    }

    #[test]
    fn known_formats_keep_their_prefix_and_length() {
        for (prefix, len) in
            [("ghp_", 36), ("github_pat_", 40), ("glpat-", 20), ("xoxb-", 24), ("sk-", 40), ("npm_", 36), ("hf_", 32)]
        {
            let text = format!("got {} ok", token(prefix, len));
            assert_eq!(redact(&text), format!("got {prefix}{} ok", stars(len)), "{prefix}");
        }
        assert_eq!(redact(&format!("AKIA{}", "Z9".repeat(8))), format!("AKIA{}", stars(16)));
        // Straight after a color.
        assert_eq!(redact(&format!("\x1b[7m{}", token("ghp_", 36))), format!("\x1b[7mghp_{}", stars(36)));
        assert_eq!(redact("eyJhbGciOi.eyJzdWIiOi.c2lnbmF0"), format!("eyJ{}", stars(27)));
    }

    #[test]
    fn headers_urls_and_flags() {
        assert_eq!(redact("Authorization: Bearer abcdefghijklmnop"), format!("Authorization: Bearer {}", stars(16)));
        assert_eq!(redact("authorization: Basic dXNlcjpwdw=="), format!("authorization: Basic {}", stars(12)));
        assert_eq!(redact("postgres://app:hunter2@db/x"), "postgres://app:*******@db/x");
        assert_eq!(redact("login --password hunter2hunter -v"), format!("login --password {} -v", stars(13)));
    }

    #[test]
    fn assignments_with_a_telling_name() {
        assert_eq!(redact("export API_KEY=abcdefgh"), "export API_KEY=********");
        assert_eq!(redact("API_KEY=\x1b[32mabcdefgh\x1b[0m"), "API_KEY=\x1b[32m********\x1b[0m");
        assert_eq!(redact(r#"{"clientSecret": "abcdefgh"}"#), r#"{"clientSecret": "********"}"#);
        assert_eq!(redact("db_password: hunter22"), "db_password: ********");
        assert_eq!(redact("?access_token=abc12345&page=2"), "?access_token=********&page=2");
    }

    #[test]
    fn ordinary_text_stays() {
        for text in [
            "MAX_TOKENS=4096000000",
            "monkey=bananas123",
            "curl --token=$GITHUB_TOKEN",
            "API_KEY=\"$OTHER_KEY_1\"",
            "SyntaxError: unexpected token: 'function'",
            "password: incorrect",
            "https://example.com:8080/a@b",
            "task-runner sk-short",
            "0b9c1f7e-7f1d-4c55-9a55-1f2e3d4c5b6a",
            "da2c5d35 fix(agents): shorten home paths",
        ] {
            assert!(matches!(redact(text), Cow::Borrowed(_)), "{text}: {}", redact(text));
        }
    }

    #[test]
    fn key_blocks_keep_their_frame() {
        let line = "b3BlbnNzaC1rZXktdjEAAAAABG5vbmU=";
        let key = format!("-----BEGIN {0} KEY-----\n{line}\n{line}\nAbC=\n-----END {0} KEY-----\nnext", "PRIVATE");
        let clean = redact(&key).into_owned();
        assert_eq!(clean, key.replace(line, &stars(line.len())).replace("AbC=", "****"));
        // The end is not on the screen.
        let open = &key[..key.find("AbC=").unwrap()];
        assert!(!redact(open).contains("b3Bl"));
    }

    #[test]
    fn json_strings_at_any_depth() {
        let mut value = serde_json::json!({"a": [{"text": "API_KEY=abcdefgh"}], "n": 3});
        redact_json(&mut value);
        assert_eq!(value, serde_json::json!({"a": [{"text": "API_KEY=********"}], "n": 3}));
    }

    /// `text` pushed `size` characters at a time.
    fn in_pieces(text: &str, size: usize) -> String {
        let mut redactor = Redactor::default();
        let chars: Vec<char> = text.chars().collect();
        let mut out: String =
            chars.chunks(size).map(|piece| redactor.push(&piece.iter().collect::<String>())).collect();
        out.push_str(&redactor.flush());
        out
    }

    #[test]
    fn pieces_give_the_same_as_the_whole() {
        let line = "b3BlbnNzaC1rZXktdjEAAAAABG5vbmU=";
        let text = format!(
            "$ export API_KEY=abcdefgh\r\n$ echo {}\r\npostgres://app:hunter2@db/x\r\nhé \x1b[1mbold\x1b[0m\r\n\
             {{\"password\": \"correct horse\"}}\r\n-----BEGIN {k} KEY-----\r\n{line}\r\n{line}\r\n-----END {k} KEY-----\r\ndone $ ",
            token("ghp_", 36),
            k = "PRIVATE",
        );
        let whole = redact(&text).into_owned();
        assert!(!whole.contains("abcdefgh") && !whole.contains("hunter2") && !whole.contains("b3Bl"));
        assert!(!whole.contains("horse"));
        for size in [1, 2, 3, 7, 16, 100, 1000] {
            assert_eq!(in_pieces(&text, size), whole, "{size} at a time");
        }
    }

    #[test]
    fn ordinary_output_is_not_held_back() {
        let mut redactor = Redactor::default();
        assert_eq!(redactor.push("$ ls -la"), "$ ls -la");
        assert_eq!(redactor.push("\r\nPassword "), "\r\nPassword ");
        assert_eq!(redactor.push("ghp_abc"), "");
        assert_eq!(redactor.push(" x"), "ghp_abc x");
        // A value that never ends still comes out, masked.
        let long = "a1".repeat(HOLD_MAX);
        let out = redactor.push(&format!(" API_KEY={long}"));
        assert!(out.ends_with("***") && !out.contains("a1"));
        assert_eq!(redactor.flush(), "");
    }
}
