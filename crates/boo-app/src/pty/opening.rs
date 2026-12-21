//! Terminals that persist in `boo-server` open on a worker thread. A reattach
//! replays the terminal's whole screen and scrollback, and a spawn waits for
//! the daemon: done on the UI thread, a restored session with many tabs froze
//! the window until the last one was up.

use super::registry::{forget_terminal, set_terminal_id, terminal_id_of};
use super::{wake_with, PtyFrontend, Waker, SCROLLBACK};
use crate::frontend::Frontend;
use boo_core::Id;
use boo_term::{DaemonClient, Session, SpawnOptions, TermSize};

/// A tab whose terminal a worker is opening.
pub(super) struct Pending {
    pub(super) pane: Option<Id>,
    /// Typed into a new shell once it is up (not into a reattached one).
    pub(super) command: Option<String>,
    pub(super) resume_token: Option<String>,
    pub(super) resumable: bool,
    /// Text sent to the tab before its shell was up, in order.
    pub(super) early: Vec<Early>,
}

/// Text that waits for a pending terminal.
pub(super) enum Early {
    Text { text: String, submit: bool },
    Paste(String),
}

/// How a worker got its session.
#[derive(Clone, Copy, PartialEq)]
enum Origin {
    /// Attached to the daemon terminal the tab already had.
    Reattached,
    /// Spawned in the daemon.
    Daemon,
    /// Spawned locally after the daemon refused.
    Local,
}

/// What an open worker sends back; `session` is `None` after a failure.
pub(super) struct Opened {
    tab: Id,
    session: Option<(Session, String, Origin)>,
    /// The tab's daemon terminal was gone, so the registry must forget it.
    stale: bool,
}

/// Everything a worker needs, copied off the frontend.
struct Job {
    tab: Id,
    client: DaemonClient,
    known: Option<String>,
    options: SpawnOptions,
    token: String,
    size: TermSize,
    waker: Option<Waker>,
}

impl Job {
    /// Reattaches to the tab's daemon terminal, else spawns one in the
    /// daemon, else a local one.
    fn run(self) -> Opened {
        let Job { tab, client, known, options, token, size, waker } = self;
        let mut stale = false;
        if let Some(id) = known {
            match Session::attach_daemon(&client, &id, size, SCROLLBACK, wake_with(waker.clone())) {
                // The id doubles as the token, so hooks the shell fires still find the tab.
                Ok(session) => return Opened { tab, session: Some((session, id, Origin::Reattached)), stale },
                Err(_) => stale = true,
            }
        }
        match Session::spawn_in_daemon(&client, &token, options.clone(), SCROLLBACK, wake_with(waker.clone())) {
            Ok(session) => return Opened { tab, session: Some((session, token, Origin::Daemon)), stale },
            Err(error) => eprintln!("boo: persistent terminal failed ({error}); starting a local one"),
        }
        let spawned = match waker {
            Some(waker) => Session::spawn_with_waker(options, SCROLLBACK, move || waker()),
            None => Session::spawn(options, SCROLLBACK),
        };
        Opened { tab, session: spawned.ok().map(|session| (session, token, Origin::Local)), stale }
    }
}

impl PtyFrontend {
    /// Opens the terminal of `tab` on a worker thread; [`Frontend::poll`]
    /// registers it when it is up. Returns false when no worker could start.
    pub(super) fn open_in_background(
        &mut self,
        tab: Id,
        client: DaemonClient,
        options: SpawnOptions,
        token: String,
        pending: Pending,
    ) -> bool {
        let job =
            Job { tab, client, known: terminal_id_of(tab), options, token, size: self.size, waker: self.waker.clone() };
        let (results, waker) = (self.opened.0.clone(), self.poll_waker.clone());
        let worker = std::thread::Builder::new().name("boo-open".to_string()).spawn(move || {
            let started = std::time::Instant::now();
            let opened = job.run();
            boo_core::debug_log!(
                "terminal",
                "tab {} {} in {}ms (at {}ms since start)",
                opened.tab,
                match &opened.session {
                    Some((_, _, Origin::Reattached)) => "reattached",
                    Some((_, _, Origin::Daemon)) => "spawned in boo-server",
                    Some((_, _, Origin::Local)) => "spawned locally",
                    None => "failed to open",
                },
                started.elapsed().as_millis(),
                boo_core::log::since_start()
            );
            let _ = results.send(opened);
            if let Some(waker) = waker {
                waker();
            }
        });
        if worker.is_err() {
            return false;
        }
        self.pending.insert(tab, pending);
        true
    }

    /// Registers the terminals the workers opened. A tab that closed meanwhile
    /// takes its terminal along; a failed one opens again on the next sync.
    pub(super) fn finish_opening(&mut self) {
        let mut registered = false;
        while let Ok(Opened { tab, session, stale }) = self.opened.1.try_recv() {
            let Some(pending) = self.pending.remove(&tab) else {
                if let Some((session, _, _)) = session {
                    session.terminate();
                }
                continue;
            };
            if stale {
                forget_terminal(tab);
            }
            let Some((session, token, origin)) = session else { continue };
            if origin == Origin::Daemon {
                set_terminal_id(tab, token.clone());
            }
            let reattached = origin == Origin::Reattached;
            boo_core::debug_log!("terminal", "tab {tab} registered at {}ms", boo_core::log::since_start());
            let Pending { pane, command, resume_token, resumable, early } = pending;
            self.resumes.started(tab, resume_token, reattached, resumable);
            // A reattached shell already ran its command.
            self.register(tab, pane, session, token, None, command.filter(|_| !reattached));
            registered = true;
            for early in early {
                match early {
                    Early::Text { text, submit } => self.send_text(tab, &text, submit),
                    Early::Paste(text) => self.paste(tab, &text),
                };
            }
        }
        // Output that came before the terminal was registered woke a window that
        // could not draw it, and a session not drawn yet does not wake it again.
        if let Some(waker) = self.waker.as_ref().filter(|_| registered) {
            waker();
        }
    }
}
