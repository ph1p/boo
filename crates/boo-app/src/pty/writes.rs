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
    bytes: Vec<u8>,
    ready: fn(&Session) -> bool,
    /// The longest the job waits for `ready`, from when its turn comes.
    within: Duration,
}

impl Writer {
    pub(super) fn new(session: Arc<Session>) -> Self {
        Self { session, queue: Arc::default() }
    }

    /// Writes `bytes` now, or after the writes still waiting. False when a
    /// write made now failed.
    pub(super) fn write(&self, bytes: &[u8]) -> bool {
        let mut queue = lock(&self.queue);
        if queue.draining {
            queue.jobs.push_back(Job { bytes: bytes.to_vec(), ready: |_| true, within: Duration::ZERO });
            return true;
        }
        self.session.write(bytes).is_ok()
    }

    /// Writes `bytes` once `ready` holds or `within` has passed, after the
    /// writes before it.
    pub(super) fn write_when(&self, bytes: Vec<u8>, ready: fn(&Session) -> bool, within: Duration) {
        let mut queue = lock(&self.queue);
        queue.jobs.push_back(Job { bytes, ready, within });
        if std::mem::replace(&mut queue.draining, true) {
            return;
        }
        drop(queue);
        let (session, queue) = (Arc::clone(&self.session), Arc::clone(&self.queue));
        std::thread::spawn(move || drain(&session, &queue));
    }

    /// Writes `bytes` once `delay` has passed, after the writes before it.
    pub(super) fn write_after(&self, bytes: Vec<u8>, delay: Duration) {
        self.write_when(bytes, |_| false, delay);
    }

    /// Types a launch command once the shell reads input: while the terminal
    /// still echoes, the shell has not started its line editor, and text typed
    /// then shows twice, once echoed and once redrawn. A shell without a line
    /// editor keeps echoing, so the wait ends after [`LAUNCH_WAIT`]; where echo
    /// is unknown (Windows) the command goes at once.
    pub(super) fn launch(&self, command: &str) {
        // The leading space keeps it out of history.
        self.write_when(format!(" {command}\n").into_bytes(), |s| s.echoes() != Some(true), LAUNCH_WAIT);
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
        let deadline = Instant::now() + job.within;
        let mut pause = POLL_MIN;
        while !(job.ready)(session) && Instant::now() < deadline {
            std::thread::sleep(pause.min(deadline.saturating_duration_since(Instant::now())));
            pause = (pause * 2).min(POLL_MAX);
        }
        let _ = session.write(&job.bytes);
    }
}
