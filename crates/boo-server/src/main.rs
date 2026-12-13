//! `boo-server [--socket PATH] [--idle SECONDS] [--ensure | --uninstall | --version]`:
//! the PTY server. The app starts it on demand; it exits once no terminal runs
//! and no client is attached.
//!
//! `--ensure` is for remote use over SSH: it makes sure a server runs on the
//! socket (starting one detached when none answers), prints the socket path on
//! stdout and exits. A missing binary shows as the shell's exit status 127.
//!
//! `--uninstall` ends the server on the socket and every terminal it runs,
//! then deletes the socket and this binary when it is the copy Boo installs
//! on hosts (`~/.local/bin/boo-server`); a packaged one stays.

#[cfg(unix)]
const USAGE: &str = "usage: boo-server [--socket PATH] [--idle SECONDS] [--ensure | --uninstall | --version]";

#[cfg(unix)]
fn main() {
    use boo_server::server::{serve, Config};
    use std::path::PathBuf;
    use std::time::Duration;

    let mut socket: Option<PathBuf> = None;
    let mut idle = Duration::from_secs(10);
    let mut ensure = false;
    let mut uninstall = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--idle" => {
                if let Some(secs) = args.next().and_then(|s| s.parse().ok()) {
                    idle = Duration::from_secs(secs);
                }
            }
            "--ensure" => ensure = true,
            "--uninstall" => uninstall = true,
            "-V" | "--version" => {
                println!("boo-server {}", option_env!("BOO_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")));
                return;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            other => {
                eprintln!("boo-server: unknown argument {other}\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let socket = socket.unwrap_or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
        // Same place an installed Boo app starts its daemon (next to `boo.sock`),
        // so a remote attach sees the GUI's terminals.
        boo_server::socket_path(&home.join(".boo"))
    });
    if uninstall {
        std::process::exit(remove::run(&socket));
    }
    if ensure {
        // A freshly started server must outlive the SSH tunnel that is about to connect.
        let idle = idle.max(Duration::from_secs(60));
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("boo-server"));
        match boo_server::client::connect_or_start_idle(&socket, &exe, Duration::from_secs(5), Some(idle)) {
            Ok(_client) => println!("{}", socket.display()),
            Err(error) => {
                eprintln!("boo-server: cannot start the server on {}: {error}", socket.display());
                std::process::exit(1);
            }
        }
        return;
    }
    // The app's terminal closing must not take the daemon down.
    // SAFETY: installing SIG_IGN has no preconditions.
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let mut config = Config::new(socket);
    config.idle_exit = idle;
    if let Err(error) = serve(config) {
        eprintln!("boo-server: {error}");
        std::process::exit(1);
    }
}

/// `--uninstall`.
#[cfg(unix)]
mod remove {
    use boo_server::client::Client;
    use std::path::Path;
    use std::thread;
    use std::time::{Duration, Instant};

    /// How long the terminals get to end on SIGHUP before the server kills them.
    const HANGUP_WAIT: Duration = Duration::from_secs(3);

    /// Stops the server on `socket`, then deletes the socket and this binary.
    /// Returns the exit status.
    pub fn run(socket: &Path) -> i32 {
        stop(socket);
        if let Err(error) = std::fs::remove_file(socket) {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!("boo-server: cannot remove {}: {error}", socket.display());
            }
        }
        // `~/.boo` goes too when the server was all that used it.
        if let Some(dir) = socket.parent() {
            let _ = std::fs::remove_dir(dir);
        }
        remove_binary()
    }

    /// Hangs up every terminal, waits for them to end, then ends the server.
    fn stop(socket: &Path) {
        let Ok(client) = Client::connect(socket) else {
            println!("No server runs on {}.", socket.display());
            return;
        };
        let terminals = client.list().unwrap_or_default();
        for entry in terminals.iter().filter(|entry| entry.alive) {
            let _ = client.kill(&entry.id, 0);
        }
        let deadline = Instant::now() + HANGUP_WAIT;
        while Instant::now() < deadline {
            match client.list() {
                Ok(list) if list.iter().any(|entry| entry.alive) => thread::sleep(Duration::from_millis(100)),
                _ => break,
            }
        }
        // Kills what still runs.
        let _ = client.shutdown();
        let deadline = Instant::now() + Duration::from_secs(2);
        while socket.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        let count = terminals.len();
        println!("Stopped the server and {count} terminal{}.", if count == 1 { "" } else { "s" });
    }

    /// Whether `exe` is the copy Boo installs on a host: `~/.local/bin/boo-server`.
    pub(super) fn installed_by_boo(exe: &Path) -> bool {
        let Some(home) = std::env::var_os("HOME") else { return false };
        let home = Path::new(&home);
        let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
        exe == home.join(".local/bin/boo-server")
    }

    fn remove_binary() -> i32 {
        let exe = match std::env::current_exe().and_then(|exe| exe.canonicalize()) {
            Ok(exe) => exe,
            Err(error) => {
                eprintln!("boo-server: cannot find this binary: {error}");
                return 1;
            }
        };
        // Only the copy Boo installs on a host goes. A package, an app bundle
        // or a build folder owns any other one.
        if !installed_by_boo(&exe) {
            println!("Kept {}: Boo did not install it there. Remove it the way you installed it.", exe.display());
            return 0;
        }
        match std::fs::remove_file(&exe) {
            Ok(()) => {
                println!("Removed {}.", exe.display());
                0
            }
            Err(error) => {
                eprintln!("boo-server: cannot remove {}: {error}", exe.display());
                1
            }
        }
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("boo-server is not supported on this platform");
    std::process::exit(1);
}
