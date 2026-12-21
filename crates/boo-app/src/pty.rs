//! A [`Frontend`] with real terminals: each terminal tab runs a shell in a
//! [`boo_term::Session`], with the environment Swift's terminals get
//! (`BOO_SOCK`, `BOO_TERM`, `BOO_PANE_ID`, `BOO_TAB_ID`, `BOO_TOKEN`).

use crate::frontend::{ForegroundProcess, Frontend, TerminalEvent};
use boo_core::agents::kind::ShellSyntax;
use boo_core::profile::LaunchSpec;
use boo_core::rule_engine::OutputBuffer;
use boo_core::sync::lock;
use boo_core::Id;
#[cfg(unix)]
use boo_term::DaemonClient;
use boo_term::{default_shell, login_flag, Session, SpawnOptions, TermEvent, TermSize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(unix)]
mod opening;
mod process;
mod registry;
mod remote;
mod screen;
#[cfg(all(test, unix))]
mod tests;
mod writes;

use boo_server::fgproc::foreground_group;
#[cfg(unix)]
use process::{orphans, REAP_GRACE};
#[cfg(unix)]
use registry::remote_spec_of;
use registry::terminal_id_of;
pub(crate) use registry::{
    forget_terminal, set_program_resume, set_remote_spec, set_terminal_id, with_resume, RemoteSpec,
};
pub use registry::{has_resume_record, program_resumes, remote_hosts, terminal_ids};
use remote::lost_notice;
#[cfg(unix)]
use remote::{remote_foreground, RemoteAttempt};
pub use screen::styled_screen;

/// Runs on a session's reader thread after new output or its exit, e.g.
/// to redraw a window.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// How long after a pasted message return is pressed, so the program has
/// taken the paste in first.
const SUBMIT_DELAY: Duration = Duration::from_millis(150);

/// Lines of scrollback each terminal keeps.
pub const SCROLLBACK: usize = 10_000;

/// The daemon socket that goes with a control socket, so a dev build and an
/// installed Boo keep separate daemons: `boo.sock` gives `server.sock`,
/// `boo-dev.sock` gives `server-dev.sock`. `BOO_SERVER_SOCK` overrides it.
pub fn daemon_socket_for(control: &std::path::Path) -> PathBuf {
    boo_server::socket_for_control(control)
}

#[cfg_attr(not(unix), allow(dead_code))]
fn wake_with(waker: Option<Waker>) -> impl Fn() + Send + 'static {
    move || {
        if let Some(waker) = &waker {
            waker();
        }
    }
}

/// Variables a terminal must not inherit from the process that started Boo:
/// Boo sets its own.
pub const STRIPPED_ENV: &[&str] = &[
    "BOO_SHELL_INTEGRATION",
    "BOO_TERM",
    "BOO_PANE_ID",
    "BOO_TAB_ID",
    "BOO_TOKEN",
    "BOO_AGENT",
    boo_core::program_resume::TOKEN_ENV,
];

/// A remote terminal's host and the connection its session uses.
#[cfg(unix)]
type RemoteLink = (String, DaemonClient);
#[cfg(not(unix))]
type RemoteLink = (String, ());

struct Terminal {
    session: Arc<Session>,
    token: String,
    /// The pane the shell's `BOO_PANE_ID` names; stale once the tab lives elsewhere.
    pane: Option<Id>,
    /// Output copied for the output rules while [`PtyFrontend::watch_output`] is on.
    output: Arc<Mutex<OutputBuffer>>,
    /// The host and connection of a terminal that runs on another machine.
    remote: Option<RemoteLink>,
    /// Text typed for someone else, kept in order.
    writer: writes::Writer,
}

impl Terminal {
    /// Whether this remote terminal ended because its connection died (the
    /// daemon client reports the loss as an exit), not because its shell did.
    #[cfg(unix)]
    fn connection_lost(&self) -> bool {
        self.remote.as_ref().is_some_and(|(_, client)| !client.is_alive())
    }

    #[cfg(not(unix))]
    fn connection_lost(&self) -> bool {
        false
    }
}

/// A remote tab without a terminal yet: its connection dropped, is not up, or
/// the attach is under way off the UI thread.
#[cfg_attr(not(unix), allow(dead_code))]
struct LostTab {
    pane: Option<Id>,
    /// Typed into the shell once a new one starts (not when it reattaches).
    command: Option<String>,
    /// Failed attempts since the connection was last up; picks the backoff.
    failures: u32,
    /// The earliest the next attempt may start.
    retry_at: Instant,
    /// An attach worker runs for this tab.
    in_flight: bool,
    /// The session whose connection died, kept so the tab still shows its last screen
    /// and the notice that it lost its host.
    ghost: Option<Arc<Session>>,
}

#[cfg_attr(not(unix), allow(dead_code))]
impl LostTab {
    fn new(pane: Option<Id>, command: Option<String>) -> Self {
        Self { pane, command, failures: 0, retry_at: Instant::now(), in_flight: false, ghost: None }
    }
}

/// Terminals as pseudo-terminal sessions, read through their emulated screen.
pub struct PtyFrontend {
    terminals: HashMap<Id, Terminal>,
    socket: Option<PathBuf>,
    shell: Option<String>,
    size: TermSize,
    waker: Option<Waker>,
    /// Asks the ticker to poll now, see [`Frontend::set_poll_waker`].
    #[cfg_attr(not(unix), allow(dead_code))]
    poll_waker: Option<Waker>,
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
    /// OSC 7577 bookkeeping.
    resumes: crate::program_resume::Resumes,
    /// Remote tabs whose connection dropped (or is not up yet);
    /// [`Frontend::poll`] reattaches them once the host is back, on a worker
    /// thread with a backoff between failed attempts.
    #[cfg_attr(not(unix), allow(dead_code))]
    lost: HashMap<Id, LostTab>,
    /// Where attach workers deliver their sessions, drained by `poll`.
    #[cfg(unix)]
    attempts: (std::sync::mpsc::Sender<RemoteAttempt>, std::sync::mpsc::Receiver<RemoteAttempt>),
    /// The `boo-server` connection when terminals persist.
    #[cfg(unix)]
    daemon: Option<DaemonClient>,
    /// Tabs whose daemon terminal a worker is opening.
    #[cfg(unix)]
    pending: HashMap<Id, opening::Pending>,
    /// Where open workers deliver their sessions, drained by `poll`.
    #[cfg(unix)]
    opened: (std::sync::mpsc::Sender<opening::Opened>, std::sync::mpsc::Receiver<opening::Opened>),
    /// OSC 52 reads waiting for an answer: how to format the reply, per tab.
    clipboard_reads: HashMap<Id, ClipboardReply>,
}

/// Turns the clipboard contents into the OSC 52 reply a program waits for.
type ClipboardReply = Arc<dyn Fn(&str) -> String + Send + Sync>;

impl PtyFrontend {
    /// Terminals whose `BOO_SOCK` is `socket`.
    pub fn new(socket: Option<PathBuf>) -> Self {
        Self {
            terminals: HashMap::new(),
            socket,
            shell: None,
            size: TermSize::default(),
            waker: None,
            poll_waker: None,
            launches: HashMap::new(),
            watching: Arc::new(AtomicBool::new(false)),
            retired: HashMap::new(),
            retention: Duration::ZERO,
            undoable: HashSet::new(),
            resumes: Default::default(),
            lost: HashMap::new(),
            #[cfg(unix)]
            attempts: std::sync::mpsc::channel(),
            #[cfg(unix)]
            daemon: None,
            #[cfg(unix)]
            pending: HashMap::new(),
            #[cfg(unix)]
            opened: std::sync::mpsc::channel(),
            clipboard_reads: HashMap::new(),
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

    /// Runs terminals in the background `boo-server` server (started from
    /// `daemon_exe` when none runs) so they outlive the app. Tabs the saved
    /// session ran in a terminal the server still has reattach to it, and
    /// their agents are not resumed again. Without a socket, or when the
    /// server cannot start, terminals stay local.
    #[cfg(unix)]
    pub fn with_persistence(mut self, state: &mut crate::state::AppState, daemon_exe: &std::path::Path) -> Self {
        let Some(control) = self.socket.clone() else { return self };
        let socket = daemon_socket_for(&control);
        let connecting = std::time::Instant::now();
        let client = match boo_term::connect_or_start(&socket, daemon_exe, Duration::from_secs(2)) {
            Ok(client) => client,
            Err(error) => {
                eprintln!(
                    "boo: persistent terminals are off, cannot reach boo-server on {}: {error}",
                    socket.display()
                );
                return self;
            }
        };
        let alive: HashSet<String> = client
            .list()
            .map(|entries| entries.into_iter().filter(|entry| entry.alive).map(|entry| entry.id).collect())
            .unwrap_or_default();
        for (tab, id) in state.adopt_terminals(&alive) {
            set_terminal_id(tab, id);
        }
        boo_core::debug_log!(
            "startup",
            "boo-server connected in {}ms, {} live terminals",
            connecting.elapsed().as_millis(),
            alive.len()
        );
        self.daemon = Some(client);
        self.reap_orphans();
        self
    }

    /// Kills the local daemon's terminals that no tab references and no
    /// client is attached to: leftovers of tabs closed while the app was not
    /// running or crashed. Runs on a worker thread. A terminal must look
    /// orphaned twice, [`REAP_GRACE`] apart, and a daemon too old to count its
    /// clients is left alone.
    #[cfg(unix)]
    pub fn reap_orphans(&self) {
        let Some(client) = self.daemon.clone() else { return };
        let mut referenced: HashSet<String> = self.terminals.values().map(|terminal| terminal.token.clone()).collect();
        referenced.extend(self.retired.values().map(|(terminal, _)| terminal.token.clone()));
        let _ = std::thread::Builder::new().name("boo-reap".to_string()).spawn(move || {
            let look = |referenced: &HashSet<String>| {
                let mut known = referenced.clone();
                known.extend(terminal_ids().into_values());
                client.list().map(|entries| orphans(&entries, &known)).unwrap_or_default()
            };
            let first = look(&referenced);
            if first.is_empty() {
                return;
            }
            std::thread::sleep(REAP_GRACE);
            let second: HashSet<String> = look(&referenced).into_iter().collect();
            for id in first.into_iter().filter(|id| second.contains(id)) {
                let _ = client.kill(&id, 0);
            }
        });
    }

    fn environment(&self, tab: Id, pane: Option<Id>, token: &str, resume: Option<&str>) -> Vec<(String, String)> {
        let mut env = vec![
            ("BOO_TERM".to_string(), "1".to_string()),
            ("BOO_TAB_ID".to_string(), tab.to_string()),
            ("BOO_TOKEN".to_string(), token.to_string()),
        ];
        if let Some(resume) = resume {
            env.push((boo_core::program_resume::TOKEN_ENV.to_string(), resume.to_string()));
        }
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
    /// the shell's). On macOS the shell logs in, see [`login_flag`]. A profile's `program` runs through `/bin/sh -c` instead
    /// of the shell.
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
                None => {
                    let shell = shell.unwrap_or_else(default_shell);
                    let login = login_flag(&shell);
                    args.push(shell);
                    args.extend(login.map(str::to_string));
                }
            }
            (Some("/usr/bin/env".to_string()), args, Vec::new())
        } else {
            // Windows has no `/bin/sh -c`: run the launch line's program with
            // its arguments, so a profile's `wsl.exe` or `pwsh -NoLogo` runs.
            match launch.map(split_command_line).filter(|words| !words.is_empty()) {
                Some(mut words) => {
                    let program = words.remove(0);
                    (Some(program), words, env)
                }
                None => (shell, Vec::new(), env),
            }
        }
    }
}

impl PtyFrontend {
    fn start(&mut self, tab: Id, pane: Option<Id>, cwd: &str, command: Option<&str>) -> bool {
        if self.terminals.contains_key(&tab) {
            return true;
        }
        #[cfg(unix)]
        if self.pending.contains_key(&tab) {
            return true;
        }
        // A fresh shell replaces whatever waited for an undo.
        if let Some((old, _)) = self.retired.remove(&tab) {
            Self::end(tab, &old);
        }
        #[cfg(unix)]
        if let Some(spec) = remote_spec_of(tab) {
            self.launches.remove(&tab);
            return self.start_remote(tab, pane, &spec, command);
        }
        let launch = self.launches.remove(&tab).unwrap_or_default();
        let token = Id::new().to_string();
        // The profile's variables come first so Boo's own win (`env` keeps the last).
        let mut env: Vec<(String, String)> = launch
            .env
            .iter()
            .filter(|(name, _)| !name.starts_with("BOO_") && name.as_str() != boo_core::program_resume::TOKEN_ENV)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let resume_token = crate::program_resume::token();
        env.extend(self.environment(tab, pane, &token, resume_token.as_deref()));
        let (program, args, env) = self.program(env, launch.program.as_deref());
        let cwd = launch.cwd.as_deref().filter(|cwd| !cwd.is_empty()).unwrap_or(cwd);
        let cwd = Some(cwd.to_string()).filter(|cwd| std::path::Path::new(cwd).is_dir());
        let options = SpawnOptions { program, args, cwd, env, size: self.size };
        // A profile's command only runs when the caller asked for none.
        let typed = command.map(str::to_string).or(launch.command.filter(|command| !command.is_empty()));
        let resumable = typed.is_none() && self.shell_syntax() == ShellSyntax::Posix;
        #[cfg(unix)]
        if let Some(client) = self.daemon.clone() {
            let pending = opening::Pending { pane, command: typed, resume_token, resumable, early: Vec::new() };
            return self.open_in_background(tab, client, options, token, pending);
        }
        let spawned = match self.waker.clone() {
            Some(waker) => Session::spawn_with_waker(options, SCROLLBACK, move || waker()),
            None => Session::spawn(options, SCROLLBACK),
        };
        let Ok(session) = spawned else { return false };
        self.resumes.started(tab, resume_token, false, resumable);
        self.register(tab, pane, session, token, None, typed);
        true
    }

    /// Keeps `session` as the terminal of `tab`, copying its output for the rules.
    fn register(
        &mut self,
        tab: Id,
        pane: Option<Id>,
        session: Session,
        token: String,
        remote: Option<RemoteLink>,
        launch: Option<String>,
    ) {
        let session = Arc::new(session);
        crate::tmux::GatewaySink::install(tab, &session, self.waker.clone());
        self.register_shared(tab, pane, session, token, remote, launch);
    }

    fn register_shared(
        &mut self,
        tab: Id,
        pane: Option<Id>,
        session: Arc<Session>,
        token: String,
        remote: Option<RemoteLink>,
        launch: Option<String>,
    ) {
        let output = Arc::new(Mutex::new(OutputBuffer::default()));
        let (sink, watching) = (Arc::clone(&output), Arc::clone(&self.watching));
        session.set_output_tap(Some(Box::new(move |bytes: &[u8]| {
            if watching.load(Ordering::Relaxed) {
                lock(&sink).push(bytes);
            }
        })));
        self.lost.remove(&tab);
        if boo_core::log::enabled() {
            log_readiness(tab, &session);
        }
        let writer = writes::Writer::new(Arc::clone(&session));
        if let Some(command) = launch {
            writer.launch(&command);
        }
        self.terminals.insert(tab, Terminal { session, token, pane, output, remote, writer });
    }
}

impl PtyFrontend {
    /// Ends a terminal for good: its program stops and the daemon forgets it.
    fn end(tab: Id, terminal: &Terminal) {
        terminal.session.terminate();
        // The kill above went nowhere when the host connection is down: send it on reconnect.
        #[cfg(unix)]
        if let (Some((host, _)), true) = (&terminal.remote, terminal.connection_lost()) {
            crate::remote_hosts::kill_terminal(host, &terminal.token);
        }
        forget_terminal(tab);
    }
}

impl Drop for PtyFrontend {
    /// Quitting leaves live terminals to the daemon, but a closed tab waiting
    /// for an undo is gone for good.
    fn drop(&mut self) {
        for (tab, (terminal, _)) in self.retired.drain() {
            Self::end(tab, &terminal);
        }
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
        self.clipboard_reads.remove(&tab);
        let undoable = self.undoable.remove(&tab);
        if self.lost.remove(&tab).is_some() {
            // Waiting for its host: its shell there is killed when the host is back.
            #[cfg(unix)]
            if let (Some(spec), Some(id)) = (remote_spec_of(tab), terminal_id_of(tab)) {
                crate::remote_hosts::kill_terminal(&spec.host, &id);
            }
            forget_terminal(tab);
        }
        // Still opening: the worker ends its terminal when it is up.
        #[cfg(unix)]
        if self.pending.remove(&tab).is_some() {
            forget_terminal(tab);
        }
        let Some(terminal) = self.terminals.remove(&tab) else { return };
        if !undoable
            || terminal.session.is_virtual()
            || self.retention.is_zero()
            || terminal.session.exit_status().is_some()
        {
            // A local program dies with its session; a daemon terminal needs telling.
            Self::end(tab, &terminal);
            return;
        }
        // Nobody reads its output while it waits.
        lock(&terminal.output).take();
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
            Self::end(tab, &terminal);
            return false;
        }
        self.terminals.insert(tab, terminal);
        true
    }

    fn discard_retired(&mut self) {
        for (tab, (terminal, _)) in self.retired.drain() {
            Self::end(tab, &terminal);
        }
        self.undoable.clear();
    }

    fn keep_for_undo(&mut self, tabs: &[Id]) {
        self.undoable.extend(tabs.iter().copied());
    }

    fn has_terminal(&self, tab: Id) -> bool {
        self.terminals.contains_key(&tab)
    }

    #[cfg(unix)]
    fn is_opening(&self, tab: Id) -> bool {
        self.pending.contains_key(&tab)
    }

    fn has_draft(&self, tab: Id) -> bool {
        self.terminals.get(&tab).is_some_and(|terminal| terminal.session.has_draft())
    }

    fn send_text(&mut self, tab: Id, text: &str, submit: bool) -> bool {
        #[cfg(unix)]
        if let Some(pending) = self.pending.get_mut(&tab) {
            pending.early.push(opening::Early::Text { text: text.to_string(), submit });
            return true;
        }
        let Some(terminal) = self.terminals.get(&tab) else { return false };
        // Typed in one burst, a multi-line message reads as a paste to an
        // agent such as Claude Code: the return lands inside it and nothing
        // is sent. Pasted bracketed, with return a moment later, it submits.
        if submit && text.contains('\n') {
            if !terminal.writer.paste(text) {
                return false;
            }
            terminal.writer.write_after(b"\r".to_vec(), SUBMIT_DELAY);
            return true;
        }
        let mut bytes = text.to_string();
        if submit {
            bytes.push('\r');
        }
        terminal.writer.write(bytes.as_bytes())
    }

    fn answer_clipboard_read(&mut self, tab: Id, text: Option<&str>) {
        let Some(reply) = self.clipboard_reads.remove(&tab) else { return };
        if let Some(terminal) = self.terminals.get(&tab) {
            let _ = terminal.session.write(reply(text.unwrap_or_default()).as_bytes());
        }
    }

    fn paste(&mut self, tab: Id, text: &str) -> bool {
        #[cfg(unix)]
        if let Some(pending) = self.pending.get_mut(&tab) {
            pending.early.push(opening::Early::Paste(text.to_string()));
            return true;
        }
        self.terminals.get(&tab).is_some_and(|terminal| terminal.writer.paste(text))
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
        let size = lock(&terminal).size();
        Some((size.cols, size.rows))
    }

    fn read_styled(&self, tab: Id) -> Option<String> {
        let terminal = self.terminals.get(&tab)?.session.terminal();
        let terminal = lock(&terminal);
        Some(styled_screen(terminal.cells()))
    }

    fn foreground_pid(&self, tab: Id) -> Option<i32> {
        // A remote pid names nothing here.
        foreground_group(self.shell_pid(tab)?)
    }

    fn foreground_process(&self, tab: Id) -> Option<ForegroundProcess> {
        let Some((host, _)) = self.terminals.get(&tab)?.remote.as_ref() else {
            let pid = self.foreground_pid(tab)?;
            let found = boo_server::fgproc::describe(pid)?;
            return Some(ForegroundProcess { name: found.name, cmd: found.cmd, pid: Some(pid) });
        };
        let id = terminal_id_of(tab)?;
        #[cfg(unix)]
        return remote_foreground(&id, |id| crate::remote_hosts::foreground(host, id));
        #[cfg(not(unix))]
        {
            let _ = (host, id);
            None
        }
    }

    fn is_remote(&self, tab: Id) -> bool {
        self.terminals.get(&tab).is_some_and(|terminal| terminal.remote.is_some())
    }

    fn resume_shown(&mut self, shown: &dyn Fn(Id) -> bool) -> bool {
        let mut changed = false;
        for tab in self.resumes.deferred() {
            if !shown(tab) {
                continue;
            }
            // Unknown while the shell starts up: the command waits in its input.
            let at_shell = self.at_shell(tab) != Some(false);
            let Some(terminal) = self.terminals.get(&tab) else { continue };
            let write = |text: &str| {
                terminal.writer.write(text.as_bytes());
            };
            changed |= self.resumes.launch_shown(tab, at_shell, &write);
        }
        changed
    }

    fn at_shell(&self, tab: Id) -> Option<bool> {
        if let Some((host, _)) = self.terminals.get(&tab)?.remote.as_ref() {
            // Both pids are the remote daemon's: only their equality means anything.
            let id = terminal_id_of(tab)?;
            #[cfg(unix)]
            return crate::remote_hosts::foreground(host, &id).map(|foreground| foreground.at_shell());
            #[cfg(not(unix))]
            {
                let _ = (host, id);
                return None;
            }
        }
        Some(self.foreground_pid(tab)? == self.shell_pid(tab)?)
    }

    fn shell_pid(&self, tab: Id) -> Option<i32> {
        let terminal = self.terminals.get(&tab)?;
        if terminal.remote.is_some() {
            return None;
        }
        terminal.session.pid().and_then(|pid| i32::try_from(pid).ok())
    }

    fn session(&self, tab: Id) -> Option<Arc<Session>> {
        self.terminals
            .get(&tab)
            .map(|terminal| Arc::clone(&terminal.session))
            .or_else(|| self.lost.get(&tab)?.ghost.clone())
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
                lock(&terminal.output).take();
            }
        }
    }

    fn take_output(&mut self) -> Vec<(Id, Vec<u8>, bool)> {
        let mut out = Vec::new();
        for (tab, terminal) in &self.terminals {
            let mut buffer = lock(&terminal.output);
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

    fn adopt_session(&mut self, tab: Id, pane: Id, session: Arc<Session>) {
        self.register_shared(tab, Some(pane), session, format!("tmux-{}", Id::new()), None, None);
    }

    fn set_poll_waker(&mut self, wake: Waker) {
        self.poll_waker = Some(wake);
    }

    fn poll(&mut self) -> Vec<TerminalEvent> {
        let mut events = Vec::new();
        // Retired shells that ended or ran out of time die quietly.
        let now = Instant::now();
        let lapsed: Vec<Id> = self
            .retired
            .iter()
            .filter(|(_, (terminal, deadline))| now >= *deadline || terminal.session.exit_status().is_some())
            .map(|(tab, _)| *tab)
            .collect();
        for tab in lapsed {
            if let Some((terminal, _)) = self.retired.remove(&tab) {
                Self::end(tab, &terminal);
            }
        }
        #[cfg(unix)]
        self.reattach_lost();
        #[cfg(unix)]
        self.finish_opening();
        let mut exited = Vec::new();
        let mut dropped = Vec::new();
        let mut reads = Vec::new();
        for (tab, terminal) in &self.terminals {
            for event in terminal.session.drain_events() {
                match event {
                    TermEvent::Title(Some(title)) => events.push(TerminalEvent::Title { tab: *tab, title }),
                    TermEvent::Title(None) => events.push(TerminalEvent::TitleReset { tab: *tab }),
                    // A remote path means nothing to the local file tree or git panel.
                    TermEvent::Cwd(_) if terminal.remote.is_some() => {}
                    TermEvent::Cwd(path) => events.push(TerminalEvent::Cwd { tab: *tab, path }),
                    TermEvent::ClipboardStore(_, text) => events.push(TerminalEvent::Clipboard { tab: *tab, text }),
                    TermEvent::ClipboardLoad(_, reply) => {
                        reads.push((*tab, reply));
                        events.push(TerminalEvent::ClipboardRead { tab: *tab });
                    }
                    TermEvent::CommandStart(command) => {
                        events.push(TerminalEvent::CommandStarted { tab: *tab, command })
                    }
                    TermEvent::CommandEnd(exit_code) => {
                        events.push(TerminalEvent::CommandEnded { tab: *tab, exit_code })
                    }
                    TermEvent::ProgramStatus(status) => events.push(TerminalEvent::ProgramStatus { tab: *tab, status }),
                    // Only local shells get a token, so a remote report never verifies.
                    TermEvent::ProgramResume(body) if self.resumes.report(*tab, &body) => {
                        events.push(TerminalEvent::ProgramResumeChanged { tab: *tab })
                    }
                    _ => {}
                }
            }
            if terminal.session.exit_status().is_some() {
                if terminal.connection_lost() {
                    dropped.push(*tab);
                } else {
                    exited.push(*tab);
                }
            }
        }
        // A tab has one read waiting at most: a newer one replaces the one before.
        self.clipboard_reads.extend(reads);
        // The tunnel went away, not the shell: keep the tab and its remote terminal.
        for tab in dropped {
            if let Some(terminal) = self.terminals.remove(&tab) {
                let host = terminal.remote.as_ref().map_or("the host", |(host, _)| host.as_str());
                terminal.session.feed_local(lost_notice(host).as_bytes());
                let mut lost = LostTab::new(terminal.pane, None);
                lost.ghost = Some(Arc::clone(&terminal.session));
                self.lost.insert(tab, lost);
            }
        }
        for tab in exited {
            if let Some(terminal) = self.terminals.remove(&tab) {
                Self::end(tab, &terminal);
            }
            events.push(TerminalEvent::Exited { tab });
        }
        if self.resumes.due() {
            let running: Vec<crate::program_resume::Running> = self
                .terminals
                .keys()
                .map(|tab| crate::program_resume::Running {
                    tab: *tab,
                    program: self
                        .resumes
                        .adopting(*tab)
                        .then(|| self.foreground_pid(*tab).filter(|pid| Some(*pid) != self.shell_pid(*tab)))
                        .flatten(),
                })
                .collect();
            for tab in self.resumes.tick(&running) {
                events.push(TerminalEvent::ProgramResumeChanged { tab });
            }
        }
        events
    }
}

/// Debug log: when `tab` rebuilt its replay, first showed output and got its
/// shell's line editor (the moment typing works), timed from Boo's start.
fn log_readiness(tab: Id, session: &Session) {
    session.on_milestone(move |milestone, at| {
        let ms = boo_core::log::since_start().saturating_sub(at.elapsed().as_millis());
        boo_core::debug_log!("terminal", "tab {tab} {} at {ms}ms since start", milestone.label());
    });
}

/// Splits a Windows command line into words: whitespace separates them and
/// double quotes group a word with spaces (`"C:\Program Files\x.exe" -l`).
/// Backslashes stay as they are, since they are path separators there.
fn split_command_line(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

#[cfg(test)]
mod command_line_tests {
    use super::split_command_line;

    #[test]
    fn splits_windows_command_lines() {
        assert_eq!(split_command_line("wsl.exe"), ["wsl.exe"]);
        assert_eq!(split_command_line("  wsl.exe  -d Ubuntu "), ["wsl.exe", "-d", "Ubuntu"]);
        assert_eq!(
            split_command_line(r#""C:\Program Files\Git\bin\bash.exe" --login"#),
            [r"C:\Program Files\Git\bin\bash.exe", "--login"]
        );
        assert_eq!(split_command_line(r#"pwsh -Command """#), ["pwsh", "-Command", ""]);
        assert!(split_command_line("   ").is_empty());
    }
}
