//! Pseudo-terminal: spawns a program via `portable-pty` (Unix PTY or Windows ConPTY).

use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};

use crate::TermSize;

/// What to run and where.
#[derive(Clone, Debug, Default)]
pub struct SpawnOptions {
    /// Program to run; `None` runs the user's default shell.
    pub program: Option<String>,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    /// Extra environment, applied after `TERM`/`COLORTERM` so it can override them.
    pub env: Vec<(String, String)>,
    pub size: TermSize,
}

/// How the child exited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExitStatus {
    pub code: u32,
    /// Signal name if the child was killed by one (Unix).
    pub signal: Option<String>,
}

impl ExitStatus {
    pub fn success(&self) -> bool {
        self.code == 0 && self.signal.is_none()
    }
}

/// Output of the reader thread. `Exit` is the last event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PtyEvent {
    Output(Vec<u8>),
    Exit(ExitStatus),
}

/// A running child process attached to a pseudo-terminal.
pub struct Pty {
    master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    pid: Option<u32>,
}

/// The user's default shell: `$SHELL` (else `/bin/sh`) on Unix, `COMSPEC` (else `powershell.exe`) on Windows.
pub fn default_shell() -> String {
    let (var, fallback) = if cfg!(windows) { ("COMSPEC", "powershell.exe") } else { ("SHELL", "/bin/sh") };
    std::env::var(var).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| fallback.to_string())
}

fn pty_size(size: TermSize) -> PtySize {
    PtySize { rows: size.rows.max(1), cols: size.cols.max(1), pixel_width: 0, pixel_height: 0 }
}

fn other(err: impl std::fmt::Display) -> io::Error {
    io::Error::other(err.to_string())
}

impl Pty {
    /// Spawns the program. Output and the final exit status arrive on the returned channel.
    pub fn spawn(opts: SpawnOptions) -> io::Result<(Pty, Receiver<PtyEvent>)> {
        let pair = native_pty_system().openpty(pty_size(opts.size)).map_err(other)?;
        let mut cmd = match &opts.program {
            None if opts.args.is_empty() => CommandBuilder::new_default_prog(),
            program => {
                let mut cmd = CommandBuilder::new(program.clone().unwrap_or_else(default_shell));
                cmd.args(&opts.args);
                cmd
            }
        };
        if let Some(cwd) = &opts.cwd {
            cmd.cwd(cwd);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (key, value) in &opts.env {
            cmd.env(key, value);
        }
        let mut child = pair.slave.spawn_command(cmd).map_err(other)?;
        // Close our copy of the slave so the reader sees EOF once the child exits.
        drop(pair.slave);

        let reader = pair.master.try_clone_reader().map_err(other)?;
        let writer = pair.master.take_writer().map_err(other)?;
        let pty = Pty {
            pid: child.process_id(),
            killer: Mutex::new(child.clone_killer()),
            writer: Mutex::new(writer),
            master: Arc::new(Mutex::new(Some(pair.master))),
        };

        let (tx, rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let out = tx.clone();
        #[cfg(windows)]
        let master = Arc::clone(&pty.master);
        thread::Builder::new().name("boo-pty-reader".into()).spawn(move || read_loop(reader, out, done_tx))?;
        thread::Builder::new().name("boo-pty-waiter".into()).spawn(move || {
            let status = match child.wait() {
                Ok(s) => ExitStatus { code: s.exit_code(), signal: s.signal().map(str::to_string) },
                Err(_) => ExitStatus { code: 1, signal: None },
            };
            // Let the reader drain what the child wrote; a grandchild holding the tty must not block the report.
            let _ = done_rx.recv_timeout(Duration::from_millis(500));
            // ConPTY keeps its output pipe open until the pseudoconsole closes.
            #[cfg(windows)]
            if let Ok(mut master) = master.lock() {
                master.take();
            }
            let _ = tx.send(PtyEvent::Exit(status));
        })?;
        Ok((pty, rx))
    }

    /// Writes input bytes to the child.
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let mut writer = self.writer.lock().map_err(other)?;
        writer.write_all(bytes)?;
        writer.flush()
    }

    pub fn resize(&self, size: TermSize) -> io::Result<()> {
        match self.master.lock().map_err(other)?.as_ref() {
            Some(master) => master.resize(pty_size(size)).map_err(other),
            None => Ok(()),
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Whether the terminal echoes typed input; false while a program reads
    /// a password. `None` when unknown (Windows, or the pty closed).
    pub fn echoes(&self) -> Option<bool> {
        #[cfg(unix)]
        {
            let master = self.master.lock().ok()?;
            let fd = master.as_ref()?.as_raw_fd()?;
            // SAFETY: `fd` is the open pty master while the lock is held;
            // tcgetattr only fills the zeroed struct.
            let mut attrs: libc::termios = unsafe { std::mem::zeroed() };
            if unsafe { libc::tcgetattr(fd, &mut attrs) } != 0 {
                return None;
            }
            Some(attrs.c_lflag & libc::ECHO != 0)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// Kills the child. Its exit still arrives as [`PtyEvent::Exit`].
    pub fn kill(&self) -> io::Result<()> {
        self.killer.lock().map_err(other)?.kill()
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.kill();
    }
}

fn read_loop(mut reader: Box<dyn Read + Send>, tx: Sender<PtyEvent>, _done: Sender<()>) {
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if tx.send(PtyEvent::Output(buf[..n].to_vec())).is_err() {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // EIO on Unix once the slave side is closed.
            Err(_) => break,
        }
    }
}
