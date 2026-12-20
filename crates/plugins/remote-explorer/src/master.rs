//! Shared SSH connections. Each host the explorer lists gets one
//! ControlMaster in `~/.boo/ssh-sockets`, so the tabs on that host share a
//! connection and a listing costs no new login. The masters run with
//! `BatchMode`: they open only with a key that needs no passphrase prompt (or
//! an agent). Boo closes the ones it started when it quits; `ControlPersist`
//! ends any it leaves behind.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a master may take to log in.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long `-O check` and `-O exit` may take.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
/// After a failed login, the next try waits this long.
const RETRY_AFTER: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Masters {
    /// Targets whose master Boo started.
    started: BTreeSet<String>,
    /// Targets whose last login failed, and when.
    failed: BTreeMap<String, Instant>,
}

static MASTERS: Mutex<Masters> = Mutex::new(Masters { started: BTreeSet::new(), failed: BTreeMap::new() });
/// Held while a master opens, so two listings do not log in twice.
static OPENING: Mutex<()> = Mutex::new(());

fn masters() -> MutexGuard<'static, Masters> {
    MASTERS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn socket_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| Path::new(&home).join(".boo/ssh-sockets"))
}

/// The socket of a master for `target`, opened now when there is none.
/// `None` when the login needs a password or the host cannot be reached.
pub fn open(target: &str) -> Option<String> {
    let _opening = OPENING.lock().unwrap_or_else(PoisonError::into_inner);
    let dir = socket_dir()?;
    let socket = dir.join(super::transport::managed_socket_name(target));
    let socket_arg = socket.to_string_lossy().into_owned();
    // Another listing opened it while this one waited.
    if socket.exists() && check(target, Some(&socket_arg)) {
        return Some(socket_arg);
    }
    if masters().failed.get(target).is_some_and(|at| at.elapsed() < RETRY_AFTER) {
        return None;
    }
    // A master of the user's own (ControlPath in ~/.ssh/config) already serves it.
    if check(target, None) {
        return None;
    }
    let _ = std::fs::remove_file(&socket);
    create_private_dir(&dir).ok()?;
    let control_path = format!("ControlPath={socket_arg}");
    let opened = run(
        &[
            "-o",
            "ControlMaster=auto",
            "-o",
            &control_path,
            "-o",
            "ControlPersist=30m",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=5",
            "-o",
            "StrictHostKeyChecking=accept-new",
            "-N",
            "-f",
            "--",
            target,
        ],
        OPEN_TIMEOUT,
    ) && check(target, Some(&socket_arg));
    let mut masters = masters();
    if opened {
        masters.failed.remove(target);
        masters.started.insert(target.to_string());
        Some(socket_arg)
    } else {
        masters.failed.insert(target.to_string(), Instant::now());
        None
    }
}

/// Closes every master Boo started, all at once.
pub fn close_all() {
    let targets = std::mem::take(&mut masters().started);
    let Some(dir) = socket_dir() else { return };
    let closing: Vec<_> = targets
        .into_iter()
        .map(|target| {
            let socket = dir.join(super::transport::managed_socket_name(&target));
            std::thread::spawn(move || {
                let control_path = format!("ControlPath={}", socket.to_string_lossy());
                run(&["-o", &control_path, "-O", "exit", "--", &target], Duration::from_secs(2));
                let _ = std::fs::remove_file(&socket);
            })
        })
        .collect();
    for thread in closing {
        let _ = thread.join();
    }
}

/// Whether a master answers for `target`: on `socket`, or on the user's own
/// ControlPath when `None`.
fn check(target: &str, socket: Option<&str>) -> bool {
    let control_path = socket.map(|socket| format!("ControlPath={socket}"));
    let mut args = vec!["-o", "BatchMode=yes"];
    if let Some(control_path) = &control_path {
        args.extend(["-o", control_path]);
    }
    args.extend(["-O", "check", "--", target]);
    run(&args, CONTROL_TIMEOUT)
}

/// Runs ssh with no terminal and no pipes (a forked master would hold them
/// open); true when it exits with 0 in time.
fn run(args: &[&str], timeout: Duration) -> bool {
    let Some(ssh) = super::transport::find_binary("ssh") else { return false };
    let Ok(mut child) = boo_plugin::process::command(ssh)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}
