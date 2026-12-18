//! Starting a program on a PTY, shared by the daemon and by `boo-term`'s
//! in-process `Pty`: environment, size clamp, a reader thread and a waiter
//! thread that reports the exit after the output drained.
//!
//! Two steps, so the caller can build its own state from the [`Spawned`]
//! parts before any output or exit callback can run: [`open`] starts the
//! child, [`Pending::start`] then starts the threads.

use std::io::{self, Read, Write};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use portable_pty::{native_pty_system, Child, ChildKiller, CommandBuilder, MasterPty, PtySize};

/// How long the exit report waits for the reader to drain: a grandchild
/// holding the tty must not block it.
const DRAIN: Duration = Duration::from_millis(500);

/// The master side, shared with the waiter thread. It is `None` once closed
/// (ConPTY keeps its output pipe open until the pseudoconsole closes).
pub type SharedMaster = Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>;

/// A running child on a PTY.
pub struct Spawned {
    pub master: SharedMaster,
    pub writer: Box<dyn Write + Send>,
    pub killer: Box<dyn ChildKiller + Send + Sync>,
    pub pid: Option<u32>,
    /// The (clamped) size the PTY opened with.
    pub size: PtySize,
}

/// The reader and waiter threads of a [`Spawned`] child, not started yet.
pub struct Pending {
    reader: Box<dyn Read + Send>,
    child: Box<dyn Child + Send + Sync>,
    #[cfg(windows)]
    master: SharedMaster,
}

/// A PTY size of at least 1x1.
pub fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize { rows: rows.max(1), cols: cols.max(1), pixel_width: 0, pixel_height: 0 }
}

fn other(err: impl std::fmt::Display) -> io::Error {
    io::Error::other(err.to_string())
}

/// Spawns `cmd` on a new PTY of `cols` x `rows`. `TERM`/`COLORTERM` are set
/// first, then `env`, so `env` can override them.
pub fn open(
    mut cmd: CommandBuilder,
    cwd: Option<&str>,
    env: &[(String, String)],
    cols: u16,
    rows: u16,
) -> io::Result<(Spawned, Pending)> {
    let size = pty_size(cols, rows);
    let pair = native_pty_system().openpty(size).map_err(other)?;
    if let Some(cwd) = cwd {
        cmd.cwd(cwd);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    for (key, value) in env {
        cmd.env(key, value);
    }
    let child = pair.slave.spawn_command(cmd).map_err(other)?;
    // Our copy of the slave must go, or the reader never sees EOF.
    drop(pair.slave);

    let reader = pair.master.try_clone_reader().map_err(other)?;
    let writer = pair.master.take_writer().map_err(other)?;
    let master: SharedMaster = Arc::new(Mutex::new(Some(pair.master)));
    let spawned =
        Spawned { pid: child.process_id(), killer: child.clone_killer(), writer, master: Arc::clone(&master), size };
    Ok((
        spawned,
        Pending {
            reader,
            child,
            #[cfg(windows)]
            master,
        },
    ))
}

impl Pending {
    /// Starts the threads. `on_output` gets each chunk the child writes on
    /// the reader thread; it returns `false` to stop reading. `on_exit` runs
    /// once on the waiter thread with the exit code and signal name, after
    /// the output drained.
    pub fn start(
        self,
        mut on_output: impl FnMut(&[u8]) -> bool + Send + 'static,
        on_exit: impl FnOnce(u32, Option<String>) + Send + 'static,
    ) -> io::Result<()> {
        let Pending {
            mut reader,
            mut child,
            #[cfg(windows)]
            master,
        } = self;
        let (done_tx, done_rx) = mpsc::channel::<()>();
        thread::Builder::new().name("pty-read".into()).spawn(move || {
            let _done = done_tx;
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if !on_output(&buf[..n]) {
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    // EIO on Unix once the slave side is closed.
                    Err(_) => break,
                }
            }
        })?;
        thread::Builder::new().name("pty-wait".into()).spawn(move || {
            let (code, signal) = match child.wait() {
                Ok(s) => (s.exit_code(), s.signal().map(str::to_string)),
                Err(_) => (1, None),
            };
            let _ = done_rx.recv_timeout(DRAIN);
            #[cfg(windows)]
            if let Ok(mut master) = master.lock() {
                master.take();
            }
            on_exit(code, signal);
        })?;
        Ok(())
    }
}

/// Whether the terminal behind master `fd` echoes typed input (false while a
/// program reads a password). `None` when unknown. The caller keeps `fd`
/// open for the call.
#[cfg(unix)]
pub fn echo_of(fd: std::os::fd::RawFd) -> Option<bool> {
    // SAFETY: tcgetattr only fills the zeroed struct; `fd` is open per the contract.
    let mut attrs: libc::termios = unsafe { std::mem::zeroed() };
    (unsafe { libc::tcgetattr(fd, &mut attrs) } == 0).then_some(attrs.c_lflag & libc::ECHO != 0)
}

/// Whether the terminal echoes typed input; always unknown off Unix.
#[cfg(not(unix))]
pub fn echo_of(_fd: i32) -> Option<bool> {
    None
}
