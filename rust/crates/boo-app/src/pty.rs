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
use boo_term::{default_shell, CellView, Color, Flags, NamedColor, Session, SpawnOptions, TermEvent, TermSize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Runs on a session's reader thread after new output or its exit, e.g.
/// to redraw a window.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Lines of scrollback each terminal keeps.
pub const SCROLLBACK: usize = 10_000;

/// What the process-wide registry knows of one tab's terminal.
#[derive(Default)]
struct TabTerm {
    /// The `boo-ptyd` terminal the tab runs in.
    terminal_id: Option<String>,
    /// Where the terminal runs when it is on another machine.
    remote: Option<RemoteSpec>,
}

/// Which `boo-ptyd` terminal and which host each tab runs on. A process-wide
/// registry because the session file is written by the model, which holds no
/// frontend.
fn registry() -> &'static Mutex<HashMap<Id, TabTerm>> {
    static REGISTRY: OnceLock<Mutex<HashMap<Id, TabTerm>>> = OnceLock::new();
    REGISTRY.get_or_init(Mutex::default)
}

/// Runs `update` on the registry entry of `tab`, created when missing.
fn update_tab<R>(tab: Id, update: impl FnOnce(&mut TabTerm) -> R) -> R {
    update(lock(registry()).entry(tab).or_default())
}

/// The daemon terminal id of every tab that has one, for the session file.
pub fn terminal_ids() -> HashMap<Id, String> {
    lock(registry()).iter().filter_map(|(tab, entry)| Some((*tab, entry.terminal_id.clone()?))).collect()
}

#[cfg_attr(not(unix), allow(dead_code))]
fn terminal_id_of(tab: Id) -> Option<String> {
    lock(registry()).get(&tab)?.terminal_id.clone()
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn set_terminal_id(tab: Id, id: String) {
    update_tab(tab, |entry| entry.terminal_id = Some(id));
}

pub(crate) fn forget_terminal(tab: Id) {
    lock(registry()).remove(&tab);
}

/// Where a tab's terminal runs when it is on another machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteSpec {
    /// The SSH destination, as `remote_attach` got it.
    pub host: String,
    /// The directory a new remote shell starts in; the host's default when none.
    pub cwd: Option<String>,
}

/// Marks `tab` as running on another machine (pair it with [`set_terminal_id`]
/// when its daemon terminal is known).
pub(crate) fn set_remote_spec(tab: Id, spec: RemoteSpec) {
    update_tab(tab, |entry| entry.remote = Some(spec));
}

/// The host of every tab that runs on another machine, for the session file.
pub fn remote_hosts() -> HashMap<Id, String> {
    lock(registry()).iter().filter_map(|(tab, entry)| Some((*tab, entry.remote.as_ref()?.host.clone()))).collect()
}

#[cfg_attr(not(unix), allow(dead_code))]
fn remote_spec_of(tab: Id) -> Option<RemoteSpec> {
    lock(registry()).get(&tab)?.remote.clone()
}

/// The daemon socket that goes with a control socket, so a dev build and an
/// installed Boo keep separate daemons: `boo.sock` gives `ptyd.sock`,
/// `boo-dev.sock` gives `ptyd-dev.sock`. `BOO_PTYD_SOCK` overrides it.
pub fn daemon_socket_for(control: &std::path::Path) -> PathBuf {
    boo_ptyd::socket_for_control(control)
}

#[cfg_attr(not(unix), allow(dead_code))]
fn wake_with(waker: Option<Waker>) -> impl Fn() + Send + 'static {
    move || {
        if let Some(waker) = &waker {
            waker();
        }
    }
}

/// Variables a terminal must not inherit from the process that started Boo
/// (Swift's `TerminalEnvironment`): Boo sets its own.
pub const STRIPPED_ENV: &[&str] =
    &["BOO_SHELL_INTEGRATION", "BOO_TERM", "BOO_PANE_ID", "BOO_TAB_ID", "BOO_TOKEN", "BOO_AGENT"];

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

/// A remote terminal a worker thread opened, ready to become a [`Terminal`].
#[cfg(unix)]
struct RemoteOpened {
    session: Session,
    token: String,
    host: String,
    client: DaemonClient,
    /// Attached to a terminal the host still ran, rather than spawned anew.
    reattached: bool,
}

/// What an attach worker sends back; `opened` is `None` after a failure.
#[cfg(unix)]
struct RemoteAttempt {
    tab: Id,
    opened: Option<RemoteOpened>,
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
    /// Remote tabs whose connection dropped (or is not up yet);
    /// [`Frontend::poll`] reattaches them once the host is back, on a worker
    /// thread with a backoff between failed attempts.
    #[cfg_attr(not(unix), allow(dead_code))]
    lost: HashMap<Id, LostTab>,
    /// Where attach workers deliver their sessions, drained by `poll`.
    #[cfg(unix)]
    attempts: (std::sync::mpsc::Sender<RemoteAttempt>, std::sync::mpsc::Receiver<RemoteAttempt>),
    /// The `boo-ptyd` connection when terminals persist.
    #[cfg(unix)]
    daemon: Option<DaemonClient>,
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
            lost: HashMap::new(),
            #[cfg(unix)]
            attempts: std::sync::mpsc::channel(),
            #[cfg(unix)]
            daemon: None,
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

    /// Runs terminals in the background `boo-ptyd` server (started from
    /// `daemon_exe` when none runs) so they outlive the app. Tabs the saved
    /// session ran in a terminal the server still has reattach to it, and
    /// their agents are not resumed again. Without a socket, or when the
    /// server cannot start, terminals stay local.
    #[cfg(unix)]
    pub fn with_persistence(mut self, state: &mut crate::state::AppState, daemon_exe: &std::path::Path) -> Self {
        let Some(control) = self.socket.clone() else { return self };
        let socket = daemon_socket_for(&control);
        let client = match boo_term::connect_or_start(&socket, daemon_exe, Duration::from_secs(2)) {
            Ok(client) => client,
            Err(error) => {
                eprintln!("boo: persistent terminals are off, cannot reach boo-ptyd on {}: {error}", socket.display());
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
            .filter(|(name, _)| !name.starts_with("BOO_"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        env.extend(self.environment(tab, pane, &token));
        let (program, args, env) = self.program(env, launch.program.as_deref());
        let cwd = launch.cwd.as_deref().filter(|cwd| !cwd.is_empty()).unwrap_or(cwd);
        let cwd = Some(cwd.to_string()).filter(|cwd| std::path::Path::new(cwd).is_dir());
        let options = SpawnOptions { program, args, cwd, env, size: self.size };
        let (session, token, reattached) = match self.open_session(tab, options, token) {
            Some(opened) => opened,
            None => return false,
        };
        // Typed like Swift's `ShellCommand.hidden`: the space keeps it out of history.
        // A profile's command only runs when the caller asked for none.
        let typed = command.map(str::to_string).or(launch.command.filter(|command| !command.is_empty()));
        // A reattached shell already ran its command.
        if let (Some(command), false) = (typed, reattached) {
            let _ = session.write(format!(" {command}\n").as_bytes());
        }
        self.register(tab, pane, session, token, None);
        true
    }

    /// Keeps `session` as the terminal of `tab`, copying its output for the rules.
    fn register(&mut self, tab: Id, pane: Option<Id>, session: Session, token: String, remote: Option<RemoteLink>) {
        let output = Arc::new(Mutex::new(OutputBuffer::default()));
        let (sink, watching) = (Arc::clone(&output), Arc::clone(&self.watching));
        session.set_output_tap(Some(Box::new(move |bytes: &[u8]| {
            if watching.load(Ordering::Relaxed) {
                lock(&sink).push(bytes);
            }
        })));
        self.lost.remove(&tab);
        self.terminals.insert(tab, Terminal { session: Arc::new(session), token, pane, output, remote });
    }
}

impl PtyFrontend {
    /// The session for `tab`: reattached to its daemon terminal when the saved
    /// session had one that still runs, else a new terminal (in the daemon when
    /// persisting, locally otherwise). Returns the session, the token its shell
    /// knows and whether it was reattached.
    #[cfg_attr(not(unix), allow(unused_variables))]
    fn open_session(&mut self, tab: Id, options: SpawnOptions, token: String) -> Option<(Session, String, bool)> {
        #[cfg(unix)]
        if let Some(client) = self.daemon.clone() {
            if let Some(id) = terminal_id_of(tab) {
                match Session::attach_daemon(&client, &id, self.size, SCROLLBACK, wake_with(self.waker.clone())) {
                    // The id doubles as the token, so hooks the shell fires still find the tab.
                    Ok(session) => return Some((session, id, true)),
                    Err(_) => forget_terminal(tab),
                }
            }
            let spawned =
                Session::spawn_in_daemon(&client, &token, options.clone(), SCROLLBACK, wake_with(self.waker.clone()));
            match spawned {
                Ok(session) => {
                    set_terminal_id(tab, token.clone());
                    return Some((session, token, false));
                }
                Err(error) => eprintln!("boo: persistent terminal failed ({error}); starting a local one"),
            }
        }
        let spawned = match self.waker.clone() {
            Some(waker) => Session::spawn_with_waker(options, SCROLLBACK, move || waker()),
            None => Session::spawn(options, SCROLLBACK),
        };
        spawned.ok().map(|session| (session, token, false))
    }

    /// Starts the terminal of a tab that runs on another machine: reattaches
    /// to its terminal on the host's `boo-ptyd`, or spawns a login shell there
    /// when it has none. The daemon round trips run on a worker thread, so this
    /// returns at once and [`Frontend::poll`] registers the terminal when it is
    /// ready. While the tunnel is down the tab waits in `lost`; nothing is
    /// spawned without a connection.
    #[cfg(unix)]
    fn start_remote(&mut self, tab: Id, pane: Option<Id>, spec: &RemoteSpec, command: Option<&str>) -> bool {
        // Idempotent: also brings the tunnel up for a restored session.
        if let Err(error) = crate::remote_hosts::attach(&spec.host) {
            eprintln!("boo: {error}");
            self.lost.remove(&tab);
            return false;
        }
        self.lost.entry(tab).or_insert_with(|| LostTab::new(pane, command.map(str::to_string)));
        self.reattach_lost();
        true
    }

    /// Registers the terminals the workers opened, then starts a worker for
    /// each waiting remote tab whose host is back and whose backoff is over.
    /// Never blocks: the daemon calls happen on the workers.
    #[cfg(unix)]
    fn reattach_lost(&mut self) {
        while let Ok(attempt) = self.attempts.1.try_recv() {
            self.finish_attempt(attempt);
        }
        let now = Instant::now();
        let due: Vec<Id> =
            self.lost.iter().filter(|(_, lost)| !lost.in_flight && now >= lost.retry_at).map(|(tab, _)| *tab).collect();
        for tab in due {
            let Some(spec) = remote_spec_of(tab) else {
                self.lost.remove(&tab);
                continue;
            };
            let Some(client) = crate::remote_hosts::client(&spec.host) else { continue };
            let (known, size, waker, results) =
                (terminal_id_of(tab), self.size, self.waker.clone(), self.attempts.0.clone());
            let worker = std::thread::Builder::new().name("boo-remote-attach".to_string()).spawn(move || {
                let opened = connect_remote(&spec, client, known, size, waker.clone());
                let _ = results.send(RemoteAttempt { tab, opened });
                if let Some(waker) = waker {
                    waker();
                }
            });
            if let Some(lost) = self.lost.get_mut(&tab) {
                match worker {
                    Ok(_) => lost.in_flight = true,
                    Err(_) => lost.retry_at = now + crate::remote_hosts::backoff(lost.failures),
                }
            }
        }
    }

    /// Takes a worker's outcome: registers the terminal, or schedules a retry.
    #[cfg(unix)]
    fn finish_attempt(&mut self, attempt: RemoteAttempt) {
        let RemoteAttempt { tab, opened } = attempt;
        let Some(lost) = self.lost.get_mut(&tab) else {
            // The tab closed meanwhile: a shell spawned for it must not outlive it.
            if let Some(opened) = opened.filter(|opened| !opened.reattached) {
                opened.session.terminate();
            }
            return;
        };
        let Some(opened) = opened else {
            lost.in_flight = false;
            lost.retry_at = Instant::now() + crate::remote_hosts::backoff(lost.failures);
            lost.failures = lost.failures.saturating_add(1);
            return;
        };
        let (pane, command) = (lost.pane, lost.command.take());
        let RemoteOpened { session, token, host, client, reattached } = opened;
        if !reattached {
            set_terminal_id(tab, token.clone());
            if let Some(command) = command {
                let _ = session.write(format!(" {command}\n").as_bytes());
            }
        }
        self.register(tab, pane, session, token, Some((host, client)));
    }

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
        let undoable = self.undoable.remove(&tab);
        if self.lost.remove(&tab).is_some() {
            // Waiting for its host: its shell there is killed when the host is back.
            #[cfg(unix)]
            if let (Some(spec), Some(id)) = (remote_spec_of(tab), terminal_id_of(tab)) {
                crate::remote_hosts::kill_terminal(&spec.host, &id);
            }
            forget_terminal(tab);
        }
        let Some(terminal) = self.terminals.remove(&tab) else { return };
        if !undoable || self.retention.is_zero() || terminal.session.exit_status().is_some() {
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
            let found = boo_ptyd::fgproc::describe(pid)?;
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
        let mut exited = Vec::new();
        let mut dropped = Vec::new();
        for (tab, terminal) in &self.terminals {
            for event in terminal.session.drain_events() {
                match event {
                    TermEvent::Title(Some(title)) => events.push(TerminalEvent::Title { tab: *tab, title }),
                    TermEvent::Title(None) => events.push(TerminalEvent::TitleReset { tab: *tab }),
                    // A remote path means nothing to the local file tree or git panel.
                    TermEvent::Cwd(_) if terminal.remote.is_some() => {}
                    TermEvent::Cwd(path) => events.push(TerminalEvent::Cwd { tab: *tab, path }),
                    TermEvent::ClipboardStore(_, text) => events.push(TerminalEvent::Clipboard { tab: *tab, text }),
                    TermEvent::CommandStart(command) => {
                        events.push(TerminalEvent::CommandStarted { tab: *tab, command })
                    }
                    TermEvent::CommandEnd(exit_code) => {
                        events.push(TerminalEvent::CommandEnded { tab: *tab, exit_code })
                    }
                    TermEvent::AgentStatus { state, app, message } => {
                        events.push(TerminalEvent::AgentStatus { tab: *tab, state, app, message })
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
        events
    }
}

/// The dim line written into a remote tab's screen when its connection drops.
/// It goes to the emulator only; the remote shell never sees it.
fn lost_notice(host: &str) -> String {
    format!("\r\n\x1b[2m[boo: lost the connection to {host}; reconnecting...]\x1b[0m\r\n")
}

/// The ids of terminals to kill: alive, attached by nobody (`clients` is
/// known and zero) and not in `referenced`.
#[cfg(unix)]
fn orphans(entries: &[boo_ptyd::proto::Entry], referenced: &HashSet<String>) -> Vec<String> {
    entries
        .iter()
        .filter(|entry| entry.alive && entry.clients == 0 && !referenced.contains(&entry.id))
        .map(|entry| entry.id.clone())
        .collect()
}

/// How long [`PtyFrontend::reap_orphans`] waits between its two looks, so a
/// terminal spawned and about to be attached is not taken for an orphan.
#[cfg(unix)]
const REAP_GRACE: Duration = Duration::from_secs(2);

/// Opens the terminal of a remote tab on `client`: reattaches to `known` when
/// the host still has it, else spawns a login shell there. Blocks on daemon
/// round trips, so it runs on a worker thread. `None` on a failure to retry.
#[cfg(unix)]
fn connect_remote(
    spec: &RemoteSpec,
    client: DaemonClient,
    known: Option<String>,
    size: TermSize,
    waker: Option<Waker>,
) -> Option<RemoteOpened> {
    let host = spec.host.clone();
    if let Some(id) = known {
        match Session::attach_daemon(&client, &id, size, SCROLLBACK, wake_with(waker.clone())) {
            Ok(session) => return Some(RemoteOpened { session, token: id, host, client, reattached: true }),
            // A transient failure must not orphan a shell that may still run.
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return None,
            Err(_) => {}
        }
    }
    let id = Id::new().to_string();
    let options = remote_spawn_options(spec, size);
    match Session::spawn_in_remote_daemon(&client, &id, options, SCROLLBACK, wake_with(waker)) {
        Ok(session) => Some(RemoteOpened { session, token: id, host, client, reattached: false }),
        Err(error) => {
            eprintln!("boo: cannot start a shell on {}: {error}", spec.host);
            None
        }
    }
}

/// The login shell a remote terminal starts: the host's own `$SHELL`, which its
/// `boo-ptyd` inherited from the SSH session.
#[cfg(unix)]
const REMOTE_SHELL: &str = "exec \"${SHELL:-/bin/sh}\" -l";

/// How a shell starts on another machine: nothing of this machine's
/// environment goes along, only what marks it as a Boo terminal.
#[cfg(unix)]
fn remote_spawn_options(spec: &RemoteSpec, size: TermSize) -> SpawnOptions {
    SpawnOptions {
        program: Some("/bin/sh".to_string()),
        args: vec!["-c".to_string(), REMOTE_SHELL.to_string()],
        cwd: spec.cwd.clone().filter(|cwd| !cwd.is_empty()),
        env: vec![("BOO_TERM".to_string(), "1".to_string())],
        size,
    }
}

/// A remote tab's foreground program from the host listing; the remote pid is
/// left out because it names nothing on this machine.
#[cfg(unix)]
fn remote_foreground(
    id: &str,
    lookup: impl FnOnce(&str) -> Option<crate::remote_hosts::Foreground>,
) -> Option<ForegroundProcess> {
    let foreground = lookup(id)?;
    Some(ForegroundProcess { name: foreground.name, cmd: foreground.cmd, pid: None })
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

    fn entry(id: &str, alive: bool, clients: u16) -> boo_ptyd::proto::Entry {
        boo_ptyd::proto::Entry {
            id: id.into(),
            pid: 1,
            cwd: None,
            alive,
            cols: 80,
            rows: 24,
            exit_code: None,
            clients,
            fg_pid: 0,
            fg_name: String::new(),
            fg_cmd: String::new(),
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_remote_foreground_has_a_name_and_no_local_pid() {
        use crate::remote_hosts::Foreground;
        let found = remote_foreground("t1", |id| {
            assert_eq!(id, "t1");
            Some(Foreground { shell_pid: 10, pid: 77, name: "claude".into(), cmd: "claude --resume".into() })
        })
        .unwrap();
        assert_eq!(found.pid, None);
        assert_eq!(found.name, "claude");
        assert_eq!(found.agent_kind(), Some(boo_core::agents::kind::AgentKind::ClaudeCode));
        assert_eq!(remote_foreground("gone", |_| None), None);
    }

    #[test]
    fn only_alive_unreferenced_unattached_terminals_are_orphans() {
        let entries = [
            entry("orphan", true, 0),
            entry("used", true, 0),
            entry("attached", true, 1),
            entry("dead", false, 0),
            entry("old-daemon", true, boo_ptyd::proto::CLIENTS_UNKNOWN),
        ];
        let referenced: HashSet<String> = ["used".to_string()].into();
        assert_eq!(orphans(&entries, &referenced), vec!["orphan".to_string()]);
    }

    #[test]
    fn the_lost_notice_is_dim_and_names_the_host() {
        let notice = lost_notice("devbox");
        assert!(notice.contains("devbox"));
        assert!(notice.contains("\x1b[2m") && notice.ends_with("\x1b[0m\r\n"));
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

    #[test]
    fn daemon_socket_follows_the_control_socket() {
        if std::env::var_os("BOO_PTYD_SOCK").is_some() {
            return;
        }
        let derive = |path: &str| daemon_socket_for(std::path::Path::new(path));
        assert_eq!(derive("/h/.boo/run/boo.sock"), PathBuf::from("/h/.boo/run/ptyd.sock"));
        assert_eq!(derive("/h/.boo/run/boo-dev.sock"), PathBuf::from("/h/.boo/run/ptyd-dev.sock"));
        assert_eq!(derive("/tmp/x.sock"), PathBuf::from("/tmp/ptyd-x.sock"));
    }

    /// Terminals in the daemon outlive the frontend: a new one reattaches by the saved id and a
    /// closed tab ends its terminal.
    #[cfg(unix)]
    #[test]
    fn persistent_terminals_survive_the_frontend_and_end_on_close() {
        use boo_ptyd::server::{Config, Server};
        let dir = std::env::temp_dir().join(format!("ba-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("s");
        let server = Server::bind(Config::new(&socket)).unwrap();
        let handle = std::thread::spawn(move || server.run().unwrap());
        let client = DaemonClient::connect(&socket).unwrap();

        let tab = Id::new();
        let mut first = PtyFrontend::new(None).with_shell("/bin/sh");
        first.daemon = Some(client.clone());
        assert!(first.open_terminal(tab, "/tmp", None));
        assert!(first.send_text(tab, "echo persisted-mark", true));
        assert!(wait_for(&first, tab, |screen| screen.contains("persisted-mark")));
        let id = terminal_ids().get(&tab).cloned().expect("tab registered");
        let token = first.terminals.get(&tab).unwrap().token.clone();
        assert_eq!(token, id, "the id doubles as the token");
        drop(first);
        assert!(client.list().unwrap().iter().any(|entry| entry.id == id && entry.alive));

        let mut second = PtyFrontend::new(None).with_shell("/bin/sh");
        second.daemon = Some(client.clone());
        assert!(second.open_terminal(tab, "/tmp", None));
        assert!(wait_for(&second, tab, |screen| screen.contains("persisted-mark")));
        assert_eq!(second.tab_for_token(&id), Some(tab));

        second.close_terminal(tab);
        assert!(!terminal_ids().contains_key(&tab));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !client.list().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(client.list().unwrap().is_empty());
        client.shutdown().unwrap();
        handle.join().unwrap();
    }
}
