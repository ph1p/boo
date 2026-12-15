//! A PTY wired to a [`Terminal`]: a thread feeds output in and writes query replies back.

use std::cell::Cell;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use crate::backend::{local_feeds, Backend, Feed, Feeds, VirtualPty};
use crate::control_mode::{ControlScanner, Scanned};
use crate::pty::{ExitStatus, Pty, SpawnOptions};
use crate::terminal::{TermEvent, Terminal};
use crate::TermSize;

/// How much replayed output is fed to the screen per lock.
const REPLAY_CHUNK: usize = 64 * 1024;

#[derive(Default)]
struct State {
    events: Vec<TermEvent>,
    exit: Option<ExitStatus>,
}

/// What a [`Session`] reports to its output tap (see [`Session::set_tap`]).
pub enum TapEvent<'a> {
    /// Raw bytes the program wrote, before the emulator parses them.
    Output(&'a [u8]),
    /// The screen changed size.
    Resize(TermSize),
}

/// A callback that sees every [`TapEvent`]; used to record sessions.
pub type Tap = Box<dyn FnMut(TapEvent<'_>) + Send>;

/// A callback that sees the raw output bytes; see [`Session::set_output_tap`].
pub type OutputTap = Box<dyn FnMut(&[u8]) + Send>;

/// A step in a terminal's start, for timing how soon it responds (see
/// [`Session::on_milestone`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Milestone {
    /// A reattach rebuilt the old screen from the daemon's replay.
    Replayed,
    /// The program wrote its first live output.
    FirstOutput,
    /// The shell's line editor is up (bracketed paste on): typing works.
    LineEditor,
}

impl Milestone {
    pub fn label(self) -> &'static str {
        match self {
            Milestone::Replayed => "replay rebuilt",
            Milestone::FirstOutput => "first output",
            Milestone::LineEditor => "line editor ready",
        }
    }

    fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// A callback that sees each [`Milestone`] once, with when it was reached.
pub type MilestoneSink = Box<dyn Fn(Milestone, Instant) + Send>;

/// The milestones reached so far, and who hears of the next ones.
#[derive(Default)]
struct Milestones {
    seen: Vec<(Milestone, Instant)>,
    sink: Option<MilestoneSink>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    tap: Mutex<Option<Tap>>,
    /// A second tap for the output alone, independent of [`Shared::tap`]
    /// (the recorder owns that one): rules watch output through it.
    output_tap: Mutex<Option<OutputTap>>,
    /// The waker ran and nobody drew the screen since ([`Session::drawn`]):
    /// more output needs no new wake. Keeps a hidden tab from redrawing the
    /// window, and a busy one to one wake per frame.
    asleep: AtomicBool,
    /// `Some` while a reattach replays old output: the screen must keep the
    /// size that output was written at, so a resize asked meanwhile waits
    /// here (the last one wins) until the replay is done.
    replaying: Mutex<Option<Option<TermSize>>>,
    /// `Some` while Boo types a launch command: input typed meanwhile
    /// ([`Session::write_input`]) waits here and goes out after it.
    held: Mutex<Option<Vec<Input>>>,
    /// About how many characters the user typed on the line since its
    /// last Return ([`draft_after`]).
    drafted: AtomicUsize,
    /// Sees a tmux control-mode stream ([`Session::set_control_sink`]).
    control: Mutex<Option<Arc<dyn ControlSink>>>,
    /// The output is a control-mode stream right now.
    controlling: AtomicBool,
    /// [`Milestone::bit`]s reached: a reached one costs one atomic load.
    reached: AtomicU8,
    milestones: Mutex<Milestones>,
}

/// What a [`ControlSink`] hears about a `tmux -CC` control-mode stream.
pub enum ControlEvent<'a> {
    /// tmux entered control mode.
    Enter,
    /// One notification or reply line, without its line ending.
    Line(&'a [u8]),
    /// Keys the user typed into the terminal while control mode runs; they
    /// never reach tmux, which would read them as commands.
    Input(&'a [u8]),
    /// Control mode ended, or its program exited.
    Exit,
}

/// Receives a session's control-mode stream.
pub trait ControlSink: Send + Sync {
    fn event(&self, event: ControlEvent<'_>);
}

/// Output for a virtual session ([`Session::start_virtual`]). Dropping it
/// ends the reader thread without an exit.
pub struct VirtualFeed {
    tx: mpsc::Sender<Feed>,
}

impl VirtualFeed {
    /// Bytes the program wrote.
    pub fn output(&self, bytes: Vec<u8>) {
        let _ = self.tx.send(Feed::Output(bytes));
    }

    /// The program ended.
    pub fn exit(&self, code: u32) {
        let _ = self.tx.send(Feed::Exit(ExitStatus { code, signal: None }));
    }
}

/// Input kept while held.
enum Input {
    Typed(Vec<u8>),
    /// Bracketed or not by the mode when it goes out: the launch ahead of
    /// it may start a program that turns bracketed paste on.
    Pasted(String),
}

impl Shared {
    /// Whether output should run the waker: the first output since the
    /// screen was last drawn does, and output with events always does.
    fn should_wake(&self, has_events: bool) -> bool {
        let first = !self.asleep.swap(true, Ordering::AcqRel);
        first || has_events
    }

    /// Records `milestone` the first time only, and tells the sink.
    fn reach(&self, milestone: Milestone) {
        if self.reached.fetch_or(milestone.bit(), Ordering::AcqRel) & milestone.bit() != 0 {
            return;
        }
        let at = Instant::now();
        let mut milestones = self.milestones.lock().unwrap_or_else(|e| e.into_inner());
        milestones.seen.push((milestone, at));
        if let Some(sink) = &milestones.sink {
            sink(milestone, at);
        }
    }

    fn reached(&self, milestone: Milestone) -> bool {
        self.reached.load(Ordering::Acquire) & milestone.bit() != 0
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A running program and its emulated screen. Dropping a local session kills
/// the program; dropping one backed by the daemon only detaches from it.
pub struct Session {
    backend: Arc<Backend>,
    terminal: Arc<Mutex<Terminal>>,
    shared: Arc<Shared>,
}

impl Session {
    /// Spawns `opts` with `scrollback` lines of history.
    pub fn spawn(opts: SpawnOptions, scrollback: usize) -> io::Result<Session> {
        Self::spawn_with_waker(opts, scrollback, || {})
    }

    /// Like [`Session::spawn`]; `waker` runs on the reader thread after new output or exit (e.g. to redraw).
    pub fn spawn_with_waker(
        opts: SpawnOptions,
        scrollback: usize,
        waker: impl Fn() + Send + 'static,
    ) -> io::Result<Session> {
        let size = opts.size;
        let (pty, rx) = Pty::spawn(opts)?;
        Self::start(Backend::Local(pty), local_feeds(rx), size, None, false, scrollback, true, waker)
    }

    /// Starts `opts` as terminal `id` in the `boo-server` server, which keeps it
    /// running when this session (or the whole app) goes away.
    #[cfg(unix)]
    pub fn spawn_in_daemon(
        client: &crate::DaemonClient,
        id: &str,
        opts: SpawnOptions,
        scrollback: usize,
        waker: impl Fn() + Send + 'static,
    ) -> io::Result<Session> {
        Self::spawn_in_daemon_env(client, id, opts, scrollback, true, waker)
    }

    /// [`Session::spawn_in_daemon`] for a daemon on another machine: none of
    /// this process's environment is sent, only `opts.env` (the daemon adds
    /// `TERM` and `COLORTERM`).
    #[cfg(unix)]
    pub fn spawn_in_remote_daemon(
        client: &crate::DaemonClient,
        id: &str,
        opts: SpawnOptions,
        scrollback: usize,
        waker: impl Fn() + Send + 'static,
    ) -> io::Result<Session> {
        Self::spawn_in_daemon_env(client, id, opts, scrollback, false, waker)
    }

    #[cfg(unix)]
    fn spawn_in_daemon_env(
        client: &crate::DaemonClient,
        id: &str,
        opts: SpawnOptions,
        scrollback: usize,
        inherit_env: bool,
        waker: impl Fn() + Send + 'static,
    ) -> io::Result<Session> {
        use boo_server::proto::SpawnReq;
        // Local spawns inherit our environment; the daemon has its own, so send ours.
        let mut env: Vec<(String, String)> = if inherit_env {
            std::env::vars().filter(|(name, _)| name != "TERM" && name != "COLORTERM").collect()
        } else {
            Vec::new()
        };
        env.extend(opts.env.iter().cloned());
        let req = SpawnReq {
            id: id.to_string(),
            program: opts.program.clone().unwrap_or_else(crate::default_shell),
            args: opts.args.clone(),
            cwd: opts.cwd.clone(),
            env,
            cols: opts.size.cols.max(1),
            rows: opts.size.rows.max(1),
        };
        let pid = client.spawn(&req)?;
        let (replay, rx) = client.attach(id, 0, 0)?;
        let backend = Backend::Daemon(crate::backend::Daemon { client: client.clone(), id: id.to_string(), pid });
        // What the program wrote before we attached is ordinary output.
        let feeds = crate::backend::daemon_feeds(replay.bytes, false, rx);
        Self::start(backend, feeds, opts.size, None, false, scrollback, true, waker)
    }

    /// Reattaches to terminal `id` that is still alive in the daemon, at
    /// `size`; its recent output rebuilds the screen. Fails when it is gone.
    #[cfg(unix)]
    pub fn attach_daemon(
        client: &crate::DaemonClient,
        id: &str,
        size: TermSize,
        scrollback: usize,
        waker: impl Fn() + Send + 'static,
    ) -> io::Result<Session> {
        let (replay, rx) = client.attach(id, size.cols.max(1), size.rows.max(1))?;
        if !replay.alive {
            client.detach(id);
            return Err(io::Error::new(io::ErrorKind::NotFound, "terminal is gone"));
        }
        let backend =
            Backend::Daemon(crate::backend::Daemon { client: client.clone(), id: id.to_string(), pid: replay.pid });
        // The replay was written for the size the program ran at. Feeding it to an emulator of
        // another size garbles it, so the emulator starts at the old size and is resized after.
        let ran_at = TermSize { cols: replay.cols.max(1), rows: replay.rows.max(1) };
        let replay_size = (ran_at != size).then_some(ran_at);
        let replaying = !replay.bytes.is_empty();
        let feeds = crate::backend::daemon_feeds(replay.bytes, true, rx);
        Self::start(backend, feeds, size, replay_size, replaying, scrollback, true, waker)
    }

    #[allow(clippy::too_many_arguments)]
    fn start(
        backend: Backend,
        feeds: Feeds,
        size: TermSize,
        replay_size: Option<TermSize>,
        replaying: bool,
        scrollback: usize,
        host: bool,
        waker: impl Fn() + Send + 'static,
    ) -> io::Result<Session> {
        let terminal = Arc::new(Mutex::new(Terminal::new(replay_size.unwrap_or(size), scrollback)));
        let backend = Arc::new(backend);
        let shared = Arc::new(Shared::default());
        if replaying {
            *shared.replaying.lock().unwrap_or_else(|e| e.into_inner()) = Some(None);
        }

        let weak: Weak<Backend> = Arc::downgrade(&backend);
        let term = Arc::clone(&terminal);
        let state = Arc::clone(&shared);
        let replay_size = Cell::new(replay_size);
        thread::Builder::new().name("boo-session".into()).spawn(move || {
            // Only a program running here can start tmux control mode; a
            // virtual terminal's output already comes out of one.
            let mut scanner = host.then(ControlScanner::default);
            let output = |bytes: &[u8]| {
                if let Some(tap) = state.tap.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                    tap(TapEvent::Output(bytes));
                }
                if let Some(tap) = state.output_tap.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                    tap(bytes);
                }
                state.reach(Milestone::FirstOutput);
                let mut editor = false;
                let events = {
                    let mut term = term.lock().unwrap_or_else(|e| e.into_inner());
                    // No replay came first (the ring was empty): nothing to reflow, just resize.
                    if let Some(ran_at) = replay_size.take() {
                        if term.size() == ran_at {
                            term.resize(size);
                        }
                    }
                    term.feed(bytes);
                    if !state.reached(Milestone::LineEditor) {
                        editor = term.modes().bracketed_paste;
                    }
                    term.drain_events()
                };
                if editor {
                    state.reach(Milestone::LineEditor);
                }
                let mut rest = Vec::with_capacity(events.len());
                for event in events {
                    match event {
                        // A virtual terminal's far end (tmux) answers queries
                        // itself; a reply from here would arrive there as typing.
                        TermEvent::PtyWrite(reply) => {
                            if host {
                                if let Some(backend) = weak.upgrade() {
                                    let _ = backend.write(reply.as_bytes());
                                }
                            }
                        }
                        other => rest.push(other),
                    }
                }
                let has_events = !rest.is_empty();
                state.lock().events.extend(rest);
                state.changed.notify_all();
                if state.should_wake(has_events) {
                    waker();
                }
            };
            let control = |event: ControlEvent<'_>| {
                match event {
                    ControlEvent::Enter => state.controlling.store(true, Ordering::Release),
                    ControlEvent::Exit => state.controlling.store(false, Ordering::Release),
                    _ => {}
                }
                let sink = state.control.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if let Some(sink) = sink {
                    sink.event(event);
                }
                // Always wakes: the app acts on what tmux reports even while
                // nobody draws this tab.
                state.should_wake(true);
                waker();
            };
            for feed in feeds {
                match feed {
                    Feed::Replay(bytes) => {
                        // Old control-mode lines would replay commands long done:
                        // only the plain output rebuilds the screen.
                        let plain: Vec<u8> = match scanner.as_mut() {
                            Some(scanner) => scanner
                                .scan(&bytes)
                                .into_iter()
                                .filter_map(|item| match item {
                                    Scanned::Bytes(bytes) => Some(bytes),
                                    _ => None,
                                })
                                .flatten()
                                .collect(),
                            None => bytes,
                        };
                        // In pieces, so the UI can lock the screen to draw between
                        // them: a long scrollback never freezes it.
                        let mut events = Vec::new();
                        for chunk in plain.chunks(REPLAY_CHUNK) {
                            let mut term = term.lock().unwrap_or_else(|e| e.into_inner());
                            term.feed(chunk);
                            events.extend(term.drain_events());
                        }
                        {
                            let mut term = term.lock().unwrap_or_else(|e| e.into_inner());
                            // Now that the old screen is rebuilt, reflow it to the size we run at,
                            // or to the last one asked for while it was rebuilt.
                            replay_size.set(None);
                            let asked = state.replaying.lock().unwrap_or_else(|e| e.into_inner()).take().flatten();
                            let target = asked.unwrap_or(size);
                            if term.size() != target {
                                term.resize(target);
                            }
                            events.extend(term.drain_events());
                        }
                        // Old output must not answer queries, ring bells or restart rules;
                        // only the title and directory it set are worth keeping.
                        let kept: Vec<TermEvent> = events
                            .into_iter()
                            .filter(|e| matches!(e, TermEvent::Title(_) | TermEvent::Cwd(_)))
                            .collect();
                        state.reach(Milestone::Replayed);
                        state.lock().events.extend(kept);
                        state.changed.notify_all();
                        if state.should_wake(true) {
                            waker();
                        }
                    }
                    Feed::Output(bytes) => match scanner.as_mut() {
                        None => output(&bytes),
                        Some(scanner) => {
                            for item in scanner.scan(&bytes) {
                                match item {
                                    Scanned::Bytes(bytes) => output(&bytes),
                                    Scanned::Enter => control(ControlEvent::Enter),
                                    Scanned::Line(line) => control(ControlEvent::Line(&line)),
                                    Scanned::Exit => control(ControlEvent::Exit),
                                }
                            }
                        }
                    },
                    Feed::Exit(status) => {
                        if state.controlling.load(Ordering::Acquire) {
                            control(ControlEvent::Exit);
                        }
                        state.lock().exit = Some(status);
                        state.changed.notify_all();
                        waker();
                        break;
                    }
                }
            }
        })?;
        Ok(Session { backend, terminal, shared })
    }

    /// A terminal whose program runs elsewhere (see [`VirtualPty`]): input
    /// and resizes go to `pty`, output comes in through the returned feed.
    /// Its output never answers terminal queries; the far end does.
    pub fn start_virtual(
        pty: Arc<dyn VirtualPty>,
        size: TermSize,
        scrollback: usize,
        waker: impl Fn() + Send + 'static,
    ) -> io::Result<(Session, VirtualFeed)> {
        let (tx, rx) = mpsc::channel();
        let feeds: Feeds = Box::new(rx.into_iter());
        let session = Self::start(Backend::Virtual(pty), feeds, size, None, false, scrollback, false, waker)?;
        Ok((session, VirtualFeed { tx }))
    }

    /// Installs (or with `None` removes) what sees a `tmux -CC` control-mode
    /// stream in the output, and the input typed while it runs. Calls come
    /// from the reader thread and the input path.
    pub fn set_control_sink(&self, sink: Option<Arc<dyn ControlSink>>) {
        *self.shared.control.lock().unwrap_or_else(|e| e.into_inner()) = sink;
    }

    /// Whether the program's output is a tmux control-mode stream.
    pub fn in_control_mode(&self) -> bool {
        self.shared.controlling.load(Ordering::Acquire)
    }

    /// Whether this terminal's program runs elsewhere (see [`Session::start_virtual`]).
    pub fn is_virtual(&self) -> bool {
        matches!(*self.backend, Backend::Virtual(_))
    }

    /// Installs (or with `None` removes) the callback that sees raw output and resizes.
    /// It runs on the reader thread; keep it cheap.
    pub fn set_tap(&self, tap: Option<Tap>) {
        *self.shared.tap.lock().unwrap_or_else(|e| e.into_inner()) = tap;
    }

    /// Installs (or with `None` removes) a callback that sees each chunk of
    /// raw output before the emulator parses it. It runs on the reader
    /// thread, so it should only copy the bytes.
    pub fn set_output_tap(&self, tap: Option<OutputTap>) {
        *self.shared.output_tap.lock().unwrap_or_else(|e| e.into_inner()) = tap;
    }

    /// Whether the terminal echoes input (false at a password prompt);
    /// `None` when unknown.
    pub fn echoes(&self) -> Option<bool> {
        self.backend.echoes()
    }

    /// The current grid size.
    pub fn size(&self) -> TermSize {
        self.term().size()
    }

    /// The local PTY; `None` for a terminal living in the daemon.
    pub fn pty(&self) -> Option<&Pty> {
        self.backend.local()
    }

    /// The daemon terminal id, `None` for a local session.
    pub fn terminal_id(&self) -> Option<&str> {
        self.backend.terminal_id()
    }

    /// Calls `sink` for each [`Milestone`] of this terminal's start: at once
    /// for those already reached, then as the rest are.
    pub fn on_milestone(&self, sink: impl Fn(Milestone, Instant) + Send + 'static) {
        let mut milestones = self.shared.milestones.lock().unwrap_or_else(|e| e.into_inner());
        for &(milestone, at) in &milestones.seen {
            sink(milestone, at);
        }
        milestones.sink = Some(Box::new(sink));
    }

    /// Call before reading the screen to draw it: the next output runs the
    /// waker again. A session whose screen nobody draws (a hidden tab) wakes
    /// once after output and then only for events (title, bell, cwd) and exit.
    pub fn drawn(&self) {
        self.shared.asleep.store(false, Ordering::Release);
    }

    /// The emulator, shared with the reader thread; lock it briefly.
    pub fn terminal(&self) -> Arc<Mutex<Terminal>> {
        Arc::clone(&self.terminal)
    }

    fn term(&self) -> MutexGuard<'_, Terminal> {
        self.terminal.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        self.backend.write(bytes)
    }

    /// Writes what the user typed, or keeps it while input is held
    /// ([`Session::hold_input`]).
    pub fn write_input(&self, bytes: &[u8]) -> io::Result<()> {
        self.input(Input::Typed(bytes.to_vec()))
    }

    /// Whether the user typed on the line and did not send it yet: text
    /// typed for them now would join it. A guess from their keys.
    pub fn has_draft(&self) -> bool {
        self.shared.drafted.load(Ordering::Relaxed) > 0
    }

    /// Pastes what the user pasted ([`Session::paste`]), or keeps it while
    /// input is held.
    pub fn paste_input(&self, text: &str) -> io::Result<()> {
        self.input(Input::Pasted(text.to_string()))
    }

    fn input(&self, input: Input) -> io::Result<()> {
        if self.in_control_mode() {
            let sink = self.shared.control.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let (Some(sink), Input::Typed(bytes)) = (sink, &input) {
                sink.event(ControlEvent::Input(bytes));
            }
            return Ok(());
        }
        // Written under the lock, so a release cannot flush after it.
        let mut held = self.held();
        let count = self.shared.drafted.load(Ordering::Relaxed);
        let count = match &input {
            Input::Typed(bytes) => draft_after(count, bytes),
            Input::Pasted(text) => count + text.chars().filter(|c| !c.is_control()).count(),
        };
        self.shared.drafted.store(count, Ordering::Relaxed);
        match held.as_mut() {
            Some(kept) => {
                kept.push(input);
                Ok(())
            }
            None => self.send(&input),
        }
    }

    fn send(&self, input: &Input) -> io::Result<()> {
        match input {
            Input::Typed(bytes) => self.backend.write(bytes),
            Input::Pasted(text) => self.paste(text),
        }
    }

    /// Keeps typed input back until [`Session::release_input`], so it cannot
    /// overtake text Boo is about to type for the user.
    pub fn hold_input(&self) {
        self.held().get_or_insert_with(Vec::new);
    }

    /// Writes the input kept since [`Session::hold_input`] and stops holding.
    pub fn release_input(&self) {
        let mut held = self.held();
        for input in held.take().unwrap_or_default() {
            let _ = self.send(&input);
        }
    }

    fn held(&self) -> MutexGuard<'_, Option<Vec<Input>>> {
        self.shared.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Writes `text` as a paste rather than typing: bracketed when the
    /// program asked for bracketed paste, so a multi-line paste does not
    /// submit line by line.
    pub fn paste(&self, text: &str) -> io::Result<()> {
        self.write(&paste_bytes(text, self.bracketed_paste()))
    }

    /// Whether the program asked for bracketed paste.
    pub fn bracketed_paste(&self) -> bool {
        self.term().modes().bracketed_paste
    }

    /// Writes `bytes` to the emulator only, as if the program had printed them: the
    /// program never sees them. For notices that come from Boo, not from the program.
    pub fn feed_local(&self, bytes: &[u8]) {
        self.term().feed(bytes);
    }

    /// Resizes both the PTY and the emulator.
    pub fn resize(&self, size: TermSize) -> io::Result<()> {
        let deferred = match self.shared.replaying.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            // Asked again each frame while the screen keeps its old size: once is enough.
            Some(asked) if *asked == Some(size) => return Ok(()),
            Some(asked) => {
                *asked = Some(size);
                true
            }
            None => false,
        };
        // The guard is gone before the screen is locked: the replay holds the screen while it
        // ends the wait, so the two locks are never taken the other way round.
        if !deferred {
            self.term().resize(size);
        }
        if let Some(tap) = self.shared.tap.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            tap(TapEvent::Resize(size));
        }
        self.backend.resize(size)
    }

    /// The visible screen as text (see [`Terminal::visible_text`]).
    pub fn read_text(&self) -> String {
        self.term().visible_text()
    }

    /// Scrolls the view into history (positive) or back down (negative); see [`Terminal::scroll_lines`].
    pub fn scroll_lines(&self, delta: i32) {
        self.term().scroll_lines(delta);
    }

    pub fn scroll_to_bottom(&self) {
        self.term().scroll_to_bottom();
    }

    pub fn display_offset(&self) -> usize {
        self.term().display_offset()
    }

    /// The selected text, if any (see [`Terminal::selection_text`]).
    pub fn selection_text(&self) -> Option<String> {
        self.term().selection_text()
    }

    pub fn title(&self) -> Option<String> {
        self.term().title()
    }

    pub fn cwd(&self) -> Option<String> {
        self.term().cwd()
    }

    pub fn pid(&self) -> Option<u32> {
        self.backend.pid()
    }

    pub fn kill(&self) -> io::Result<()> {
        self.backend.kill()
    }

    /// Ends the program for good. A daemon terminal needs this when its tab
    /// closes, because dropping the session only detaches.
    pub fn terminate(&self) {
        let _ = self.backend.kill();
    }

    /// Terminal events (title, bell, clipboard, cwd) since the last call. Query replies are already answered.
    pub fn drain_events(&self) -> Vec<TermEvent> {
        std::mem::take(&mut self.shared.lock().events)
    }

    /// The exit status once the program has exited and its output has been fed.
    pub fn exit_status(&self) -> Option<ExitStatus> {
        self.shared.lock().exit.clone()
    }

    /// Blocks until the program exits or `timeout` passes.
    pub fn wait_exit(&self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.lock();
        while state.exit.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            state = self.shared.changed.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        state.exit.clone()
    }

    /// Blocks until `pred(visible text)` holds or `timeout` passes; returns whether it held.
    pub fn wait_for_text(&self, timeout: Duration, pred: impl Fn(&str) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if pred(&self.read_text()) {
                return true;
            }
            let state = self.shared.lock();
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || state.exit.is_some() {
                drop(state);
                return pred(&self.read_text());
            }
            // Woken by new output; the short cap covers output that landed between the check and the wait.
            let _ = self.shared.changed.wait_timeout(state, left.min(Duration::from_millis(50)));
        }
    }
}

/// `count` characters on the line, after the user typed `bytes`. Return,
/// Ctrl+C and Ctrl+U end the line; Backspace and Delete take one character.
/// Keys that delete an unknown amount (Ctrl+W, Alt+Backspace) change
/// nothing, so a draft is never taken for an empty line.
fn draft_after(mut count: usize, bytes: &[u8]) -> usize {
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' | b'\n' | 0x03 | 0x15 => count = 0,
            0x08 | 0x7f => count = count.saturating_sub(1),
            // A key sequence (arrows, F-keys) or Alt+key: skip it whole.
            0x1b => {
                i += 1;
                if matches!(bytes.get(i), Some(b'[' | b'O')) {
                    let start = i + 1;
                    i = start;
                    while bytes.get(i).is_some_and(|b| !(0x40..=0x7e).contains(b)) {
                        i += 1;
                    }
                    if bytes.get(start..=i) == Some(b"3~") {
                        count = count.saturating_sub(1);
                    }
                }
            }
            // Counts characters, not the continuation bytes of UTF-8.
            b if b >= 0x20 && b & 0xc0 != 0x80 => count += 1,
            _ => {}
        }
        i += 1;
    }
    count
}

const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";

/// Pasted text as bytes for the PTY: line breaks become CR like a typed
/// Enter; `bracketed` wraps the text in `ESC [ 200 ~ … ESC [ 201 ~`, and
/// the text cannot end the bracket early.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let inner = text.replace(PASTE_END, "").replace(PASTE_START, "");
        format!("{PASTE_START}{inner}{PASTE_END}").into_bytes()
    } else {
        text.replace('\x1b', "").into_bytes()
    }
}

#[cfg(test)]
mod paste_tests {
    use super::{draft_after, paste_bytes};

    #[test]
    fn paste_brackets_and_turns_newlines_into_returns() {
        assert_eq!(paste_bytes("a\nb", true), b"\x1b[200~a\rb\x1b[201~".to_vec());
        assert_eq!(paste_bytes("a\r\nb\x1b[201~", true), b"\x1b[200~a\rb\x1b[201~".to_vec());
        assert_eq!(paste_bytes("a\n\x1bb", false), b"a\rb".to_vec());
    }

    #[test]
    fn a_draft_is_counted_from_the_keys() {
        assert_eq!(draft_after(0, "héllo".as_bytes()), 5);
        assert_eq!(draft_after(5, b"\x7f\x7f"), 3);
        assert_eq!(draft_after(1, b"\x7f\x7f"), 0);
        assert_eq!(draft_after(3, b"\r"), 0);
        assert_eq!(draft_after(3, b"\x03"), 0);
        assert_eq!(draft_after(3, b"\x15"), 0);
        // Arrows and Alt+Return move or add a line, they send nothing.
        assert_eq!(draft_after(3, b"\x1b[D\x1bOA\x1b\r"), 3);
        assert_eq!(draft_after(3, b"\x1b[3~"), 2);
        assert_eq!(draft_after(3, b"\x1b[1;5D"), 3);
        // Ctrl+W deletes an unknown amount: still a draft.
        assert_eq!(draft_after(3, b"\x17"), 3);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> SpawnOptions {
        SpawnOptions {
            program: Some("/bin/sh".into()),
            args: vec!["-c".into(), script.into()],
            size: TermSize::new(40, 10),
            ..SpawnOptions::default()
        }
    }

    const WAIT: Duration = Duration::from_secs(10);

    /// Records what a control sink hears, as text.
    #[derive(Default)]
    struct Heard(Mutex<Vec<String>>);

    impl ControlSink for Heard {
        fn event(&self, event: ControlEvent<'_>) {
            let text = match event {
                ControlEvent::Enter => "enter".to_string(),
                ControlEvent::Line(line) => String::from_utf8_lossy(line).into_owned(),
                ControlEvent::Input(bytes) => format!("input {}", String::from_utf8_lossy(bytes)),
                ControlEvent::Exit => "exit".to_string(),
            };
            self.0.lock().unwrap().push(text);
        }
    }

    #[test]
    fn control_mode_goes_to_the_sink_not_the_screen() {
        let heard = Arc::new(Heard::default());
        // Waits for a line, so the sink is installed before the stream starts.
        let script =
            r"read go; printf 'before\033P1000p%%begin 1 1 0\n%%end 1 1 0\n'; read key; printf '%%exit\n\033\\after'";
        let session = Session::spawn(sh(script), 100).unwrap();
        session.set_control_sink(Some(heard.clone()));
        session.write(b"\r").unwrap();
        let deadline = Instant::now() + WAIT;
        while !session.in_control_mode() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(session.in_control_mode());
        // Typed keys go to the sink while tmux runs; the program never sees them.
        session.write_input(b"q").unwrap();
        session.write(b"\r").unwrap();
        assert!(session.wait_for_text(WAIT, |t| t.contains("after")), "screen: {:?}", session.read_text());
        assert!(session.wait_exit(WAIT).is_some());
        let text = session.read_text();
        assert!(text.contains("before") && !text.contains("%begin"), "screen: {text:?}");
        assert!(!session.in_control_mode());
        assert_eq!(*heard.0.lock().unwrap(), ["enter", "%begin 1 1 0", "%end 1 1 0", "input q", "%exit", "exit"]);
    }

    /// Records what reaches a virtual terminal's far end.
    #[derive(Default)]
    struct FarEnd(Mutex<Vec<String>>);

    impl VirtualPty for FarEnd {
        fn write(&self, bytes: &[u8]) -> io::Result<()> {
            self.0.lock().unwrap().push(format!("write {}", String::from_utf8_lossy(bytes)));
            Ok(())
        }

        fn resize(&self, size: TermSize) {
            self.0.lock().unwrap().push(format!("resize {}x{}", size.cols, size.rows));
        }

        fn close(&self) {
            self.0.lock().unwrap().push("close".into());
        }
    }

    #[test]
    fn virtual_session_feeds_and_forwards() {
        let far = Arc::new(FarEnd::default());
        let (session, feed) = Session::start_virtual(far.clone(), TermSize::new(40, 10), 100, || {}).unwrap();
        // A device-attributes query is tmux's to answer, not ours.
        feed.output(b"hello\x1b[c".to_vec());
        assert!(session.wait_for_text(WAIT, |t| t.contains("hello")));
        session.write_input(b"x").unwrap();
        session.resize(TermSize::new(30, 5)).unwrap();
        session.terminate();
        feed.exit(0);
        assert!(session.wait_exit(WAIT).is_some());
        assert_eq!(*far.0.lock().unwrap(), ["write x", "resize 30x5", "close"]);
        assert!(session.pid().is_none());
    }

    #[test]
    fn printf_shows_text_and_reports_exit() {
        let session = Session::spawn(sh("printf hi"), 100).unwrap();
        assert!(session.pid().is_some());
        assert!(session.wait_for_text(WAIT, |t| t.contains("hi")), "screen: {:?}", session.read_text());
        let status = session.wait_exit(WAIT).expect("exit reported");
        assert!(status.success(), "{status:?}");
        assert_eq!(session.read_text(), "hi");
    }

    /// The start milestones reach a sink set late, once each, in order.
    #[test]
    fn milestones_report_output_and_line_editor() {
        let session = Session::spawn(sh("printf hi; printf '\\033[?2004h'; sleep 0.2"), 100).unwrap();
        assert!(session.wait_for_text(WAIT, |t| t.contains("hi")));
        session.wait_exit(WAIT).expect("exit reported");
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&heard);
        session.on_milestone(move |milestone, _| sink.lock().unwrap().push(milestone));
        assert_eq!(*heard.lock().unwrap(), [Milestone::FirstOutput, Milestone::LineEditor]);
    }

    #[test]
    fn output_tap_sees_raw_bytes() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        // The program waits for input, so the tap is in place before it prints.
        let session = Session::spawn(sh("read x; printf '\\033[1mbold\\033[0m'"), 100).unwrap();
        let sink = Arc::clone(&seen);
        session.set_output_tap(Some(Box::new(move |bytes: &[u8]| sink.lock().unwrap().extend_from_slice(bytes))));
        session.write(b"go\n").unwrap();
        session.wait_exit(WAIT).expect("exit reported");
        let seen = seen.lock().unwrap();
        assert!(seen.windows(12).any(|w| w == b"\x1b[1mbold\x1b[0m"), "{:?}", String::from_utf8_lossy(&seen));
    }

    #[cfg(unix)]
    #[test]
    fn echo_follows_stty() {
        let session = Session::spawn(sh("stty -echo; printf off; read x; stty echo; printf on; read y"), 100).unwrap();
        assert!(session.wait_for_text(WAIT, |t| t.contains("off")));
        assert_eq!(session.echoes(), Some(false));
        session.write(b"\n").unwrap();
        assert!(session.wait_for_text(WAIT, |t| t.contains("on")));
        assert_eq!(session.echoes(), Some(true));
        session.write(b"\n").unwrap();
    }

    /// Held input goes out in order, and a paste is bracketed by the mode
    /// when it is released, not when it was made.
    #[cfg(unix)]
    #[test]
    fn held_input_is_released_in_order_with_the_mode_of_then() {
        let session = Session::spawn(sh("stty -echo; read go; printf '\\033[?2004hready\\n'; cat -v"), 100).unwrap();
        session.hold_input();
        session.paste_input("one").unwrap();
        session.write_input(b"|two\n").unwrap();
        session.write(b"\n").unwrap();
        assert!(session.wait_for_text(WAIT, |t| t.contains("ready")));
        session.release_input();
        assert!(session.wait_for_text(WAIT, |t| t.contains("^[[200~one^[[201~|two")));
    }

    #[test]
    fn exit_code_and_title() {
        let session = Session::spawn(sh("printf '\\033]2;boo\\007'; exit 3"), 100).unwrap();
        let status = session.wait_exit(WAIT).expect("exit reported");
        assert_eq!(status.code, 3);
        assert_eq!(session.title().as_deref(), Some("boo"));
        assert!(session.drain_events().iter().any(|e| matches!(e, TermEvent::Title(Some(t)) if t == "boo")));
    }

    #[test]
    fn input_env_cwd_and_resize() {
        let opts = SpawnOptions {
            cwd: Some("/".into()),
            env: vec![("BOO_TERM_TEST".into(), "yes".into())],
            ..sh("read line; echo \"$line $BOO_TERM_TEST $(pwd) $(stty size)\"")
        };
        let session = Session::spawn(opts, 100).unwrap();
        session.resize(TermSize::new(50, 12)).unwrap();
        session.write(b"ping\r").unwrap();
        assert!(session.wait_exit(WAIT).is_some());
        assert!(session.read_text().contains("ping yes / 12 50"), "screen: {:?}", session.read_text());
    }

    #[test]
    fn kill_reports_exit() {
        let session = Session::spawn(sh("sleep 30"), 100).unwrap();
        session.kill().unwrap();
        let status = session.wait_exit(WAIT).expect("exit reported");
        assert!(!status.success());
    }

    #[test]
    fn cursor_query_is_answered() {
        // `stty -echo` so the reply is read rather than echoed; `dd` reads the 6-byte "\e[1;1R".
        let session = Session::spawn(sh("stty -echo raw; printf '\\033[6n'; r=$(dd bs=1 count=6 2>/dev/null | tr -d '\\033'); stty sane; echo \"got $r\""), 100).unwrap();
        assert!(session.wait_exit(WAIT).is_some());
        assert!(session.read_text().contains("got [1;1R"), "screen: {:?}", session.read_text());
    }

    /// A terminal in the daemon outlives its session: a new session attaches and sees the screen.
    #[cfg(unix)]
    #[test]
    fn daemon_terminal_survives_the_session() {
        use boo_server::server::{Config, Server};
        let dir = std::env::temp_dir().join(format!("bt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("s");
        let server = Server::bind(Config::new(&socket)).unwrap();
        let handle = thread::spawn(move || server.run().unwrap());
        let client = crate::DaemonClient::connect(&socket).unwrap();

        let first = Session::spawn_in_daemon(&client, "t1", sh("echo persisted; sleep 30"), 100, || {}).unwrap();
        assert_eq!(first.terminal_id(), Some("t1"));
        assert!(first.pty().is_none());
        assert!(first.wait_for_text(WAIT, |t| t.contains("persisted")));
        drop(first);

        let second = Session::attach_daemon(&client, "t1", TermSize::new(50, 12), 100, || {}).unwrap();
        assert!(second.wait_for_text(WAIT, |t| t.contains("persisted")), "screen: {:?}", second.read_text());
        assert!(second.pid().is_some());
        assert!(second.exit_status().is_none());
        second.terminate();
        assert!(second.wait_exit(WAIT).is_some());
        assert!(Session::attach_daemon(&client, "nope", TermSize::default(), 100, || {}).is_err());

        client.shutdown().unwrap();
        handle.join().unwrap();
    }

    /// A resize reaches a program in the daemon: it gets SIGWINCH and sees the new size.
    #[cfg(unix)]
    #[test]
    fn daemon_terminal_resizes() {
        use boo_server::server::{Config, Server};
        let dir = std::env::temp_dir().join(format!("btr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("s");
        let server = Server::bind(Config::new(&socket)).unwrap();
        let handle = thread::spawn(move || server.run().unwrap());
        let client = crate::DaemonClient::connect(&socket).unwrap();

        let script = "trap 'echo winch $(stty size)' WINCH; echo ready; while :; do sleep 0.05; done";
        let session = Session::spawn_in_daemon(&client, "t1", sh(script), 100, || {}).unwrap();
        assert!(session.wait_for_text(WAIT, |t| t.contains("ready")));
        session.resize(TermSize::new(50, 12)).unwrap();
        assert!(session.wait_for_text(WAIT, |t| t.contains("winch 12 50")), "screen: {:?}", session.read_text());
        session.terminate();
        client.shutdown().unwrap();
        handle.join().unwrap();
    }
}
