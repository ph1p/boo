//! Terminal layer for Boo frontends: a cross-platform PTY ([`Pty`]), an
//! terminal emulator ([`Terminal`], over `alacritty_terminal` or libghostty-vt)
//! and a [`Session`] tying both.

mod backend;
mod control_mode;
mod program_status;
mod pty;
mod session;
pub mod style;
mod terminal;

pub use backend::VirtualPty;
#[cfg(unix)]
pub use backend::{connect_or_start, DaemonClient};
pub use control_mode::{ControlScanner, Scanned};
pub use program_status::{BlockedKind, ProgramState, ProgramStatus};
pub use pty::{default_shell, login_flag, ExitStatus, Pty, PtyEvent, SpawnOptions};
pub use session::{
    paste_bytes, ControlEvent, ControlSink, Milestone, MilestoneSink, OutputTap, Session, Tap, TapEvent, VirtualFeed,
};
pub use terminal::{
    CellView, Clipboard, Color, CommandAbove, CursorShape, CursorStyle, FailedBlock, Flags, KeyMods, Modes, PromptEdit,
    Rgb, SelectionKind, Side, TermEvent, TermKey, Terminal, WIDE_SPACER,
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
