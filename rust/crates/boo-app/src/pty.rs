//! A [`Frontend`] with real terminals: each terminal tab runs a shell in a
//! [`boo_term::Session`], with the environment Swift's terminals get
//! (`BOO_SOCK`, `BOO_TERM`, `BOO_PANE_ID`, `BOO_TAB_ID`, `BOO_TOKEN`).

use crate::frontend::{Frontend, TerminalEvent};
use boo_core::agents::kind::ShellSyntax;
use boo_core::profile::LaunchSpec;
use boo_core::rule_engine::OutputBuffer;
use boo_core::Id;
use boo_term::{default_shell, CellView, Color, Flags, NamedColor, Session, SpawnOptions, TermEvent, TermSize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Runs on a session's reader thread after new output or its exit, e.g.
/// to redraw a window.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Lines of scrollback each terminal keeps.
pub const SCROLLBACK: usize = 10_000;

/// Variables a terminal must not inherit from the process that started Boo
/// (Swift's `TerminalEnvironment`): Boo sets its own.
pub const STRIPPED_ENV: &[&str] =
    &["BOO_SHELL_INTEGRATION", "BOO_TERM", "BOO_PANE_ID", "BOO_TAB_ID", "BOO_TOKEN", "BOO_AGENT"];

struct Terminal {
    session: Arc<Session>,
    token: String,
    /// The pane the shell's `BOO_PANE_ID` names; stale once the tab lives elsewhere.
    pane: Option<Id>,
    /// Output copied for the output rules while [`PtyFrontend::watch_output`] is on.
    output: Arc<Mutex<OutputBuffer>>,
}

/// Terminals as pseudo-terminal sessions, read through their emulated screen.
pub struct PtyFrontend {
    terminals: HashMap<Id, Terminal>,
    socket: Option<PathBuf>,
    shell: Option<String>,
    size: TermSize,
    waker: Option<Waker>,
    /// How the next terminal of a tab starts (its profile).
    launches: HashMap<Id, LaunchSpec>,
    /// Whether output is copied for the output rules.
    watching: Arc<AtomicBool>,
    /// Terminals of closed tabs, kept alive until their deadline so Undo
    /// Close can bring them back. They are invisible to every other method.
    retired: HashMap<Id, (Terminal, Instant)>,
    /// How long a closed tab's terminal lives on; zero kills it at once.
    retention: Duration,
    /// Tabs recorded for Undo Close; only these are retired on close.
    undoable: HashSet<Id>,
}

impl PtyFrontend {
    /// Terminals whose `BOO_SOCK` is `socket`.
    pub fn new(socket: Option<PathBuf>) -> Self {
        Self {
            terminals: HashMap::new(),
            socket,
            shell: None,
            size: TermSize::default(),
            waker: None,
            launches: HashMap::new(),
            watching: Arc::new(AtomicBool::new(false)),
            retired: HashMap::new(),
            retention: Duration::ZERO,
            undoable: HashSet::new(),
        }
    }

    /// Runs `shell` instead of the user's default shell.
    pub fn with_shell(mut self, shell: impl Into<String>) -> Self {
        self.shell = Some(shell.into());
        self
    }

    /// Calls `waker` after each terminal's output and exit.
    pub fn with_waker(mut self, waker: Waker) -> Self {
        self.waker = Some(waker);
        self
    }

    /// The grid size new terminals start with.
    pub fn set_size(&mut self, size: TermSize) {
        self.size = size;
    }

    fn environment(&self, tab: Id, pane: Option<Id>, token: &str) -> Vec<(String, String)> {
        let mut env = vec![
            ("BOO_TERM".to_string(), "1".to_string()),
            ("BOO_TAB_ID".to_string(), tab.to_string()),
            ("BOO_TOKEN".to_string(), token.to_string()),
        ];
        if let Some(pane) = pane {
            env.push(("BOO_PANE_ID".to_string(), pane.to_string()));
        }
        if let Some(socket) = &self.socket {
            env.push(("BOO_SOCK".to_string(), socket.to_string_lossy().into_owned()));
        }
        env
    }

    /// The program, its arguments and environment: on Unix the shell runs
    /// through `env -u … NAME=VALUE … shell`, so inherited Boo variables are
    /// gone before Boo's own are set (`env` execs the shell, so the pid stays
    /// the shell's). A profile's `program` runs through `/bin/sh -c` instead
    /// of the shell, like Swift's `LaunchSpec.program`.
    fn program(
        &self,
        env: Vec<(String, String)>,
        launch: Option<&str>,
    ) -> (Option<String>, Vec<String>, Vec<(String, String)>) {
        let shell = self.shell.clone();
        let launch = launch.filter(|program| !program.trim().is_empty());
        if cfg!(unix) {
            let mut args = Vec::new();
            for name in STRIPPED_ENV {
                args.push("-u".to_string());
                args.push((*name).to_string());
            }
            args.extend(env.into_iter().map(|(name, value)| format!("{name}={value}")));
            match launch {
                Some(program) => args.extend(["/bin/sh".to_string(), "-c".to_string(), program.to_string()]),
                None => args.push(shell.unwrap_or_else(default_shell)),
            }
            (Some("/usr/bin/env".to_string()), args, Vec::new())
        } else {
            (shell, Vec::new(), env)
        }
    }
}

impl PtyFrontend {
    fn start(&mut self, tab: Id, pane: Option<Id>, cwd: &str, command: Option<&str>) -> bool {
        if self.terminals.contains_key(&tab) {
            return true;
        }
        // A fresh shell replaces whatever waited for an undo.
        self.retired.remove(&tab);
        let launch = self.launches.remove(&tab).unwrap_or_default();
        let token = Id::new().to_string();
        // The profile's variables come first so Boo's own win (`env` keeps the last).
        let mut env: Vec<(String, String)> = launch
            .env
            .iter()
            .filter(|(name, _)| !name.starts_with("BOO_"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        env.extend(self.environment(tab, pane, &token));
        let (program, args, env) = self.program(env, launch.program.as_deref());
        let cwd = launch.cwd.as_deref().filter(|cwd| !cwd.is_empty()).unwrap_or(cwd);
        let cwd = Some(cwd.to_string()).filter(|cwd| std::path::Path::new(cwd).is_dir());
        let options = SpawnOptions { program, args, cwd, env, size: self.size };
        let spawned = match self.waker.clone() {
            Some(waker) => Session::spawn_with_waker(options, SCROLLBACK, move || waker()),
            None => Session::spawn(options, SCROLLBACK),
        };
        let Ok(session) = spawned else { return false };
        // Typed like Swift's `ShellCommand.hidden`: the space keeps it out of history.
        // A profile's command only runs when the caller asked for none.
        let typed = command.map(str::to_string).or(launch.command.filter(|command| !command.is_empty()));
        if let Some(command) = typed {
            let _ = session.write(format!(" {command}\n").as_bytes());
        }
        let output = Arc::new(Mutex::new(OutputBuffer::default()));
        let (sink, watching) = (Arc::clone(&output), Arc::clone(&self.watching));
        session.set_output_tap(Some(Box::new(move |bytes: &[u8]| {
            if watching.load(Ordering::Relaxed) {
                sink.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(bytes);
            }
        })));
        self.terminals.insert(tab, Terminal { session: Arc::new(session), token, pane, output });
        true
    }
}

impl Frontend for PtyFrontend {
    fn open_terminal(&mut self, tab: Id, cwd: &str, command: Option<&str>) -> bool {
        self.start(tab, None, cwd, command)
    }

    fn shell_syntax(&self) -> ShellSyntax {
        ShellSyntax::of_program(&self.shell.clone().unwrap_or_else(default_shell))
    }

    fn open_terminal_in(&mut self, tab: Id, pane: Id, cwd: &str, command: Option<&str>) -> bool {
        self.start(tab, Some(pane), cwd, command)
    }

    fn close_terminal(&mut self, tab: Id) {
        let undoable = self.undoable.remove(&tab);
        let Some(terminal) = self.terminals.remove(&tab) else { return };
        if !undoable || self.retention.is_zero() || terminal.session.exit_status().is_some() {
            // Dropping the session kills its program.
            return;
        }
        // Nobody reads its output while it waits.
        terminal.output.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
        self.retired.insert(tab, (terminal, Instant::now() + self.retention));
    }

    fn set_close_retention(&mut self, retention: Duration) {
        self.retention = retention;
    }

    fn revive_terminal(&mut self, tab: Id) -> bool {
        if self.terminals.contains_key(&tab) {
            return true;
        }
        let Some((terminal, deadline)) = self.retired.remove(&tab) else { return false };
        if Instant::now() >= deadline || terminal.session.exit_status().is_some() {
            return false;
        }
        self.terminals.insert(tab, terminal);
        true
    }

    fn discard_retired(&mut self) {
        self.retired.clear();
        self.undoable.clear();
    }

    fn keep_for_undo(&mut self, tabs: &[Id]) {
        self.undoable.extend(tabs.iter().copied());
    }

    fn has_terminal(&self, tab: Id) -> bool {
        self.terminals.contains_key(&tab)
    }

    fn send_text(&mut self, tab: Id, text: &str, submit: bool) -> bool {
        let Some(terminal) = self.terminals.get(&tab) else { return false };
        let mut bytes = text.to_string();
        if submit {
            bytes.push('\r');
        }
        terminal.session.write(bytes.as_bytes()).is_ok()
    }

    fn paste(&mut self, tab: Id, text: &str) -> bool {
        self.terminals.get(&tab).is_some_and(|terminal| terminal.session.paste(text).is_ok())
    }

    /// The visible screen without trailing blank lines; `lines` keeps the
    /// last lines of it.
    fn read_screen(&self, tab: Id, lines: Option<usize>) -> Option<String> {
        let text = self.terminals.get(&tab)?.session.read_text();
        let mut all: Vec<&str> = text.lines().map(str::trim_end).collect();
        while all.last().is_some_and(|line| line.is_empty()) {
            all.pop();
        }
        let start = lines.map_or(0, |lines| all.len().saturating_sub(lines));
        Some(all[start..].join("\n"))
    }

    fn terminals(&self) -> Vec<Id> {
        self.terminals.keys().copied().collect()
    }

    fn grid_size(&self, tab: Id) -> Option<(u16, u16)> {
        let terminal = self.terminals.get(&tab)?.session.terminal();
        let size = terminal.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).size();
        Some((size.cols, size.rows))
    }

    fn read_styled(&self, tab: Id) -> Option<String> {
        let terminal = self.terminals.get(&tab)?.session.terminal();
        let terminal = terminal.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        Some(styled_screen(terminal.cells()))
    }

    fn foreground_pid(&self, tab: Id) -> Option<i32> {
        foreground_group(self.shell_pid(tab)?)
    }

    fn shell_pid(&self, tab: Id) -> Option<i32> {
        self.terminals.get(&tab)?.session.pid().and_then(|pid| i32::try_from(pid).ok())
    }

    fn session(&self, tab: Id) -> Option<Arc<Session>> {
        self.terminals.get(&tab).map(|terminal| Arc::clone(&terminal.session))
    }

    fn tab_for_token(&self, token: &str) -> Option<Id> {
        self.terminals.iter().find(|(_, terminal)| terminal.token == token).map(|(tab, _)| *tab)
    }

    fn spawn_pane(&self, tab: Id) -> Option<Id> {
        self.terminals.get(&tab).and_then(|terminal| terminal.pane)
    }

    fn prepare_launch(&mut self, tab: Id, spec: LaunchSpec) {
        self.launches.insert(tab, spec);
    }

    fn watch_output(&mut self, on: bool) {
        if self.watching.swap(on, Ordering::Relaxed) && !on {
            for terminal in self.terminals.values() {
                terminal.output.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
            }
        }
    }

    fn take_output(&mut self) -> Vec<(Id, Vec<u8>, bool)> {
        let mut out = Vec::new();
        for (tab, terminal) in &self.terminals {
            let mut buffer = terminal.output.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if !buffer.is_empty() {
                let (bytes, dropped) = buffer.take();
                out.push((*tab, bytes, dropped));
            }
        }
        out
    }

    fn echoes(&self, tab: Id) -> Option<bool> {
        self.terminals.get(&tab)?.session.echoes()
    }

    fn poll(&mut self) -> Vec<TerminalEvent> {
        let mut events = Vec::new();
        // Retired shells that ended or ran out of time die quietly.
        let now = Instant::now();
        self.retired.retain(|_, (terminal, deadline)| now < *deadline && terminal.session.exit_status().is_none());
        let mut exited = Vec::new();
        for (tab, terminal) in &self.terminals {
            for event in terminal.session.drain_events() {
                match event {
                    TermEvent::Title(Some(title)) => events.push(TerminalEvent::Title { tab: *tab, title }),
                    TermEvent::Title(None) => events.push(TerminalEvent::TitleReset { tab: *tab }),
                    TermEvent::Cwd(path) => events.push(TerminalEvent::Cwd { tab: *tab, path }),
                    TermEvent::ClipboardStore(_, text) => events.push(TerminalEvent::Clipboard { tab: *tab, text }),
                    TermEvent::CommandStart(command) => {
                        events.push(TerminalEvent::CommandStarted { tab: *tab, command })
                    }
                    TermEvent::CommandEnd(exit_code) => {
                        events.push(TerminalEvent::CommandEnded { tab: *tab, exit_code })
                    }
                    _ => {}
                }
            }
            if terminal.session.exit_status().is_some() {
                exited.push(*tab);
            }
        }
        for tab in exited {
            self.terminals.remove(&tab);
            events.push(TerminalEvent::Exited { tab });
        }
        events
    }
}

/// The foreground process group of the terminal `pid` runs on.
#[cfg(target_os = "linux")]
fn foreground_group(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Fields after the command's closing paren: state ppid pgrp session tty_nr tpgid.
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(5)?.parse().ok().filter(|group: &i32| *group > 0)
}

#[cfg(target_os = "macos")]
fn foreground_group(pid: i32) -> Option<i32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a writable proc_bsdinfo of `size` bytes.
    let written = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size)
    };
    if written != size {
        return None;
    }
    i32::try_from(info.e_tpgid).ok().filter(|group| *group > 0)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn foreground_group(_pid: i32) -> Option<i32> {
    None
}

/// The visible screen as VT text: rows joined by CR LF, an SGR sequence
/// wherever the colors or styles change, trailing blanks and blank rows
/// dropped, and a reset at the end.
pub fn styled_screen(cells: impl Iterator<Item = CellView>) -> String {
    let mut rows: Vec<Vec<CellView>> = Vec::new();
    for cell in cells {
        if cell.row >= rows.len() {
            rows.resize_with(cell.row + 1, Vec::new);
        }
        rows[cell.row].push(cell);
    }
    let blank = |cell: &CellView| cell.c == ' ' && sgr(cell) == sgr_default();
    for row in &mut rows {
        while row.last().is_some_and(blank) {
            row.pop();
        }
    }
    while rows.last().is_some_and(Vec::is_empty) {
        rows.pop();
    }
    let mut out = String::new();
    let mut current = sgr_default();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push_str("\r\n");
        }
        for cell in row {
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let style = sgr(cell);
            if style != current {
                out.push_str(&format!("\x1b[{style}m"));
                current = style;
            }
            out.push(cell.c);
            out.extend(&cell.zerowidth);
        }
    }
    out.push_str("\x1b[0m");
    out
}

fn sgr_default() -> String {
    "0".to_string()
}

/// The SGR parameters that draw `cell`, from a reset.
fn sgr(cell: &CellView) -> String {
    let mut parts = vec!["0".to_string()];
    for (flag, code) in [
        (Flags::BOLD, "1"),
        (Flags::DIM, "2"),
        (Flags::ITALIC, "3"),
        (Flags::UNDERLINE, "4"),
        (Flags::INVERSE, "7"),
        (Flags::HIDDEN, "8"),
        (Flags::STRIKEOUT, "9"),
    ] {
        if cell.flags.contains(flag) {
            parts.push(code.to_string());
        }
    }
    parts.extend(sgr_color(cell.fg, 30));
    parts.extend(sgr_color(cell.bg, 40));
    parts.join(";")
}

/// `base` 30 sets the foreground, 40 the background; default colors set nothing.
fn sgr_color(color: Color, base: u16) -> Option<String> {
    match color {
        Color::Named(named) => {
            let index = named as usize;
            match index {
                0..=7 => Some((base + index as u16).to_string()),
                8..=15 => Some((base + 60 + index as u16 - 8).to_string()),
                _ => dim_base(named).map(|index| (base + index).to_string()),
            }
        }
        Color::Indexed(index) => Some(format!("{};5;{index}", base + 8)),
        Color::Spec(rgb) => Some(format!("{};2;{};{};{}", base + 8, rgb.r, rgb.g, rgb.b)),
    }
}

/// The normal color a dim named color darkens.
fn dim_base(named: NamedColor) -> Option<u16> {
    let index = match named {
        NamedColor::DimBlack => 0,
        NamedColor::DimRed => 1,
        NamedColor::DimGreen => 2,
        NamedColor::DimYellow => 3,
        NamedColor::DimBlue => 4,
        NamedColor::DimMagenta => 5,
        NamedColor::DimCyan => 6,
        NamedColor::DimWhite => 7,
        _ => return None,
    };
    Some(index)
}
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(frontend: &PtyFrontend, tab: Id, pred: impl Fn(&str) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if frontend.read_screen(tab, None).is_some_and(|screen| pred(&screen)) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn command_output_shows_on_screen() {
        let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
        let tab = Id::new();
        assert!(frontend.open_terminal_in(tab, Id::new(), "/tmp", Some("printf 'h%s\\n' i")));
        assert!(frontend.has_terminal(tab));
        let shown = wait_for(&frontend, tab, |screen| {
            // A prompt drawn late can share the line (root gets "# hi" on Linux).
            screen.lines().any(|line| line.trim_end().ends_with("hi"))
        });
        assert!(shown, "screen: {:?}", frontend.read_screen(tab, None));
        assert!(frontend.shell_pid(tab).is_some());
        frontend.close_terminal(tab);
        assert!(!frontend.has_terminal(tab));
    }

    #[test]
    fn terminals_get_boo_variables() {
        let mut frontend = PtyFrontend::new(Some("/tmp/boo-test.sock".into())).with_shell("/bin/sh");
        let tab = Id::new();
        let pane = Id::new();
        frontend.open_terminal_in(tab, pane, "/tmp", None);
        frontend.send_text(tab, "echo \"[$BOO_TERM|$BOO_TAB_ID|$BOO_PANE_ID|$BOO_SOCK]\"", true);
        let expected = format!("[1|{tab}|{pane}|/tmp/boo-test.sock]");
        // The line is longer than the 80 columns, so it wraps.
        let shown = wait_for(&frontend, tab, |screen| screen.replace('\n', "").contains(&expected));
        assert!(shown, "screen: {:?}", frontend.read_screen(tab, None));
        let token = frontend.terminals[&tab].token.clone();
        assert_eq!(frontend.tab_for_token(&token), Some(tab));
        assert_eq!(frontend.spawn_pane(tab), Some(pane));
    }

    #[test]
    fn shell_integration_reports_commands_not_titles() {
        let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
        let tab = Id::new();
        let script = r"printf '\033]2;BOO_CMD:cmd_start;make\007\033]2;BOO_CMD:cmd_end;1\007'; exit 0";
        frontend.open_terminal_in(tab, Id::new(), "/tmp", Some(script));
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut events = Vec::new();
        while Instant::now() < deadline && !events.contains(&TerminalEvent::Exited { tab }) {
            events.extend(frontend.poll());
            std::thread::sleep(Duration::from_millis(20));
        }
        let started = TerminalEvent::CommandStarted { tab, command: "make".into() };
        let ended = TerminalEvent::CommandEnded { tab, exit_code: Some(1) };
        assert!(events.contains(&started) && events.contains(&ended), "{events:?}");
        assert!(!events.iter().any(|event| matches!(event, TerminalEvent::Title { .. })));
    }

    #[test]
    fn an_exited_shell_is_reported_once() {
        let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
        let tab = Id::new();
        frontend.open_terminal_in(tab, Id::new(), "/tmp", Some("exit 0"));
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut events = Vec::new();
        while Instant::now() < deadline && !events.contains(&TerminalEvent::Exited { tab }) {
            events.extend(frontend.poll());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(events.contains(&TerminalEvent::Exited { tab }));
        assert!(!frontend.has_terminal(tab));
        assert!(frontend.poll().is_empty());
    }

    #[test]
    fn a_closed_terminal_lives_on_until_revived_or_reaped() {
        let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
        frontend.set_close_retention(Duration::from_secs(60));
        let (kept, expired) = (Id::new(), Id::new());
        assert!(frontend.open_terminal_in(kept, Id::new(), "/tmp", Some("printf kept")));
        assert!(frontend.open_terminal_in(expired, Id::new(), "/tmp", None));
        let pid = frontend.shell_pid(kept).unwrap();
        frontend.keep_for_undo(&[kept, expired]);
        frontend.close_terminal(kept);
        // Retired: hidden from every lookup, so a sync does not close it again.
        assert!(!frontend.has_terminal(kept));
        assert!(!frontend.terminals().contains(&kept));
        assert!(frontend.session(kept).is_none());
        assert!(frontend.poll().is_empty());
        assert!(frontend.revive_terminal(kept));
        assert_eq!(frontend.shell_pid(kept), Some(pid), "the same process");
        assert!(wait_for(&frontend, kept, |screen| screen.contains("kept")));
        assert!(!frontend.revive_terminal(Id::new()));

        // A zero window drops the terminal at once; an elapsed one reaps it.
        frontend.set_close_retention(Duration::from_millis(1));
        frontend.close_terminal(expired);
        std::thread::sleep(Duration::from_millis(20));
        frontend.poll();
        assert!(!frontend.revive_terminal(expired));
        frontend.set_close_retention(Duration::ZERO);
        frontend.keep_for_undo(&[kept]);
        frontend.close_terminal(kept);
        assert!(!frontend.revive_terminal(kept));
    }

    #[test]
    fn discarding_retired_terminals_forgets_them() {
        let mut frontend = PtyFrontend::new(None).with_shell("/bin/sh");
        frontend.set_close_retention(Duration::from_secs(60));
        let tab = Id::new();
        assert!(frontend.open_terminal_in(tab, Id::new(), "/tmp", None));
        frontend.keep_for_undo(&[tab]);
        frontend.close_terminal(tab);
        frontend.discard_retired();
        assert!(!frontend.revive_terminal(tab));
    }

    fn cell(row: usize, col: usize, c: char, fg: Color, flags: Flags) -> CellView {
        CellView {
            row,
            col,
            c,
            fg,
            bg: Color::Named(NamedColor::Background),
            flags,
            zerowidth: Vec::new(),
            selected: false,
        }
    }

    #[test]
    fn styled_screen_writes_sgr_on_style_changes() {
        let plain = Color::Named(NamedColor::Foreground);
        let cells = vec![
            cell(0, 0, 'a', plain, Flags::empty()),
            cell(0, 1, 'b', Color::Named(NamedColor::Red), Flags::BOLD),
            cell(0, 2, ' ', plain, Flags::empty()),
            cell(1, 0, 'c', Color::Spec(boo_term::Rgb { r: 1, g: 2, b: 3 }), Flags::empty()),
            cell(1, 1, 'd', Color::Indexed(200), Flags::empty()),
            cell(2, 0, ' ', plain, Flags::empty()),
        ];
        assert_eq!(styled_screen(cells.into_iter()), "a\x1b[0;1;31mb\r\n\x1b[0;38;2;1;2;3mc\x1b[0;38;5;200md\x1b[0m");
    }
}
