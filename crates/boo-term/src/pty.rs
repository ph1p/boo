//! Pseudo-terminal: spawns a program via `portable-pty` (Unix PTY or Windows ConPTY).

use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver};
use std::sync::Mutex;

use boo_server::spawn::{self, SharedMaster};
use portable_pty::{ChildKiller, CommandBuilder, PtySize};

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
    master: SharedMaster,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    pid: Option<u32>,
}

/// The user's default shell: `$SHELL` (else `/bin/sh`) on Unix. On Windows
/// PowerShell 7 (`pwsh.exe`) when it is on `PATH`, else Windows PowerShell.
/// `COMSPEC` is ignored there: it always names cmd.exe.
pub fn default_shell() -> String {
    if cfg!(windows) {
        static SHELL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        return SHELL.get_or_init(|| windows_shell(std::env::var_os("PATH").as_deref())).clone();
    }
    std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".to_string())
}

/// `pwsh.exe` when a folder on `path` holds it, else `powershell.exe`.
fn windows_shell(path: Option<&std::ffi::OsStr>) -> String {
    let pwsh =
        path.into_iter().flat_map(std::env::split_paths).map(|dir| dir.join("pwsh.exe")).find(|exe| exe.is_file());
    match pwsh {
        Some(_) => "pwsh.exe".to_string(),
        None => "powershell.exe".to_string(),
    }
}

/// The flag that starts `shell` as a login shell on macOS, as Terminal and
/// Ghostty do: an app opened from the Finder gets launchd's bare `PATH`, and
/// only a login shell runs `/etc/zprofile` (`path_helper`) and `~/.zprofile`
/// (Homebrew). `None` elsewhere and for shells without a known `-l`.
pub fn login_flag(shell: &str) -> Option<&'static str> {
    const LOGIN_SHELLS: &[&str] = &["zsh", "bash", "sh", "fish", "ksh", "dash", "nu"];
    let name = std::path::Path::new(shell).file_name()?.to_str()?;
    (cfg!(target_os = "macos") && LOGIN_SHELLS.contains(&name)).then_some("-l")
}

fn pty_size(size: TermSize) -> PtySize {
    spawn::pty_size(size.cols, size.rows)
}

fn other(err: impl std::fmt::Display) -> io::Error {
    io::Error::other(err.to_string())
}

impl Pty {
    /// Spawns the program. Output and the final exit status arrive on the returned channel.
    pub fn spawn(opts: SpawnOptions) -> io::Result<(Pty, Receiver<PtyEvent>)> {
        let cmd = match &opts.program {
            None if opts.args.is_empty() => CommandBuilder::new_default_prog(),
            program => {
                let mut cmd = CommandBuilder::new(program.clone().unwrap_or_else(default_shell));
                cmd.args(&opts.args);
                cmd
            }
        };
        let (spawned, pending) = spawn::open(cmd, opts.cwd.as_deref(), &opts.env, opts.size.cols, opts.size.rows)?;
        let pty = Pty {
            pid: spawned.pid,
            killer: Mutex::new(spawned.killer),
            writer: Mutex::new(spawned.writer),
            master: spawned.master,
        };

        let (tx, rx) = mpsc::channel();
        let exit_tx = tx.clone();
        pending.start(
            move |bytes| tx.send(PtyEvent::Output(bytes.to_vec())).is_ok(),
            move |code, signal| {
                let _ = exit_tx.send(PtyEvent::Exit(ExitStatus { code, signal }));
            },
        )?;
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
            // `fd` stays open while the lock is held.
            spawn::echo_of(fd)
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

#[cfg(test)]
mod tests {
    use super::{login_flag, windows_shell};

    #[test]
    fn known_shells_log_in_on_macos_only() {
        let flag = cfg!(target_os = "macos").then_some("-l");
        assert_eq!(login_flag("/bin/zsh"), flag);
        assert_eq!(login_flag("/opt/homebrew/bin/fish"), flag);
        assert_eq!(login_flag("/usr/bin/elvish"), None);
        assert_eq!(login_flag(""), None);
    }

    #[test]
    fn windows_prefers_powershell_7() {
        let dir = std::env::temp_dir().join(format!("boo-shell-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = std::env::join_paths([&dir]).expect("path");
        assert_eq!(windows_shell(Some(&path)), "powershell.exe");
        assert_eq!(windows_shell(None), "powershell.exe");
        std::fs::write(dir.join("pwsh.exe"), b"").expect("write");
        assert_eq!(windows_shell(Some(&path)), "pwsh.exe");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
