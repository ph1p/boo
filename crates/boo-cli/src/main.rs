//! `boo` entry point: runs one command against Boo's socket and exits.

use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

mod resume_exec;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let [command, file] = arguments.as_slice() {
        if command == boo_core::program_resume::RESUME_EXEC {
            std::process::exit(resume_exec::run(file));
        }
    }
    let env: HashMap<String, String> = std::env::vars().collect();
    let socket = boo_ipc::socket_path_from_env(&|key| env.get(key).cloned());
    let cwd = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let output = boo_cli::run(
        &arguments,
        &env,
        &cwd,
        &mut |message| boo_ipc::request(message, &socket, Duration::from_secs(60)),
        &mut |seconds| std::thread::sleep(Duration::from_secs_f64(seconds)),
    );
    if !output.text.is_empty() {
        let line = format!("{}\n", output.text);
        let _ = if output.status == 0 {
            std::io::stdout().write_all(line.as_bytes())
        } else {
            std::io::stderr().write_all(line.as_bytes())
        };
    }
    std::process::exit(output.status);
}
