//! Child processes that never open a console window.
//!
//! `boo-gui.exe` is a Windows GUI program with no console. Windows gives every
//! console program it starts (git, ssh, cmd, ...) a fresh console window, which
//! flashes up and closes again. [`command`] sets `CREATE_NO_WINDOW` to stop
//! that. On macOS and Linux it is plain [`Command::new`].
//!
//! Use it for every background process. Only a console program whose child
//! must share its console (the `boo` CLI running a program in the foreground)
//! uses [`Command::new`].

use std::ffi::OsStr;
use std::process::Command;

/// `CREATE_NO_WINDOW` from `winbase.h`.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// [`Command::new`] for a process that runs without a console window.
#[allow(clippy::disallowed_methods)]
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    hide_window(&mut command);
    command
}

/// Starts `command` without a console window, for one built elsewhere.
pub fn hide_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[cfg(test)]
mod tests {
    #[test]
    fn runs_the_program() {
        let program = if cfg!(windows) { "cmd" } else { "sh" };
        let flag = if cfg!(windows) { "/C" } else { "-c" };
        let output = super::command(program).args([flag, "echo boo"]).output().expect("spawn");
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "boo");
    }
}
