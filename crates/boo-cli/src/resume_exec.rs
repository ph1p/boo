//! `boo __resume-exec <file>`: runs a program a terminal saved with OSC 7577,
//! in place of itself, so each saved argument reaches it unchanged.

use boo_core::program_resume::{display_command, ResumeJob};
use std::io::{BufRead, Write};

/// Reads and deletes the job file, then runs its command. Returns the exit
/// status only when the command did not start.
pub fn run(path: &str) -> i32 {
    let job = std::fs::read(path).ok().and_then(|data| serde_json::from_slice::<ResumeJob>(&data).ok());
    let _ = std::fs::remove_file(path);
    let Some(job) = job else {
        eprintln!("boo: no resume job at {path}");
        return 1;
    };
    let Some((program, args)) = job.argv.split_first() else { return 1 };
    if let Some(cwd) = &job.cwd {
        if std::env::set_current_dir(cwd).is_err() && job.cwd_required {
            eprintln!("boo: not resuming, {cwd} is gone");
            return 1;
        }
    }
    if job.ask && !confirm(&display_command(&job.argv)) {
        return 0;
    }
    exec(program, args)
}

fn confirm(command: &str) -> bool {
    print!("Resume {command}? [Y/n] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer).is_err() {
        return false;
    }
    matches!(answer.trim().to_ascii_lowercase().as_str(), "" | "y" | "yes")
}

#[cfg(unix)]
#[allow(clippy::disallowed_methods)] // The resumed program takes over this console.
fn exec(program: &str, args: &[String]) -> i32 {
    use std::os::unix::process::CommandExt;
    let error = std::process::Command::new(program).args(args).exec();
    eprintln!("boo: could not resume {program}: {error}");
    127
}

#[cfg(not(unix))]
#[allow(clippy::disallowed_methods)] // The resumed program shares this console.
fn exec(program: &str, args: &[String]) -> i32 {
    match std::process::Command::new(program).args(args).status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("boo: could not resume {program}: {error}");
            127
        }
    }
}
