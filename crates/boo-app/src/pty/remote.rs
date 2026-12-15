//! Terminals of tabs that run on another machine: attach workers, the
//! reconnect loop and the remote shell's spawn options.

use super::PtyFrontend;
#[cfg(unix)]
use super::{
    registry::{remote_spec_of, set_terminal_id, terminal_id_of, RemoteSpec},
    wake_with,
};
#[cfg(unix)]
use super::{LostTab, Waker, SCROLLBACK};
#[cfg(unix)]
use crate::frontend::ForegroundProcess;
#[cfg(unix)]
use boo_core::Id;
#[cfg(unix)]
use boo_term::{DaemonClient, Session, SpawnOptions, TermSize};
#[cfg(unix)]
use std::time::Instant;

/// A remote terminal a worker thread opened, ready to become a [`Terminal`].
#[cfg(unix)]
struct RemoteOpened {
    session: Session,
    token: String,
    host: String,
    client: DaemonClient,
    /// Attached to a terminal the host still ran, rather than spawned anew.
    reattached: bool,
}

/// What an attach worker sends back; `opened` is `None` after a failure.
#[cfg(unix)]
pub(super) struct RemoteAttempt {
    tab: Id,
    opened: Option<RemoteOpened>,
}

impl PtyFrontend {
    /// Starts the terminal of a tab that runs on another machine: reattaches
    /// to its terminal on the host's `boo-server`, or spawns a login shell there
    /// when it has none. The daemon round trips run on a worker thread, so this
    /// returns at once and [`Frontend::poll`] registers the terminal when it is
    /// ready. While the tunnel is down the tab waits in `lost`; nothing is
    /// spawned without a connection.
    #[cfg(unix)]
    pub(super) fn start_remote(&mut self, tab: Id, pane: Option<Id>, spec: &RemoteSpec, command: Option<&str>) -> bool {
        // Idempotent: also brings the tunnel up for a restored session.
        if let Err(error) = crate::remote_hosts::attach(&spec.host) {
            eprintln!("boo: {error}");
            self.lost.remove(&tab);
            return false;
        }
        self.lost.entry(tab).or_insert_with(|| LostTab::new(pane, command.map(str::to_string)));
        self.reattach_lost();
        true
    }

    /// Registers the terminals the workers opened, then starts a worker for
    /// each waiting remote tab whose host is back and whose backoff is over.
    /// Never blocks: the daemon calls happen on the workers.
    #[cfg(unix)]
    pub(super) fn reattach_lost(&mut self) {
        while let Ok(attempt) = self.attempts.1.try_recv() {
            self.finish_attempt(attempt);
        }
        let now = Instant::now();
        let due: Vec<Id> =
            self.lost.iter().filter(|(_, lost)| !lost.in_flight && now >= lost.retry_at).map(|(tab, _)| *tab).collect();
        for tab in due {
            let Some(spec) = remote_spec_of(tab) else {
                self.lost.remove(&tab);
                continue;
            };
            let Some(client) = crate::remote_hosts::client(&spec.host) else { continue };
            let (known, size, waker, results) =
                (terminal_id_of(tab), self.size, self.waker.clone(), self.attempts.0.clone());
            let worker = std::thread::Builder::new().name("boo-remote-attach".to_string()).spawn(move || {
                let opened = connect_remote(&spec, client, known, size, waker.clone());
                let _ = results.send(RemoteAttempt { tab, opened });
                if let Some(waker) = waker {
                    waker();
                }
            });
            if let Some(lost) = self.lost.get_mut(&tab) {
                match worker {
                    Ok(_) => lost.in_flight = true,
                    Err(_) => lost.retry_at = now + crate::remote_hosts::backoff(lost.failures),
                }
            }
        }
    }

    /// Takes a worker's outcome: registers the terminal, or schedules a retry.
    #[cfg(unix)]
    fn finish_attempt(&mut self, attempt: RemoteAttempt) {
        let RemoteAttempt { tab, opened } = attempt;
        let Some(lost) = self.lost.get_mut(&tab) else {
            // The tab closed meanwhile: a shell spawned for it must not outlive it.
            if let Some(opened) = opened.filter(|opened| !opened.reattached) {
                opened.session.terminate();
            }
            return;
        };
        let Some(opened) = opened else {
            lost.in_flight = false;
            lost.retry_at = Instant::now() + crate::remote_hosts::backoff(lost.failures);
            lost.failures = lost.failures.saturating_add(1);
            return;
        };
        let (pane, command) = (lost.pane, lost.command.take());
        let RemoteOpened { session, token, host, client, reattached } = opened;
        if !reattached {
            set_terminal_id(tab, token.clone());
        }
        let session = self.register(tab, pane, session, token, Some((host, client)));
        if let (Some(command), false) = (command, reattached) {
            super::type_launch(session, &command);
        }
    }
}

/// The dim line written into a remote tab's screen when its connection drops.
/// It goes to the emulator only; the remote shell never sees it.
pub(super) fn lost_notice(host: &str) -> String {
    format!("\r\n\x1b[2m[boo: lost the connection to {host}; reconnecting...]\x1b[0m\r\n")
}

/// Opens the terminal of a remote tab on `client`: reattaches to `known` when
/// the host still has it, else spawns a login shell there. Blocks on daemon
/// round trips, so it runs on a worker thread. `None` on a failure to retry.
#[cfg(unix)]
fn connect_remote(
    spec: &RemoteSpec,
    client: DaemonClient,
    known: Option<String>,
    size: TermSize,
    waker: Option<Waker>,
) -> Option<RemoteOpened> {
    let host = spec.host.clone();
    if let Some(id) = known {
        match Session::attach_daemon(&client, &id, size, SCROLLBACK, wake_with(waker.clone())) {
            Ok(session) => return Some(RemoteOpened { session, token: id, host, client, reattached: true }),
            // A transient failure must not orphan a shell that may still run.
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return None,
            Err(_) => {}
        }
    }
    let id = Id::new().to_string();
    let options = remote_spawn_options(spec, size);
    match Session::spawn_in_remote_daemon(&client, &id, options, SCROLLBACK, wake_with(waker)) {
        Ok(session) => Some(RemoteOpened { session, token: id, host, client, reattached: false }),
        Err(error) => {
            eprintln!("boo: cannot start a shell on {}: {error}", spec.host);
            None
        }
    }
}

/// The login shell a remote terminal starts: the host's own `$SHELL`, which its
/// `boo-server` inherited from the SSH session.
#[cfg(unix)]
const REMOTE_SHELL: &str = "exec \"${SHELL:-/bin/sh}\" -l";

/// How a shell starts on another machine: nothing of this machine's
/// environment goes along, only what marks it as a Boo terminal.
#[cfg(unix)]
fn remote_spawn_options(spec: &RemoteSpec, size: TermSize) -> SpawnOptions {
    SpawnOptions {
        program: Some("/bin/sh".to_string()),
        args: vec!["-c".to_string(), REMOTE_SHELL.to_string()],
        cwd: spec.cwd.clone().filter(|cwd| !cwd.is_empty()),
        env: vec![("BOO_TERM".to_string(), "1".to_string())],
        size,
    }
}

/// A remote tab's foreground program from the host listing; the remote pid is
/// left out because it names nothing on this machine.
#[cfg(unix)]
pub(super) fn remote_foreground(
    id: &str,
    lookup: impl FnOnce(&str) -> Option<crate::remote_hosts::Foreground>,
) -> Option<ForegroundProcess> {
    let foreground = lookup(id)?;
    Some(ForegroundProcess { name: foreground.name, cmd: foreground.cmd, pid: None })
}
