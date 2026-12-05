//! A PTY wired to a [`Terminal`]: a thread feeds output in and writes query replies back.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use crate::pty::{ExitStatus, Pty, PtyEvent, SpawnOptions};
use crate::terminal::{TermEvent, Terminal};
use crate::TermSize;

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
}

impl Shared {
    /// Whether output should run the waker: the first output since the
    /// screen was last drawn does, and output with events always does.
    fn should_wake(&self, has_events: bool) -> bool {
        let first = !self.asleep.swap(true, Ordering::AcqRel);
        first || has_events
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A running program and its emulated screen. Dropping it kills the program.
pub struct Session {
    pty: Arc<Pty>,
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
        let terminal = Arc::new(Mutex::new(Terminal::new(opts.size, scrollback)));
        let (pty, rx) = Pty::spawn(opts)?;
        let pty = Arc::new(pty);
        let shared = Arc::new(Shared::default());

        let weak_pty: Weak<Pty> = Arc::downgrade(&pty);
        let term = Arc::clone(&terminal);
        let state = Arc::clone(&shared);
        thread::Builder::new().name("boo-session".into()).spawn(move || {
            for event in rx {
                match event {
                    PtyEvent::Output(bytes) => {
                        if let Some(tap) = state.tap.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                            tap(TapEvent::Output(&bytes));
                        }
                        if let Some(tap) = state.output_tap.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                            tap(&bytes);
                        }
                        let events = {
                            let mut term = term.lock().unwrap_or_else(|e| e.into_inner());
                            term.feed(&bytes);
                            term.drain_events()
                        };
                        let mut rest = Vec::with_capacity(events.len());
                        for event in events {
                            match event {
                                TermEvent::PtyWrite(reply) => {
                                    if let Some(pty) = weak_pty.upgrade() {
                                        let _ = pty.write(reply.as_bytes());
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
                    }
                    PtyEvent::Exit(status) => {
                        state.lock().exit = Some(status);
                        state.changed.notify_all();
                        waker();
                        break;
                    }
                }
            }
        })?;
        Ok(Session { pty, terminal, shared })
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
        self.pty.echoes()
    }

    /// The current grid size.
    pub fn size(&self) -> TermSize {
        self.term().size()
    }

    pub fn pty(&self) -> &Pty {
        &self.pty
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
        self.pty.write(bytes)
    }

    /// Writes `text` as a paste rather than typing: bracketed when the
    /// program asked for bracketed paste, so a multi-line paste does not
    /// submit line by line.
    pub fn paste(&self, text: &str) -> io::Result<()> {
        let bracketed = self.term().inner().mode().contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE);
        self.write(&paste_bytes(text, bracketed))
    }

    /// Resizes both the PTY and the emulator.
    pub fn resize(&self, size: TermSize) -> io::Result<()> {
        self.term().resize(size);
        if let Some(tap) = self.shared.tap.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            tap(TapEvent::Resize(size));
        }
        self.pty.resize(size)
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
        self.pty.pid()
    }

    pub fn kill(&self) -> io::Result<()> {
        self.pty.kill()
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
    use super::paste_bytes;

    #[test]
    fn paste_brackets_and_turns_newlines_into_returns() {
        assert_eq!(paste_bytes("a\nb", true), b"\x1b[200~a\rb\x1b[201~".to_vec());
        assert_eq!(paste_bytes("a\r\nb\x1b[201~", true), b"\x1b[200~a\rb\x1b[201~".to_vec());
        assert_eq!(paste_bytes("a\n\x1bb", false), b"a\rb".to_vec());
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

    #[test]
    fn printf_shows_text_and_reports_exit() {
        let session = Session::spawn(sh("printf hi"), 100).unwrap();
        assert!(session.pid().is_some());
        assert!(session.wait_for_text(WAIT, |t| t.contains("hi")), "screen: {:?}", session.read_text());
        let status = session.wait_exit(WAIT).expect("exit reported");
        assert!(status.success(), "{status:?}");
        assert_eq!(session.read_text(), "hi");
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
}
