//! OSC 7577 program resume: a program running in a terminal reports the
//! command that brings it back, so the terminal can run it again after a
//! restart. Reports are signed with a per-terminal token from the
//! `OSC7577_TOKEN` environment variable.

use base64::alphabet::STANDARD;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use base64::engine::DecodePaddingMode;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const TOKEN_ENV: &str = "OSC7577_TOKEN";

/// How far a report's `time` may be from the terminal's clock.
const TIME_WINDOW_SECS: u64 = 60;

/// The most `argv` elements a report may carry; more is rejected.
const MAX_ARGV: usize = 1024;

const KNOWN_KEYS: [&str; 7] = ["pid", "time", "argv", "cwd", "clear", "need", "mac"];

const BASE64: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// What a report does to the terminal's records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No effect at all: a bad or missing `mac`, a stale `time`, `?`, or a pid no record can have.
    Ignored,
    /// Invalid: remove every record of `pid`.
    Rejected {
        pid: u32,
    },
    Clear {
        pid: u32,
        time: u64,
    },
    Accept {
        pid: u32,
        time: u64,
        argv: Vec<String>,
        cwd: Option<String>,
    },
}

/// A command to resume, as stored in the session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeRecord {
    pub pid: u32,
    pub argv: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The directory came from the report, so a missing one blocks the resume.
    #[serde(default)]
    pub cwd_reported: bool,
    /// The owner's start time, so a reused pid counts as a different process.
    #[serde(default)]
    pub started: u64,
    #[serde(default)]
    pub uid: u32,
    /// When the owner was seen gone; within the grace window it still counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exited: Option<u64>,
}

/// What the session keeps per terminal tab: the token its shell was given
/// and the command to resume, if any.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramResume {
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<ResumeRecord>,
}

/// The hidden `boo` subcommand that runs a resume job file.
pub const RESUME_EXEC: &str = "__resume-exec";

/// What `boo __resume-exec <file>` reads once and deletes: the command to
/// run in place of itself, where, and whether to ask first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeJob {
    pub argv: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The program named the directory, so it must still exist.
    #[serde(default)]
    pub cwd_required: bool,
    #[serde(default)]
    pub ask: bool,
}

/// A fresh random token: 32 characters from the OS random source.
pub fn new_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// The `mac` for `body`, the report text before `:mac=`.
pub fn mac(body: &str, token: &str) -> String {
    let digest =
        Sha256::new().chain_update(body.as_bytes()).chain_update(b":").chain_update(token.as_bytes()).finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Checks one report body (the text after `7577;`). `last_time` gives the
/// time of the last accepted report for a pid.
pub fn verify(body: &str, token: &str, now: u64, last_time: impl Fn(u32) -> Option<u64>) -> Verdict {
    let Some((signed, given)) = body.rsplit_once(":mac=") else {
        return Verdict::Ignored;
    };
    if given != mac(signed, token) {
        return Verdict::Ignored;
    }
    let pairs: Vec<Option<(&str, &str)>> = signed.split(':').map(|pair| pair.split_once('=')).collect();
    let field = |name: &str| pairs.iter().flatten().find(|(key, _)| *key == name).map(|(_, value)| *value);
    let Some(time) = field("time").and_then(number) else {
        return Verdict::Ignored;
    };
    if now.abs_diff(time) > TIME_WINDOW_SECS {
        return Verdict::Ignored;
    }
    let pid =
        field("pid").and_then(number).and_then(|pid| u32::try_from(pid).ok()).filter(|pid| *pid <= i32::MAX as u32);
    if pid.and_then(&last_time).is_some_and(|last| time < last) {
        return Verdict::Ignored;
    }
    let Some(pid) = pid else {
        return Verdict::Ignored;
    };
    let reject = Verdict::Rejected { pid };
    let mut seen = Vec::new();
    for pair in &pairs {
        let Some((key, value)) = pair else { return reject };
        if !valid_key(key) || !value.bytes().all(is_value_byte) || seen.contains(key) {
            return reject;
        }
        seen.push(*key);
    }
    if let Some(need) = field("need") {
        if need.split(',').any(|key| !KNOWN_KEYS.contains(&key)) {
            return reject;
        }
    }
    match (field("argv"), field("clear")) {
        (None, Some("1")) => Verdict::Clear { pid, time },
        (Some(argv), None) => match (decode_argv(argv), field("cwd").map(decode_cwd)) {
            (Some(argv), None) => Verdict::Accept { pid, time, argv, cwd: None },
            (Some(argv), Some(Some(cwd))) => Verdict::Accept { pid, time, argv, cwd: Some(cwd) },
            _ => reject,
        },
        _ => reject,
    }
}

/// The command as one line a user can read, quoted like a POSIX shell.
pub fn display_command(argv: &[String]) -> String {
    argv.iter().map(|arg| quote(arg)).collect::<Vec<_>>().join(" ")
}

fn quote(arg: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c);
    if !arg.is_empty() && arg.chars().all(plain) {
        return arg.to_string();
    }
    crate::agents::kind::ShellSyntax::Posix.quote(arg)
}

/// `key := [a-z]+`
fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase())
}

/// `value := [A-Za-z0-9_.,+/=-]*`
fn is_value_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b)
}

fn number(text: &str) -> Option<u64> {
    let digits = text.as_bytes();
    (digits.first().is_some_and(|d| (b'1'..=b'9').contains(d)) && digits.iter().all(u8::is_ascii_digit))
        .then(|| text.parse().ok())
        .flatten()
}

fn decode_text(text: &str) -> Option<String> {
    let bytes = BASE64.decode(text).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    (!text.chars().any(char::is_control)).then_some(text)
}

fn decode_argv(value: &str) -> Option<Vec<String>> {
    let argv = value.split(',').map(decode_text).collect::<Option<Vec<_>>>()?;
    let program = argv.first()?;
    let usable =
        program.starts_with('/') || (!program.is_empty() && !program.contains('/') && !program.starts_with('-'));
    (usable && argv.len() <= MAX_ARGV).then_some(argv)
}

fn decode_cwd(value: &str) -> Option<String> {
    decode_text(value).filter(|cwd| cwd.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "dummy-token-replace-me";
    const NOW: u64 = 1_795_543_200;

    fn b64(text: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(text)
    }

    fn signed(body: &str) -> String {
        format!("{body}:mac={}", mac(body, TOKEN))
    }

    fn check(body: &str) -> Verdict {
        verify(&signed(body), TOKEN, NOW, |_| None)
    }

    #[test]
    fn mac_matches_the_spec_vector() {
        assert_eq!(
            mac("pid=74877:time=1795543200:clear=1", TOKEN),
            "c30603369f98fef581a4098be889175b0c74f0641e49f8b25f4326cb38f97c93"
        );
        assert_eq!(check("pid=74877:time=1795543200:clear=1"), Verdict::Clear { pid: 74877, time: NOW });
    }

    #[test]
    fn accepts_argv_and_cwd() {
        let body = format!("pid=9:time={NOW}:argv={},{},:cwd={}", b64("nvim"), b64("a b"), b64("/tmp"));
        assert_eq!(
            check(&body),
            Verdict::Accept {
                pid: 9,
                time: NOW,
                argv: vec!["nvim".into(), "a b".into(), String::new()],
                cwd: Some("/tmp".into())
            }
        );
        let unpadded = format!("pid=9:time={NOW}:argv={}", b64("vi").trim_end_matches('='));
        assert!(matches!(check(&unpadded), Verdict::Accept { .. }));
        let unknown = format!("pid=9:time={NOW}:later=x:argv={}", b64("vi"));
        assert!(matches!(check(&unknown), Verdict::Accept { .. }));
    }

    #[test]
    fn ignores_bad_mac_and_time() {
        let body = format!("pid=9:time={NOW}:clear=1");
        assert_eq!(verify(&body, TOKEN, NOW, |_| None), Verdict::Ignored);
        assert_eq!(verify(&format!("{body}:mac=00"), TOKEN, NOW, |_| None), Verdict::Ignored);
        assert_eq!(verify(&format!("{}:need=x", signed(&body)), TOKEN, NOW, |_| None), Verdict::Ignored);
        assert_eq!(verify(&signed(&body), "other-token-replace-me", NOW, |_| None), Verdict::Ignored);
        assert_eq!(verify(&signed(&body), TOKEN, NOW + 61, |_| None), Verdict::Ignored);
        assert_eq!(verify(&signed(&body), TOKEN, NOW, |_| Some(NOW + 1)), Verdict::Ignored);
        assert_eq!(verify(&signed(&body), TOKEN, NOW, |_| Some(NOW)), Verdict::Clear { pid: 9, time: NOW });
        assert_eq!(check("pid=9:clear=1"), Verdict::Ignored);
        assert_eq!(verify("?", TOKEN, NOW, |_| None), Verdict::Ignored);
        let upper = format!("{body}:mac={}", mac(&body, TOKEN).to_uppercase());
        assert_eq!(verify(&upper, TOKEN, NOW, |_| None), Verdict::Ignored, "mac is lowercase hex");
    }

    #[test]
    fn rejects_invalid_reports() {
        let rejected = Verdict::Rejected { pid: 9 };
        for body in [
            format!("pid=9:time={NOW}"),
            format!("pid=9:time={NOW}:argv="),
            format!("pid=9:time={NOW}:argv={}", b64("./run.sh")),
            format!("pid=9:time={NOW}:argv={}", b64("-x")),
            format!("pid=9:time={NOW}:argv={}", b64("a\x07")),
            format!("pid=9:time={NOW}:argv=Zm9=v"),
            format!("pid=9:time={NOW}:argv={}:clear=1", b64("vi")),
            format!("pid=9:time={NOW}:argv={}:cwd={}", b64("vi"), b64("project")),
            format!("pid=9:time={NOW}:argv={}:need=later", b64("vi")),
            format!("pid=9:time={NOW}:clear=1:clear=1"),
            format!("pid=9:time={NOW}:clear"),
            format!("pid=9:time={NOW}:Later=x:clear=1"),
            format!("pid=9:time={NOW}:later=a b:clear=1"),
            format!("pid=9:time={NOW}:later=~:clear=1"),
        ] {
            assert_eq!(check(&body), rejected, "{body}");
        }
        assert_eq!(check(&format!("pid=09:time={NOW}:clear=1")), Verdict::Ignored);
        assert_eq!(check(&format!("pid=99999999999:time={NOW}:clear=1")), Verdict::Ignored);
    }

    #[test]
    fn tokens_and_display() {
        assert_eq!(display_command(&["vi".into(), "a b".into(), "it's".into()]), "vi 'a b' 'it'\\''s'");
    }
}
