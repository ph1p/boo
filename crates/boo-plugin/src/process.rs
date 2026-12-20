//! Runs a command with a timeout, for plugins that shell out (git, docker,
//! kubectl, op). Call it from a [`crate::poll`] thread, never the UI thread.

use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

pub use boo_core::process::{command, hide_window};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn success(&self) -> bool {
        self.status == Some(0)
    }
}

/// Runs `program args` in `cwd`, killed after `timeout`. `Err` when it
/// cannot start or timed out.
pub fn run(program: &str, args: &[&str], cwd: Option<&Path>, timeout: Duration) -> Result<Output, String> {
    run_env(program, args, cwd, &[], timeout)
}

/// [`run`] with extra environment variables (`DOCKER_HOST`, `KUBECONFIG`, ...).
pub fn run_env(
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    env: &[(&str, &str)],
    timeout: Duration,
) -> Result<Output, String> {
    let mut command = boo_core::process::command(program);
    command.envs(env.iter().copied());
    command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn().map_err(|e| format!("{program}: {e}"))?;
    // Drain both pipes on threads so a chatty child never blocks on a full pipe.
    let mut out = child.stdout.take().expect("piped stdout");
    let mut err = child.stderr.take().expect("piped stderr");
    let out_thread = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = out.read_to_end(&mut s);
        s
    });
    let err_thread = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = err.read_to_end(&mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program} timed out after {}s", timeout.as_secs_f32()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(format!("{program}: {e}")),
        }
    };
    let stdout = String::from_utf8_lossy(&out_thread.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_thread.join().unwrap_or_default()).into_owned();
    Ok(Output { status: status.code(), stdout, stderr })
}

/// Whether `program` is on `PATH`.
pub fn exists(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    std::env::split_paths(&path).any(|dir| {
        let candidate = dir.join(program);
        candidate.is_file() || (cfg!(windows) && dir.join(format!("{program}.exe")).is_file())
    })
}

const TRASH_TIMEOUT: Duration = Duration::from_secs(20);

/// Moves `path` to the trash; on systems without one, deletes it. Runs
/// `trash`, Finder, `gio` or `trash-put`: call it off the UI thread when it
/// may be slow.
pub fn trash(path: &str) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        if exists("trash") {
            if let Ok(out) = run("trash", &[path], None, TRASH_TIMEOUT) {
                if out.success() {
                    return Ok(());
                }
            }
        }
        // The path goes in as an argument, never into the script text.
        let script = "on run argv\ntell application \"Finder\" to delete (POSIX file (item 1 of argv))\nend run";
        let out = run("osascript", &["-e", script, path], None, TRASH_TIMEOUT)?;
        return if out.success() { Ok(()) } else { Err(out.stderr.trim().to_string()) };
    }
    if cfg!(target_os = "linux") {
        let mut last = String::from("no trash tool found (gio or trash-put)");
        for (program, args) in [("gio", vec!["trash", path]), ("trash-put", vec![path])] {
            if !exists(program) {
                continue;
            }
            match run(program, &args, None, TRASH_TIMEOUT) {
                Ok(out) if out.success() => return Ok(()),
                Ok(out) => last = out.stderr.trim().to_string(),
                Err(e) => last = e,
            }
        }
        return Err(last);
    }
    let p = Path::new(path);
    let symlink = std::fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false);
    let result = if p.is_dir() && !symlink { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
    result.map_err(|e| e.to_string())
}
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn captures_output_and_status() {
        let out = run("sh", &["-c", "echo hi; echo err >&2; exit 3"], None, Duration::from_secs(5)).unwrap();
        assert_eq!(out.stdout, "hi\n");
        assert_eq!(out.stderr, "err\n");
        assert_eq!(out.status, Some(3));
    }

    #[test]
    fn kills_after_timeout() {
        let err = run("sleep", &["5"], None, Duration::from_millis(100)).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
    }

    #[test]
    fn finds_sh() {
        assert!(exists("sh"));
        assert!(!exists("definitely-not-a-program-boo"));
    }
}
