//! What the model needs from the UI: terminals, screen text, the container
//! size. A GUI implements [`Frontend`] with real PTYs; [`HeadlessFrontend`]
//! keeps only text buffers so the model and the socket API run without one.

use boo_core::agents::kind::{AgentKind, ShellSyntax};
use boo_core::profile::LaunchSpec;
use boo_core::workspace::Workspace;
use boo_core::{Id, Size};
use boo_ipc::Message;
use boo_term::Session;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// What runs in the foreground of a tab's terminal, by name and command line.
/// Unlike a pid this works for a terminal on another machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForegroundProcess {
    /// The command name (`claude`).
    pub name: String,
    /// The command line, arguments joined by spaces; may be empty.
    pub cmd: String,
    /// The pid on this machine; `None` for a remote terminal, whose pid means nothing here.
    pub pid: Option<i32>,
}

impl ForegroundProcess {
    /// The agent this process is: by its name, else by a program in its first
    /// command-line words (`node /usr/lib/codex`, `env X=1 claude`).
    pub fn agent_kind(&self) -> Option<AgentKind> {
        if let Some(kind) = AgentKind::infer(&self.name, None) {
            return Some(kind);
        }
        self.cmd.split_whitespace().take(3).find_map(|word| {
            let base = word.rsplit('/').next().unwrap_or(word);
            AgentKind::infer(base, None)
        })
    }
}

/// What a terminal reported, for [`Frontend::poll`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    Title {
        tab: Id,
        title: String,
    },
    Cwd {
        tab: Id,
        path: String,
    },
    /// The program reset its title (OSC 2 with no text): back to the folder name.
    TitleReset {
        tab: Id,
    },
    /// The program stored `text` on the clipboard (OSC 52); a GUI copies it.
    Clipboard {
        tab: Id,
        text: String,
    },
    /// A program asked to read the clipboard (OSC 52). A GUI asks the user
    /// and answers with [`Frontend::answer_clipboard_read`]; without one the
    /// read is denied.
    ClipboardRead {
        tab: Id,
    },
    /// The shell integration reported a command starting at the prompt.
    CommandStarted {
        tab: Id,
        command: String,
    },
    /// That command ended; `exit_code` is `None` when the shell sent none.
    CommandEnded {
        tab: Id,
        exit_code: Option<i32>,
    },
    /// The most urgent program status changed (OSC 7501); `None` when none is left.
    ProgramStatus {
        tab: Id,
        status: Option<boo_term::ProgramStatus>,
    },
    /// A program's OSC 7577 resume record changed: the session is saved.
    ProgramResumeChanged {
        tab: Id,
    },
    /// Its program exited: the tab closes.
    Exited {
        tab: Id,
    },
}

/// The UI side of the app, driven by the control commands.
pub trait Frontend: Send {
    /// Starts a terminal in `tab`, running `command` when given.
    fn open_terminal(&mut self, tab: Id, cwd: &str, command: Option<&str>) -> bool;

    /// Stops the terminal of `tab`, if any.
    fn close_terminal(&mut self, tab: Id);

    /// How long a closed tab's terminal stays alive for Undo Close; zero
    /// (the default) stops it at once.
    fn set_close_retention(&mut self, _retention: std::time::Duration) {}

    /// Brings back the terminal of `tab` that [`Frontend::close_terminal`]
    /// kept alive. False when it ran out of time or exited; the tab then
    /// starts a fresh terminal as any other.
    fn revive_terminal(&mut self, _tab: Id) -> bool {
        false
    }

    /// Stops every terminal kept for Undo Close, e.g. on quit.
    fn discard_retired(&mut self) {}

    /// Marks `tabs` as recorded for Undo Close: only their terminals outlive
    /// [`Frontend::close_terminal`]. Others, such as a closed window's,
    /// stop at once.
    fn keep_for_undo(&mut self, _tabs: &[Id]) {}

    /// Whether `tab` has a running terminal.
    fn has_terminal(&self, tab: Id) -> bool;

    /// Whether the terminal of `tab` is still opening off the UI thread. Text
    /// sent to it meanwhile is typed once it is up.
    fn is_opening(&self, _tab: Id) -> bool {
        false
    }

    /// Whether the user typed on the input line of `tab` and did not send it.
    fn has_draft(&self, _tab: Id) -> bool {
        false
    }

    /// Types `text` into the terminal of `tab`; `submit` presses return after it.
    fn send_text(&mut self, tab: Id, text: &str, submit: bool) -> bool;

    /// Pastes `text` into the terminal of `tab`, bracketed when its program
    /// asked for that; the default types it.
    fn paste(&mut self, tab: Id, text: &str) -> bool {
        self.send_text(tab, text, false)
    }

    /// Answers the clipboard read `tab` asked for ([`TerminalEvent::ClipboardRead`]):
    /// `Some(text)` hands the program `text`, `None` denies it with an empty
    /// clipboard, as Ghostty does. Nothing happens when no read is waiting.
    fn answer_clipboard_read(&mut self, _tab: Id, _text: Option<&str>) {}

    /// Screen text of `tab`; `lines` asks for the last lines of scrollback too.
    fn read_screen(&self, tab: Id, lines: Option<usize>) -> Option<String>;

    /// Ids of the tabs with a running terminal.
    fn terminals(&self) -> Vec<Id>;

    /// Starts a terminal in `tab` of `pane` (for its `BOO_PANE_ID`); the
    /// default ignores the pane.
    fn open_terminal_in(&mut self, tab: Id, _pane: Id, cwd: &str, command: Option<&str>) -> bool {
        self.open_terminal(tab, cwd, command)
    }

    /// The process group in the foreground of the tab's terminal.
    fn foreground_pid(&self, _tab: Id) -> Option<i32> {
        None
    }

    /// The program in the foreground of the tab's terminal, by name; the only
    /// foreground info a remote tab has.
    fn foreground_process(&self, _tab: Id) -> Option<ForegroundProcess> {
        None
    }

    /// Runs the saved program (OSC 7577) of each terminal that waits for its
    /// tab to be shown and now is; true when a record changed.
    fn resume_shown(&mut self, _shown: &dyn Fn(Id) -> bool) -> bool {
        false
    }

    /// Whether the tab's own shell holds its foreground; None when unknown.
    fn at_shell(&self, tab: Id) -> Option<bool> {
        Some(self.foreground_pid(tab)? == self.shell_pid(tab)?)
    }

    /// Whether the tab's terminal runs on another machine.
    fn is_remote(&self, _tab: Id) -> bool {
        false
    }

    /// The shell (or program) the tab's terminal started.
    fn shell_pid(&self, _tab: Id) -> Option<i32> {
        None
    }

    /// The tab whose terminal got `token` as its `BOO_TOKEN`.
    fn tab_for_token(&self, _token: &str) -> Option<Id> {
        None
    }

    /// The pane named by the `BOO_PANE_ID` the tab's terminal started with.
    /// It goes stale when the tab moves or an undo reopens it elsewhere.
    fn spawn_pane(&self, _tab: Id) -> Option<Id> {
        None
    }

    /// The emulated session of the tab's terminal, for a UI that draws it.
    fn session(&self, _tab: Id) -> Option<Arc<Session>> {
        None
    }

    /// The program of the app's only tab exited. True when the frontend
    /// quits the app (a window closes with it); false opens a fresh tab.
    fn last_tab_exited(&mut self, _tab: Id) -> bool {
        false
    }

    /// Calls `wake` when a [`poll`](Self::poll) is due before the next tick: a
    /// terminal opened off the UI thread is up and waits to be registered.
    fn set_poll_waker(&mut self, _wake: Arc<dyn Fn() + Send + Sync>) {}

    /// Title and directory changes and exits since the last call.
    fn poll(&mut self) -> Vec<TerminalEvent> {
        Vec::new()
    }

    /// Handles a control command the model doesn't implement (agents,
    /// recipes, `get_view`, …); `None` leaves it to the default reply.
    fn handle_command(&mut self, _cmd: &str, _message: &Message) -> Option<Message> {
        None
    }

    /// Size of the pane container, for pane frames.
    fn container_size(&self) -> Size {
        Size::new(1000.0, 1000.0)
    }

    /// Opens the review of a workspace's changes; false when it can't.
    fn open_review(&mut self, _workspace: &Workspace) -> bool {
        true
    }

    /// The language of the shell new terminals run, for the launch lines typed
    /// into them (agent tasks, helpers, recipes).
    fn shell_syntax(&self) -> ShellSyntax {
        ShellSyntax::of_program(&boo_term::default_shell())
    }

    /// The grid of the tab's terminal as `(cols, rows)`; None when unknown.
    /// With it `get_view` sends `cols`, `rows` and a `hash` per pane.
    fn grid_size(&self, _tab: Id) -> Option<(u16, u16)> {
        None
    }

    /// The tab's visible screen as VT text with its colors and styles, for the `vt` of `get_view` and `get_screen`.
    fn read_styled(&self, _tab: Id) -> Option<String> {
        None
    }

    /// How the next terminal of `tab` starts (a profile's shell, folder and
    /// environment); used by the next [`open_terminal_in`](Self::open_terminal_in).
    fn prepare_launch(&mut self, _tab: Id, _spec: LaunchSpec) {}

    /// Starts or stops copying terminal output for [`take_output`](Self::take_output)
    /// (only while output rules exist).
    fn watch_output(&mut self, _on: bool) {}

    /// Each terminal's output since the last call, and whether some of it was
    /// dropped mid-line.
    fn take_output(&mut self) -> Vec<(Id, Vec<u8>, bool)> {
        Vec::new()
    }

    /// Whether the tab's terminal echoes input; false while a program reads a
    /// password. None when unknown.
    fn echoes(&self, _tab: Id) -> Option<bool> {
        None
    }

    /// Shows `session`, a terminal another part of the app already runs (a
    /// tmux pane), in tab `tab` of pane `pane`.
    fn adopt_session(&mut self, _tab: Id, _pane: Id, _session: Arc<Session>) {}

    /// Puts `text` on the system clipboard.
    fn copy_to_clipboard(&mut self, _text: String) {}
}

/// Terminal output a test hands to [`HeadlessFrontend`], by tab.
pub type OutputFeed = Arc<Mutex<Vec<(Id, Vec<u8>)>>>;

/// A frontend without terminals: text sent to a tab is kept as its screen.
#[derive(Debug, Default)]
pub struct HeadlessFrontend {
    screens: HashMap<Id, String>,
    commands: HashMap<Id, String>,
    /// What [`Frontend::grid_size`] answers for every open tab.
    grid: Option<(u16, u16)>,
    /// Launch specs [`Frontend::prepare_launch`] got, shared with whoever built it.
    launches: Arc<Mutex<HashMap<Id, LaunchSpec>>>,
    /// Output [`Frontend::take_output`] hands out, fed through [`HeadlessFrontend::output_feed`].
    output: OutputFeed,
    /// What [`Frontend::echoes`] answers (default: echo on).
    echo_off: Arc<Mutex<bool>>,
}

impl HeadlessFrontend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reports every open tab with a `cols` x `rows` grid (default: unknown).
    pub fn with_grid(mut self, cols: u16, rows: u16) -> Self {
        self.grid = Some((cols, rows));
        self
    }

    /// The command a tab was started with.
    pub fn command(&self, tab: Id) -> Option<&str> {
        self.commands.get(&tab).map(String::as_str)
    }

    /// The launch specs tabs were prepared with, readable after the frontend moved.
    pub fn launches(&self) -> Arc<Mutex<HashMap<Id, LaunchSpec>>> {
        self.launches.clone()
    }

    /// Push `(tab, bytes)` here to have it come out of [`Frontend::take_output`].
    pub fn output_feed(&self) -> OutputFeed {
        self.output.clone()
    }

    /// Set to `true` to report every terminal with echo off.
    pub fn echo_switch(&self) -> Arc<Mutex<bool>> {
        self.echo_off.clone()
    }
}

impl Frontend for HeadlessFrontend {
    fn terminals(&self) -> Vec<Id> {
        self.screens.keys().copied().collect()
    }

    fn open_terminal(&mut self, tab: Id, _cwd: &str, command: Option<&str>) -> bool {
        self.screens.entry(tab).or_default();
        if let Some(command) = command {
            self.commands.insert(tab, command.to_string());
            self.screens.insert(tab, format!("{command}\n"));
        }
        true
    }

    fn close_terminal(&mut self, tab: Id) {
        self.screens.remove(&tab);
        self.commands.remove(&tab);
    }

    fn has_terminal(&self, tab: Id) -> bool {
        self.screens.contains_key(&tab)
    }

    fn send_text(&mut self, tab: Id, text: &str, submit: bool) -> bool {
        let Some(screen) = self.screens.get_mut(&tab) else { return false };
        screen.push_str(text);
        if submit {
            screen.push('\n');
        }
        true
    }

    fn grid_size(&self, tab: Id) -> Option<(u16, u16)> {
        self.grid.filter(|_| self.screens.contains_key(&tab))
    }

    fn read_screen(&self, tab: Id, lines: Option<usize>) -> Option<String> {
        let screen = self.screens.get(&tab)?;
        let Some(lines) = lines else { return Some(screen.clone()) };
        let all: Vec<&str> = screen.lines().collect();
        let start = all.len().saturating_sub(lines);
        Some(all[start..].join("\n"))
    }

    fn prepare_launch(&mut self, tab: Id, spec: LaunchSpec) {
        self.launches.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(tab, spec);
    }

    fn take_output(&mut self) -> Vec<(Id, Vec<u8>, bool)> {
        let mut feed = self.output.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        feed.drain(..)
            .filter(|(tab, _)| self.screens.contains_key(tab))
            .map(|(tab, bytes)| (tab, bytes, false))
            .collect()
    }

    fn echoes(&self, tab: Id) -> Option<bool> {
        let off = *self.echo_off.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        self.screens.contains_key(&tab).then_some(!off)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_sent_shows_on_screen() {
        let mut frontend = HeadlessFrontend::new();
        let tab = Id::new();
        assert!(!frontend.send_text(tab, "ls", true));
        frontend.open_terminal(tab, "/tmp", None);
        assert!(frontend.send_text(tab, "ls", true));
        assert!(frontend.send_text(tab, "pwd", true));
        assert_eq!(frontend.read_screen(tab, None).as_deref(), Some("ls\npwd\n"));
        assert_eq!(frontend.read_screen(tab, Some(1)).as_deref(), Some("pwd"));
        frontend.close_terminal(tab);
        assert!(!frontend.has_terminal(tab));
    }
}
