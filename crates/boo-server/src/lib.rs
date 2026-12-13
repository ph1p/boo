//! `boo-server`: a background server that owns terminals' PTYs so shells and
//! agents outlive the GUI. [`proto`] is the wire format shared by both sides;
//! [`server`] is the daemon, [`client`] what the app talks to it with and
//! [`spawn`] the PTY start-up both the daemon and in-process terminals use.

pub mod fgproc;
pub mod proto;
pub mod spawn;

#[cfg(unix)]
pub mod client;
#[cfg(unix)]
pub mod server;

use std::path::{Path, PathBuf};

/// The socket the `BOO_SERVER_SOCK` variable names, when set and not empty.
pub fn env_override() -> Option<PathBuf> {
    std::env::var_os("BOO_SERVER_SOCK").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The socket the daemon listens on: `BOO_SERVER_SOCK`, else `<run dir>/server.sock`.
pub fn socket_path(run_dir: &Path) -> PathBuf {
    env_override().unwrap_or_else(|| run_dir.join("server.sock"))
}

/// The daemon socket that goes with a control socket, so a dev build and an
/// installed Boo keep separate daemons: `boo.sock` gives `server.sock`,
/// `boo-dev.sock` gives `server-dev.sock`, in the same directory.
/// `BOO_SERVER_SOCK` overrides it.
pub fn socket_for_control(control: &Path) -> PathBuf {
    env_override().unwrap_or_else(|| derived_socket(control))
}

fn derived_socket(control: &Path) -> PathBuf {
    let name = control.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let derived = match name.strip_prefix("boo") {
        Some(rest) => format!("server{rest}"),
        None => format!("server-{name}"),
    };
    control.with_file_name(derived)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_socket_follows_the_control_socket() {
        // The derivation alone: `socket_for_control` also honors the environment.
        let derive = |path: &str| derived_socket(Path::new(path));
        assert_eq!(derive("/h/.boo/run/boo.sock"), PathBuf::from("/h/.boo/run/server.sock"));
        assert_eq!(derive("/h/.boo/run/boo-dev.sock"), PathBuf::from("/h/.boo/run/server-dev.sock"));
        assert_eq!(derive("/tmp/x.sock"), PathBuf::from("/tmp/server-x.sock"));
        if env_override().is_none() {
            assert_eq!(socket_for_control(Path::new("/h/.boo/run/boo.sock")), PathBuf::from("/h/.boo/run/server.sock"));
            assert_eq!(socket_path(Path::new("/h/.boo")), PathBuf::from("/h/.boo/server.sock"));
        }
    }
}
