//! Text Boo types into a terminal for someone else: a launch command, a crew
//! message, a resume. It goes in the order it was sent, and some of it waits
//! until the terminal is ready, so a later write must not overtake it.

use boo_core::sync::lock;
use boo_term::Session;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The longest a launch command waits for the shell's line editor.
const LAUNCH_WAIT: Duration = Duration::from_secs(1);

/// Polls for readiness start this far apart and back off to [`POLL_MAX`]: a
/// daemon terminal answers each one with a socket round trip.
const POLL_MIN: Duration = Duration::from_millis(10);
const POLL_MAX: Duration = Duration::from_millis(50);

/// Writes to one terminal, in order.
pub(super) struct Writer {
    session: Arc<Session>,
    queue: Arc<Mutex<Queue>>,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// A thread is working through `jobs`.
    draining: bool,
}

struct Job {
    bytes: Bytes,
    /// What the job waits for; with none it waits all of `within`.
    ready: Option<fn(&Session) -> bool>,
    /// The longest the job waits, from when its turn comes.
    within: Duration,
    /// Typed input is held until this job is written.
    holds_input: bool,
}

enum Bytes {
    Raw(Vec<u8>),
    /// Bracketed or not by the program's mode when it goes out, not when it
    /// was queued: a program started by a launch ahead of it may turn it on.
    Paste(String),
}

impl Bytes {
    fn write_to(&self, session: &Session) -> bool {
        match self {
            Bytes::Raw(bytes) => session.write(bytes),
            Bytes::Paste(text) => session.paste(text),
        }
        .is_ok()
    }
}

impl Writer {
    pub(super) fn new(session: Arc<Session>) -> Self {
        Self { session, queue: Arc::default() }
    }

    /// Writes `bytes` now, or after the writes still waiting. False when a
    /// write made now failed.
    pub(super) fn write(&self, bytes: &[u8]) -> bool {
        self.send(Bytes::Raw(bytes.to_vec()))
    }

    /// Pastes `text` now, or after the writes still waiting.
    pub(super) fn paste(&self, text: &str) -> bool {
        self.send(Bytes::Paste(text.to_string()))
    }

    fn send(&self, bytes: Bytes) -> bool {
        let mut queue = lock(&self.queue);
        if queue.draining {
            queue.jobs.push_back(Job { bytes, ready: None, within: Duration::ZERO, holds_input: false });
            return true;
        }
        bytes.write_to(&self.session)
    }

    /// Writes `bytes` once `delay` has passed, after the writes before it.
    pub(super) fn write_after(&self, bytes: Vec<u8>, delay: Duration) {
        self.enqueue(Job { bytes: Bytes::Raw(bytes), ready: None, within: delay, holds_input: false });
    }

    /// Types a launch command once the shell reads input: while the terminal
    /// still echoes, the shell has not started its line editor, and text typed
    /// then shows twice, once echoed and once redrawn. Bracketed paste turned
    /// on also marks the line editor, and costs no daemon round trip. A shell
    /// without a line editor keeps echoing, so the wait ends after
    /// [`LAUNCH_WAIT`]; where echo is unknown (Windows) the command goes at once.
    /// Keys the user types meanwhile go after it, not before.
    pub(super) fn launch(&self, command: &str) {
        // The leading space keeps it out of history.
        let bytes = Bytes::Raw(format!(" {command}\n").into_bytes());
        let ready = |s: &Session| s.bracketed_paste() || s.echoes() != Some(true);
        self.session.hold_input();
        self.enqueue(Job { bytes, ready: Some(ready), within: LAUNCH_WAIT, holds_input: true });
    }

    fn enqueue(&self, job: Job) {
        let mut queue = lock(&self.queue);
        queue.jobs.push_back(job);
        if std::mem::replace(&mut queue.draining, true) {
            return;
        }
        drop(queue);
        let (session, queue) = (Arc::clone(&self.session), Arc::clone(&self.queue));
        std::thread::spawn(move || drain(&session, &queue));
    }
}

fn drain(session: &Session, queue: &Mutex<Queue>) {
    loop {
        let job = {
            let mut queue = lock(queue);
            match queue.jobs.pop_front() {
                Some(job) => job,
                None => {
                    queue.draining = false;
                    return;
                }
            }
        };
        match job.ready {
            None => std::thread::sleep(job.within),
            Some(ready) => {
                let deadline = Instant::now() + job.within;
                let mut pause = POLL_MIN;
                while !ready(session) && Instant::now() < deadline {
                    std::thread::sleep(pause.min(deadline.saturating_duration_since(Instant::now())));
                    pause = (pause * 2).min(POLL_MAX);
                }
            }
        }
        job.bytes.write_to(session);
        if job.holds_input {
            session.release_input();
        }
    }
}
