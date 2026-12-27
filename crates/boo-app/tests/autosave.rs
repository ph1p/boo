//! The handler's autosave: it writes without a window drawing frames.

use boo_app::{AppHandler, AppState, BooPaths, HeadlessFrontend, LoadOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_millis(20);

fn handler(name: &str) -> (Arc<AppHandler>, PathBuf) {
    let dir = std::env::temp_dir().join(format!("booapp-autosave-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let session = dir.join("session.json");
    let state = AppState::load(BooPaths::new(dir), &LoadOptions { save: true, session_file: Some(session.clone()) });
    (AppHandler::new(state, Box::new(HeadlessFrontend::new())), session)
}

fn rename(handler: &AppHandler, name: &str) {
    handler.with_state(|state| state.active_workspace_mut().expect("a workspace").custom_name = Some(name.into()));
}

fn holds(session: &Path, text: &str) -> bool {
    std::fs::read_to_string(session).is_ok_and(|saved| saved.contains(text))
}

#[test]
fn a_change_is_saved_without_a_window_frame() {
    let (handler, session) = handler("change");
    handler.start_autosave(INTERVAL);
    rename(&handler, "renamed-while-hidden");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !holds(&session, "renamed-while-hidden") {
        assert!(Instant::now() < deadline, "the change never reached the session file");
        std::thread::sleep(INTERVAL);
    }
    let _ = std::fs::remove_dir_all(session.parent().unwrap());
}

#[test]
fn nothing_is_saved_after_a_stop() {
    let (handler, session) = handler("stop");
    handler.start_autosave(INTERVAL);
    handler.stop_autosave();
    rename(&handler, "renamed-after-stop");
    std::thread::sleep(INTERVAL * 10);
    assert!(!holds(&session, "renamed-after-stop"));
    let _ = std::fs::remove_dir_all(session.parent().unwrap());
}
