//! `boo-ptyd [--socket PATH] [--idle SECONDS] [--ensure]`: the PTY server. The app
//! starts it on demand; it exits once no terminal runs and no client is attached.
//!
//! `--ensure` is for remote use over SSH: it makes sure a server runs on the
//! socket (starting one detached when none answers), prints the socket path on
//! stdout and exits. A missing binary shows as the shell's exit status 127.

#[cfg(unix)]
fn main() {
    use boo_ptyd::server::{serve, Config};
    use std::path::PathBuf;
    use std::time::Duration;

    let mut socket: Option<PathBuf> = None;
    let mut idle = Duration::from_secs(10);
    let mut ensure = false;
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
            "-h" | "--help" => {
                println!("usage: boo-ptyd [--socket PATH] [--idle SECONDS] [--ensure]");
                return;
            }
            other => {
                eprintln!("boo-ptyd: unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    let socket = socket.unwrap_or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
        // Same place an installed Boo app starts its daemon (next to `boo.sock`),
        // so a remote attach sees the GUI's terminals.
        boo_ptyd::socket_path(&home.join(".boo"))
    });
    if ensure {
        // A freshly started server must outlive the SSH tunnel that is about to connect.
        let idle = idle.max(Duration::from_secs(60));
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("boo-ptyd"));
        match boo_ptyd::client::connect_or_start_idle(&socket, &exe, Duration::from_secs(5), Some(idle)) {
            Ok(_client) => println!("{}", socket.display()),
            Err(error) => {
                eprintln!("boo-ptyd: cannot start the server on {}: {error}", socket.display());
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
        eprintln!("boo-ptyd: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("boo-ptyd is not supported on this platform");
    std::process::exit(1);
}
