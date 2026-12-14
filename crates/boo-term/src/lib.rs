//! Terminal layer for Boo frontends: a cross-platform PTY ([`Pty`]), an
//! terminal emulator ([`Terminal`], over `alacritty_terminal` or libghostty-vt)
//! and a [`Session`] tying both.

mod backend;
mod program_status;
mod pty;
mod session;
pub mod style;
mod terminal;

#[cfg(unix)]
pub use backend::{connect_or_start, DaemonClient};
pub use program_status::{BlockedKind, ProgramState, ProgramStatus};
pub use pty::{default_shell, login_flag, ExitStatus, Pty, PtyEvent, SpawnOptions};
pub use session::{paste_bytes, OutputTap, Session, Tap, TapEvent};
pub use terminal::{
    CellView, Clipboard, Color, CursorShape, CursorStyle, FailedBlock, Flags, KeyMods, Modes, PromptEdit, Rgb,
    SelectionKind, Side, TermEvent, TermKey, Terminal, WIDE_SPACER,
};

/// Terminal grid size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TermSize {
    pub cols: u16,
    pub rows: u16,
}

impl TermSize {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self { cols, rows }
    }
}

impl Default for TermSize {
    fn default() -> Self {
        Self { cols: 80, rows: 24 }
    }
}
