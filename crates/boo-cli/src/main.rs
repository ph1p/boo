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
    if arguments.first().map(String::as_str) == Some("mcp") {
        boo_mcp::stdio::serve();
        std::process::exit(0);
    }
    let env: HashMap<String, String> = std::env::vars().collect();
    if arguments.first().map(String::as_str) == Some("hook") {
        hook(&arguments[1..], &env);
    }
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

/// `boo hook ...`: reports an agent event and exits 0, whatever happens.
fn hook(args: &[String], env: &HashMap<String, String>) -> ! {
    use std::io::Read;
    let get = |key: &str| env.get(key).filter(|v| !v.is_empty()).cloned();
    let (Some(socket), Some(pane)) = (get("BOO_SOCK"), get("BOO_PANE_ID")) else { std::process::exit(0) };
    // Agents turned off in Boo: the hook stays registered but idles.
    let home = get("HOME").or_else(|| get("USERPROFILE")).unwrap_or_default();
    if std::path::Path::new(&home).join(".boo").join("agents-disabled").exists() {
        std::process::exit(0);
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    let mut stdin = String::new();
    if boo_cli::hook::reads_stdin(args) {
        let _ = std::io::stdin().read_to_string(&mut stdin);
    }
    let plan = boo_cli::hook::plan(args, &stdin, &pane, get("BOO_TAB_ID").as_deref(), now);
    if let Some(line) = plan.print {
        let mut out = std::io::stdout();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
    if let Some(message) = plan.send {
        let _ = boo_ipc::request(&message, std::path::Path::new(&socket), Duration::from_secs(2));
    }
    std::process::exit(0)
}
