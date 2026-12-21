//! The handler's ticker: a frontend that asks for a poll gets it at once.

use boo_app::handler::TICK_INTERVAL;
use boo_app::{AppHandler, AppState, BooPaths, Frontend, LoadOptions, TerminalEvent};
use boo_core::Id;
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

type Wake = Arc<dyn Fn() + Send + Sync>;

/// Reports its waker and each poll.
struct Polled {
    waker: Sender<Wake>,
    polls: Sender<()>,
}

impl Frontend for Polled {
    fn open_terminal(&mut self, _tab: Id, _cwd: &str, _command: Option<&str>) -> bool {
        false
    }

    fn close_terminal(&mut self, _tab: Id) {}

    fn has_terminal(&self, _tab: Id) -> bool {
        false
    }

    fn send_text(&mut self, _tab: Id, _text: &str, _submit: bool) -> bool {
        false
    }

    fn read_screen(&self, _tab: Id, _lines: Option<usize>) -> Option<String> {
        None
    }

    fn terminals(&self) -> Vec<Id> {
        Vec::new()
    }

    fn set_poll_waker(&mut self, wake: Wake) {
        let _ = self.waker.send(wake);
    }

    fn poll(&mut self) -> Vec<TerminalEvent> {
        let _ = self.polls.send(());
        Vec::new()
    }
}

fn state() -> AppState {
    let dir = std::env::temp_dir().join(format!("booapp-ticker-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    AppState::load(BooPaths::new(dir), &LoadOptions { save: false, session_file: None })
}

#[test]
fn a_frontend_that_asks_is_polled_before_the_next_tick() {
    let (waker, wakers) = mpsc::channel();
    let (polls, polled) = mpsc::channel();
    let handler = AppHandler::new(state(), Box::new(Polled { waker, polls }));
    handler.start_ticker();
    let wake = wakers.recv_timeout(Duration::from_secs(10)).expect("the ticker hands over its waker");
    let wait = || polled.recv_timeout(Duration::from_secs(10)).expect("a poll");
    // Right after a poll the next regular tick is a whole interval away. The
    // fastest of several counts, so a busy machine does not fail the test.
    let fastest = (0..10).map(|_| {
        wait();
        while polled.try_recv().is_ok() {}
        let asked = Instant::now();
        wake();
        wait();
        asked.elapsed()
    });
    assert!(fastest.min().unwrap() < TICK_INTERVAL / 2);
}
