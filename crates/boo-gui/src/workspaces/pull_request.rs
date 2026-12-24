//! The pull request of a workspace's branch, asked from the GitHub CLI
//! (`gh pr view`). Snapshots run every refresh, so a lookup only reads a
//! cache; one background thread asks for what is missing or old. Without
//! `gh`, a login or a GitHub remote there is simply no pull request.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use boo_plugin::process;
use boo_plugin::style::Icon;
use serde_json::Value;

/// How long an answer stays fresh while the workspace is on screen.
const TTL: Duration = Duration::from_secs(120);
/// An answer nobody looked at for this long is dropped.
const KEEP: Duration = Duration::from_secs(15 * 60);
const TIMEOUT: Duration = Duration::from_secs(20);
const FIELDS: &str = "number,title,url,state,isDraft,reviewDecision,statusCheckRollup";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    Draft,
    Merged,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checks {
    /// The pull request has no checks.
    None,
    Running,
    Passed,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review {
    /// Nobody has to review, or nobody has yet.
    Open,
    Approved,
    ChangesRequested,
}

/// What a pull request's icon says, most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Bad,
    Waiting,
    Good,
    Quiet,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: State,
    pub checks: Checks,
    pub review: Review,
}

impl PullRequest {
    /// Reads the reply of `gh pr view --json`.
    fn parse(reply: &str) -> Option<Self> {
        let reply: Value = serde_json::from_str(reply).ok()?;
        let text = |key: &str| reply.get(key).and_then(Value::as_str).unwrap_or_default();
        let url = text("url");
        if !url.starts_with("https://") {
            return None;
        }
        let draft = reply.get("isDraft").and_then(Value::as_bool).unwrap_or(false);
        let checks = reply.get("statusCheckRollup").and_then(Value::as_array);
        Some(Self {
            number: reply.get("number")?.as_u64()?,
            title: text("title").to_string(),
            url: url.to_string(),
            state: match text("state") {
                "MERGED" => State::Merged,
                "CLOSED" => State::Closed,
                _ if draft => State::Draft,
                _ => State::Open,
            },
            checks: checks.map_or(Checks::None, |checks| Checks::of(checks)),
            review: match text("reviewDecision") {
                "APPROVED" => Review::Approved,
                "CHANGES_REQUESTED" => Review::ChangesRequested,
                _ => Review::Open,
            },
        })
    }

    pub fn icon(&self) -> Icon {
        if self.state == State::Merged {
            Icon::GitMerge
        } else {
            Icon::GitPullRequest
        }
    }

    pub fn tone(&self) -> Tone {
        match (self.state, self.checks, self.review) {
            (State::Merged | State::Closed, ..) => Tone::Quiet,
            (_, Checks::Failed, _) | (_, _, Review::ChangesRequested) => Tone::Bad,
            (_, Checks::Running, _) => Tone::Waiting,
            (State::Draft, ..) => Tone::Quiet,
            (_, Checks::Passed, _) | (_, _, Review::Approved) => Tone::Good,
            _ => Tone::Quiet,
        }
    }

    /// Its state in words: "Draft, checks failed".
    pub fn status(&self) -> String {
        let state = match self.state {
            State::Open => "Open",
            State::Draft => "Draft",
            State::Merged => return "Merged".into(),
            State::Closed => return "Closed".into(),
        };
        let checks = match self.checks {
            Checks::None => None,
            Checks::Running => Some("checks running"),
            Checks::Passed => Some("checks passed"),
            Checks::Failed => Some("checks failed"),
        };
        let review = match self.review {
            Review::Open => None,
            Review::Approved => Some("approved"),
            Review::ChangesRequested => Some("changes requested"),
        };
        [Some(state), checks, review].into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

impl Checks {
    /// One failure outranks a running check, which outranks a pass. Skipped
    /// and neutral checks count as passed, as on GitHub.
    fn of(checks: &[Value]) -> Self {
        let mut all = Self::None;
        for check in checks {
            let text = |key: &str| check.get(key).and_then(Value::as_str).unwrap_or_default();
            // A check run has a status and a conclusion, a commit status
            // only a state.
            let result = match (text("state"), text("status")) {
                ("", "COMPLETED") => text("conclusion"),
                ("", _) => "PENDING",
                (state, _) => state,
            };
            match result {
                "SUCCESS" | "SKIPPED" | "NEUTRAL" => {
                    if all == Self::None {
                        all = Self::Passed;
                    }
                }
                "PENDING" | "EXPECTED" | "STALE" => all = Self::Running,
                _ => return Self::Failed,
            }
        }
        all
    }
}

/// A folder and the branch it is on.
type Key = (String, String);

struct Entry {
    found: Option<PullRequest>,
    /// When it was last asked for; None while the first question waits.
    asked: Option<Instant>,
    /// It is in the queue, or being asked right now.
    queued: bool,
    seen: Instant,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<Key, Entry>,
    queue: VecDeque<Key>,
    /// The thread that empties the queue runs.
    working: bool,
}

impl Cache {
    /// What is known about `key`, queueing the question when it is due.
    fn read(&mut self, key: Key, now: Instant) -> Option<PullRequest> {
        let entry =
            self.entries.entry(key.clone()).or_insert(Entry { found: None, asked: None, queued: false, seen: now });
        entry.seen = now;
        let due = entry.asked.is_none_or(|asked| now.duration_since(asked) >= TTL);
        if due && !entry.queued {
            entry.queued = true;
            self.queue.push_back(key);
        }
        entry.found.clone()
    }

    /// The next question. None ends the thread, and drops old entries.
    fn next(&mut self, now: Instant) -> Option<Key> {
        let next = self.queue.pop_front();
        if next.is_none() {
            self.working = false;
            self.entries.retain(|_, entry| now.duration_since(entry.seen) < KEEP);
        }
        next
    }

    /// Stores an answer; None keeps the last one (offline, say). True when
    /// it changed what is shown.
    fn store(&mut self, key: &Key, answer: Option<Option<PullRequest>>, now: Instant) -> bool {
        let Some(entry) = self.entries.get_mut(key) else { return false };
        entry.queued = false;
        entry.asked = Some(now);
        match answer {
            Some(found) if found != entry.found => {
                entry.found = found;
                true
            }
            _ => false,
        }
    }
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn cache() -> MutexGuard<'static, Option<Cache>> {
    CACHE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The pull request of `branch` in `folder`, as last heard. `wake` redraws
/// the window when a later answer differs. A repository's main branch has
/// none, so it is never asked for.
pub fn lookup(folder: &str, branch: &str, wake: impl Fn() + Send + 'static) -> Option<PullRequest> {
    // Tests never reach for the network.
    if cfg!(test) || matches!(branch, "main" | "master") {
        return None;
    }
    let mut guard = cache();
    let cache = guard.get_or_insert_with(Cache::default);
    let found = cache.read((folder.to_string(), branch.to_string()), Instant::now());
    if !cache.queue.is_empty() && !cache.working {
        cache.working = std::thread::Builder::new().name("boo-pull-requests".into()).spawn(move || work(&wake)).is_ok();
    }
    found
}

/// Answers the queue, one question at a time.
fn work(wake: &dyn Fn()) {
    let installed = process::exists("gh");
    loop {
        let key = cache().as_mut().and_then(|cache| cache.next(Instant::now()));
        let Some(key) = key else { return };
        let answer = if installed { ask(&key.0, &key.1) } else { Some(None) };
        let changed = cache().as_mut().is_some_and(|cache| cache.store(&key, answer, Instant::now()));
        if changed {
            wake();
        }
    }
}

/// `Some(None)` when the branch has no pull request, None when `gh` could
/// not tell.
fn ask(folder: &str, branch: &str) -> Option<Option<PullRequest>> {
    let folder = Path::new(folder);
    let env = [("GH_PROMPT_DISABLED", "1"), ("GH_NO_UPDATE_NOTIFIER", "1")];
    let reply = process::run_env("gh", &["pr", "view", "--json", FIELDS], Some(folder), &env, TIMEOUT).ok()?;
    // `gh` answers for the branch checked out when it ran.
    if boo_core::git_head::branch_at(folder).as_deref() != Some(branch) {
        return None;
    }
    if reply.success() {
        return PullRequest::parse(&reply.stdout).map(Some);
    }
    reply.stderr.contains("no pull requests found").then_some(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(state: &str, draft: bool, review: &str, checks: &str) -> PullRequest {
        let json = format!(
            r#"{{"number":7,"title":"Add login","url":"https://github.com/a/b/pull/7","state":"{state}",
                "isDraft":{draft},"reviewDecision":"{review}","statusCheckRollup":[{checks}]}}"#
        );
        PullRequest::parse(&json).unwrap()
    }

    const PASS: &str = r#"{"status":"COMPLETED","conclusion":"SUCCESS"}"#;
    const SKIP: &str = r#"{"status":"COMPLETED","conclusion":"SKIPPED"}"#;
    const RUN: &str = r#"{"status":"IN_PROGRESS","conclusion":""}"#;
    const FAIL: &str = r#"{"status":"COMPLETED","conclusion":"TIMED_OUT"}"#;
    const STATUS: &str = r#"{"state":"PENDING"}"#;

    #[test]
    fn a_reply_becomes_a_status_and_a_tone() {
        let none = reply("OPEN", false, "", "");
        assert_eq!((none.status().as_str(), none.tone()), ("Open", Tone::Quiet));
        let passed = reply("OPEN", false, "APPROVED", &format!("{SKIP},{PASS}"));
        assert_eq!((passed.status().as_str(), passed.tone()), ("Open, checks passed, approved", Tone::Good));
        let running = reply("OPEN", true, "", &format!("{PASS},{STATUS},{PASS}"));
        assert_eq!((running.status().as_str(), running.tone()), ("Draft, checks running", Tone::Waiting));
        let failed = reply("OPEN", false, "REVIEW_REQUIRED", &format!("{RUN},{FAIL},{RUN}"));
        assert_eq!((failed.status().as_str(), failed.tone()), ("Open, checks failed", Tone::Bad));
        let changes = reply("OPEN", false, "CHANGES_REQUESTED", PASS);
        assert_eq!(changes.tone(), Tone::Bad);
        let merged = reply("MERGED", false, "APPROVED", FAIL);
        assert_eq!((merged.status().as_str(), merged.tone()), ("Merged", Tone::Quiet));
        assert_eq!(merged.icon(), Icon::GitMerge);
        assert_eq!(PullRequest::parse("no"), None);
        assert_eq!(PullRequest::parse(r#"{"number":1,"url":"file:///etc/passwd"}"#), None);
    }

    #[test]
    fn a_branch_is_asked_once_until_the_answer_is_old() {
        let mut cache = Cache::default();
        let key: Key = ("/repo".into(), "feat/x".into());
        let start = Instant::now();
        assert_eq!(cache.read(key.clone(), start), None);
        assert_eq!(cache.read(key.clone(), start), None);
        assert_eq!(cache.next(start), Some(key.clone()));
        assert_eq!(cache.queue.len(), 0);
        // While it is being asked, it is not queued again.
        cache.read(key.clone(), start);
        assert_eq!(cache.next(start), None);

        let found = reply("OPEN", false, "", PASS);
        assert!(cache.store(&key, Some(Some(found.clone())), start));
        assert!(!cache.store(&key, Some(Some(found.clone())), start));
        assert_eq!(cache.read(key.clone(), start), Some(found.clone()));
        assert_eq!(cache.next(start), None);

        // Old: asked again, and kept when `gh` cannot tell.
        let later = start + TTL;
        assert_eq!(cache.read(key.clone(), later), Some(found.clone()));
        assert_eq!(cache.next(later), Some(key.clone()));
        assert!(!cache.store(&key, None, later));
        assert_eq!(cache.read(key.clone(), later), Some(found));
        assert!(cache.store(&key, Some(None), later));

        // Nobody looks at it any more.
        assert_eq!(cache.next(later + KEEP), None);
        assert!(cache.entries.is_empty());
    }
}
