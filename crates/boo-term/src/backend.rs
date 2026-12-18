//! Where a session's program runs: in this process ([`Pty`]) or in the
//! background `boo-server` server, which keeps it alive across app restarts.

use std::io;
#[cfg(unix)]
use std::sync::mpsc::Receiver;

use crate::pty::{ExitStatus, Pty, PtyEvent};

#[cfg(unix)]
use boo_server::client::Event as DaemonEvent;
#[cfg(unix)]
pub use boo_server::client::{connect_or_start, Client as DaemonClient};

use crate::TermSize;

/// What the reader thread of a session consumes.
pub(crate) enum Feed {
    Output(Vec<u8>),
    /// Output the program wrote before this session attached: fed to the
    /// emulator only, so it answers no queries and trips no rules.
    #[cfg_attr(not(unix), allow(dead_code))]
    Replay(Vec<u8>),
    Exit(ExitStatus),
}

pub(crate) type Feeds = Box<dyn Iterator<Item = Feed> + Send>;

pub(crate) fn local_feeds(rx: std::sync::mpsc::Receiver<PtyEvent>) -> Feeds {
    Box::new(rx.into_iter().map(|event| match event {
        PtyEvent::Output(bytes) => Feed::Output(bytes),
        PtyEvent::Exit(status) => Feed::Exit(status),
    }))
}

/// A terminal living in the daemon. Dropping detaches; the program runs on.
#[cfg(unix)]
pub(crate) struct Daemon {
    pub client: DaemonClient,
    pub id: String,
    pub pid: u32,
}

#[cfg(unix)]
impl Drop for Daemon {
    fn drop(&mut self) {
        self.client.detach(&self.id);
    }
}

#[cfg(unix)]
struct DaemonFeed {
    replay: Option<Feed>,
    rx: Receiver<DaemonEvent>,
}

#[cfg(unix)]
impl Iterator for DaemonFeed {
    type Item = Feed;

    fn next(&mut self) -> Option<Feed> {
        if let Some(first) = self.replay.take() {
            return Some(first);
        }
        Some(match self.rx.recv() {
            Ok(DaemonEvent::Output(bytes)) => Feed::Output(bytes),
            Ok(DaemonEvent::Exited { code, signal }) => Feed::Exit(ExitStatus { code, signal }),
            // The daemon is gone and took the program with it.
            Ok(DaemonEvent::Disconnected) | Err(_) => Feed::Exit(ExitStatus { code: 1, signal: None }),
        })
    }
}

/// Feeds for a daemon terminal: `replay` first (when not empty), then live events.
#[cfg(unix)]
pub(crate) fn daemon_feeds(replay: Vec<u8>, quiet: bool, rx: Receiver<DaemonEvent>) -> Feeds {
    let first = match (replay.is_empty(), quiet) {
        (true, _) => None,
        (false, true) => Some(Feed::Replay(replay)),
        (false, false) => Some(Feed::Output(replay)),
    };
    Box::new(DaemonFeed { replay: first, rx })
}

/// A terminal whose program runs elsewhere and reaches Boo through
/// another channel, such as a tmux pane in control mode. Boo feeds its output
/// with [`crate::VirtualFeed`].
pub trait VirtualPty: Send + Sync {
    /// Input for the program.
    fn write(&self, bytes: &[u8]) -> io::Result<()>;
    /// The screen changed size.
    fn resize(&self, size: TermSize);
    /// The terminal was closed for good: end the program.
    fn close(&self);
}

pub(crate) enum Backend {
    Local(Pty),
    Virtual(std::sync::Arc<dyn VirtualPty>),
    #[cfg(unix)]
    Daemon(Daemon),
}

impl Backend {
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Backend::Local(pty) => pty.write(bytes),
            Backend::Virtual(v) => v.write(bytes),
            #[cfg(unix)]
            Backend::Daemon(d) => d.client.input(&d.id, bytes),
        }
    }

    pub fn resize(&self, size: TermSize) -> io::Result<()> {
        match self {
            Backend::Local(pty) => pty.resize(size),
            Backend::Virtual(v) => {
                v.resize(size);
                Ok(())
            }
            #[cfg(unix)]
            Backend::Daemon(d) => d.client.resize(&d.id, size.cols.max(1), size.rows.max(1)),
        }
    }

    pub fn pid(&self) -> Option<u32> {
        match self {
            Backend::Local(pty) => pty.pid(),
            Backend::Virtual(_) => None,
            #[cfg(unix)]
            Backend::Daemon(d) => Some(d.pid),
        }
    }

    pub fn echoes(&self) -> Option<bool> {
        match self {
            Backend::Local(pty) => pty.echoes(),
            Backend::Virtual(_) => None,
            #[cfg(unix)]
            Backend::Daemon(d) => match d.client.query(&d.id).ok()?.echo {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            },
        }
    }

    pub fn kill(&self) -> io::Result<()> {
        match self {
            Backend::Local(pty) => pty.kill(),
            Backend::Virtual(v) => {
                v.close();
                Ok(())
            }
            #[cfg(unix)]
            Backend::Daemon(d) => d.client.kill(&d.id, 0),
        }
    }

    pub fn terminal_id(&self) -> Option<&str> {
        match self {
            Backend::Local(_) | Backend::Virtual(_) => None,
            #[cfg(unix)]
            Backend::Daemon(d) => Some(&d.id),
        }
    }

    pub fn local(&self) -> Option<&Pty> {
        match self {
            Backend::Local(pty) => Some(pty),
            Backend::Virtual(_) => None,
            #[cfg(unix)]
            Backend::Daemon(_) => None,
        }
    }
}
