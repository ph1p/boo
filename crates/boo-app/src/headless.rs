//! Boo's model and control socket without a UI: the `boo-headless` program,
//! and `boo-gui --headless` on Windows, where it ships as one exe.
//!
//! Loads `~/.boo/session.json` read-only unless `--save` is given, serves the
//! socket until SIGINT or SIGTERM, then saves when asked to. `--pty` runs a
//! real shell in each terminal tab instead of keeping text buffers.

use crate::{AppHandler, AppState, BooPaths, Frontend, HeadlessFrontend, LoadOptions, PtyFrontend};
use boo_ipc::server::{Config, Handler, Server};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const USAGE: &str = "usage: boo-headless [--socket <path>] [--session <file>] [--save] [--pty]";
static STOP: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
fn install_signal_handlers() {
    let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // SAFETY: the handler only stores to an atomic, which is signal-safe.
    unsafe {
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGTERM, handler);
    }
}

#[cfg(not(unix))]
fn install_signal_handlers() {}

struct Args {
    socket: Option<PathBuf>,
    session: Option<PathBuf>,
    save: bool,
    /// Run real shells in the tabs instead of text buffers.
    pty: bool,
}

fn parse_args(argv: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut args = Args { socket: None, session: None, save: false, pty: false };
    let mut iter = argv.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            // Absolute: terminals get it as `BOO_SOCK`, and agent hooks run elsewhere.
            "--socket" => {
                let path = iter.next().ok_or("--socket needs a path")?;
                args.socket = Some(std::path::absolute(&path).map_err(|e| format!("--socket {path}: {e}"))?);
            }
            "--session" => args.session = Some(iter.next().ok_or("--session needs a path")?.into()),
            "--save" => args.save = true,
            "--pty" => args.pty = true,
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument: {other}\n{USAGE}")),
        }
    }
    Ok(args)
}

/// Runs headless Boo with `args` (without the program name) until stopped.
pub fn main(argv: impl IntoIterator<Item = String>) -> ExitCode {
    let args = match parse_args(argv) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let Some(paths) = BooPaths::from_env() else {
        eprintln!("boo-headless: HOME is not set");
        return ExitCode::FAILURE;
    };
    let socket = args.socket.clone().unwrap_or_else(|| paths.socket_path());
    let options = LoadOptions { save: args.save, session_file: args.session.clone() };
    let state = AppState::load(paths, &options);
    for problem in &state.problems {
        eprintln!("boo-headless: {problem}");
    }
    let frontend: Box<dyn Frontend> =
        if args.pty { Box::new(PtyFrontend::new(Some(socket.clone()))) } else { Box::new(HeadlessFrontend::new()) };
    let handler = AppHandler::new(state, frontend);
    let mut server = match Server::start(&socket, Arc::clone(&handler) as Arc<dyn Handler>, Config::default()) {
        Ok(server) => server,
        Err(error) => {
            eprintln!("boo-headless: cannot listen on {}: {error}", socket.display());
            return ExitCode::FAILURE;
        }
    };
    handler.attach(server.events());
    handler.start_sweeper();
    handler.start_ticker();
    install_signal_handlers();
    eprintln!("boo-headless: listening on {}", server.path().display());
    while !STOP.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(100));
    }
    #[cfg(unix)]
    crate::remote_hosts::shutdown_all();
    server.stop();
    if args.save {
        if let Err(error) = handler.save() {
            eprintln!("boo-headless: cannot save the session: {error}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
