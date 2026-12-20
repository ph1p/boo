//! `boo-gui`: the Boo window. Serves the Boo socket like `boo-headless`, so the
//! `boo` CLI and boo-mcp drive its panes. The session is read-only unless
//! `--save` is given.

// Release builds on Windows open no console window next to the Boo window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use boo_app::BooPaths;
use boo_gui::app::BooApp;
use boo_gui::core::{GuiCore, Options};

const USAGE: &str = "usage: boo-gui [--socket <path>] [--session <file>] [--save | --no-save] [--shell <program>]\n       boo-gui --headless [boo-headless arguments]";

/// Whether this exe runs from a cargo build folder (`target/debug`, ...,
/// marked by cargo's `CACHEDIR.TAG`). Such a dev build leaves the installed
/// app's settings and session alone unless `--save` asks otherwise.
fn is_dev_build() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    exe.ancestors()
        .any(|dir| dir.file_name().is_some_and(|name| name == "target") && dir.join("CACHEDIR.TAG").is_file())
}

fn parse_args(paths: BooPaths) -> Result<Options, String> {
    let mut options = Options::new(paths);
    options.save = !is_dev_build();
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            // Absolute: terminals get it as `BOO_SOCK`, and agent hooks run elsewhere.
            "--socket" => options.socket = Some(absolute(iter.next().ok_or("--socket needs a path")?)?),
            "--session" => options.session = Some(PathBuf::from(iter.next().ok_or("--session needs a path")?)),
            "--save" => options.save = true,
            "--no-save" => options.save = false,
            "--shell" => options.shell = Some(iter.next().ok_or("--shell needs a program")?),
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument: {other}\n{USAGE}")),
        }
    }
    Ok(options)
}

fn absolute(path: String) -> Result<PathBuf, String> {
    std::path::absolute(&path).map_err(|e| format!("--socket {path}: {e}"))
}

/// Appends each panic, with its thread and backtrace, to
/// `~/.boo/logs/crash.log`: launched from Finder, Boo's stderr is /dev/null,
/// and a panic on the main thread ends the app without a crash report.
fn log_panics(log: PathBuf) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        let when = boo_core::closed::now();
        let thread = std::thread::current();
        let entry = format!(
            "--- unix {when}, boo-gui {}, pid {}, thread {}\n{info}\n{}\n",
            env!("CARGO_PKG_VERSION"),
            std::process::id(),
            thread.name().unwrap_or("unnamed"),
            std::backtrace::Backtrace::force_capture(),
        );
        if let Some(dir) = log.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&log);
        if let Ok(mut file) = file {
            let _ = std::io::Write::write_all(&mut file, entry.as_bytes());
        }
    }));
}

fn main() -> ExitCode {
    // `boo-gui --headless ...` is `boo-headless ...`: Windows ships Boo as
    // two exes, boo-gui.exe and boo.exe, without a boo-headless.exe.
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().map(String::as_str) == Some("--headless") {
        attach_parent_console();
        return boo_app::headless::main(args.skip(1));
    }
    let Some(paths) = BooPaths::from_env() else {
        eprintln!("boo-gui: HOME is not set");
        return ExitCode::FAILURE;
    };
    log_panics(paths.crash_log());
    boo_core::log::init(paths.debug_log());
    let options = match parse_args(paths) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let core = match GuiCore::start(options) {
        Ok(core) => Arc::new(core),
        Err(message) => {
            eprintln!("boo-gui: {message}");
            return ExitCode::FAILURE;
        }
    };
    match &core.socket_error {
        Some(error) => eprintln!("boo-gui: {error}; running without the socket"),
        None => eprintln!("boo-gui: listening on {}", core.socket().display()),
    }
    let native = eframe::NativeOptions {
        // Transparent title bar on macOS, native decorations elsewhere.
        viewport: root_viewport(&core),
        // Ctrl+C/V/X must reach the shell as keys, not as clipboard events.
        clipboard_shortcuts: false,
        ..Default::default()
    };
    let window_core = Arc::clone(&core);
    let result = eframe::run_native("Boo", native, Box::new(move |cc| Ok(Box::new(BooApp::new(cc, window_core)))));
    let mut code = ExitCode::SUCCESS;
    if let Err(error) = result {
        eprintln!("boo-gui: {error}");
        code = ExitCode::FAILURE;
    }
    boo_gui::plugins::shutdown();
    if let Err(error) = core.shutdown() {
        eprintln!("boo-gui: cannot save the session: {error}");
        code = ExitCode::FAILURE;
    }
    code
}

/// The root window opens where the session's key window was (the window it
/// shows first, see `boo_gui::main_windows::plan`), so it does not jump.
fn root_viewport(core: &GuiCore) -> eframe::egui::ViewportBuilder {
    use boo_gui::native::os_window;
    let mut viewport = boo_gui::native::window::viewport("Boo");
    let list = core.windows();
    let key = list.windows.iter().find(|window| Some(window.id) == list.active).or(list.windows.first());
    if let Some(window) = key {
        if let Some(frame) = window.frame {
            let rect = os_window::from_session(frame, os_window::primary_screen_height());
            viewport = viewport.with_position(rect.min).with_inner_size(rect.size());
        }
        if window.full_screen {
            viewport = viewport.with_fullscreen(true);
        }
    }
    viewport
}

/// A release boo-gui.exe has no console of its own: for `--headless`, print
/// to the console of the shell that started it, if any.
#[cfg(all(windows, not(debug_assertions)))]
fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    // SAFETY: no preconditions; fails harmlessly without a parent console.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(all(windows, not(debug_assertions))))]
fn attach_parent_console() {}
