//! Copies files between this machine and a remote session by piping a tar
//! archive through the same channel the explorer lists over (Swift's
//! `RemoteFileTransfer`). tar instead of scp/`docker cp`: one code path for
//! every session type, folders and many items in one round-trip, and nothing
//! to install remotely beyond `tar`. Blocking: call from a background task.

use std::io::Read;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use boo_core::remote::RemoteSessionType;

use crate::model::{download_script, group_by_parent, upload_script};
use crate::transport::{find_binary, session_socket, stream_invocation};

/// The longest one transfer may run before both sides are killed.
pub const TRANSFER_TIMEOUT: Duration = Duration::from_secs(600);

/// Copies remote `paths` into local `dest`, each keeping its name (an
/// existing item there is replaced).
pub fn download(session: &RemoteSessionType, paths: &[String], dest: &str) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for (parent, names) in group_by_parent(paths) {
        let local = vec!["-xf".to_string(), "-".into(), "-C".into(), dest.into()];
        stream(session, &download_script(&parent, &names), local, true)?;
    }
    Ok(())
}

/// Copies local `paths` into the remote folder `dest`; existing items are
/// replaced.
pub fn upload(session: &RemoteSessionType, paths: &[String], dest: &str) -> Result<(), String> {
    for (parent, names) in group_by_parent(paths) {
        stream(session, &upload_script(dest), upload_tar_args(&parent, &names), false)?;
    }
    Ok(())
}

/// The local `tar` that packs `names` from `parent`. On macOS: no AppleDouble
/// `._` files, xattrs or ACLs, which a Linux tar would unpack as junk or warn
/// about.
pub fn upload_tar_args(parent: &str, names: &[String]) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    if cfg!(target_os = "macos") {
        args.extend(["--no-xattrs", "--no-acls", "--no-fflags"].map(String::from));
    }
    args.extend(["-cf", "-", "-C", parent].map(String::from));
    args.extend(names.iter().cloned());
    args
}

fn local_tar() -> String {
    find_binary("tar").unwrap_or_else(|| "tar".into())
}

/// Pipes the remote process into a local tar (or the other way round) and
/// waits for both; the error is the failing side's stderr.
fn stream(
    session: &RemoteSessionType,
    remote_script: &str,
    local_args: Vec<String>,
    remote_is_source: bool,
) -> Result<(), String> {
    let socket = session_socket(session);
    let invocation = stream_invocation(session, remote_script, socket.as_deref(), find_binary)
        .ok_or("File transfer isn't supported for this session")?;
    let mut remote = Command::new(&invocation.program);
    remote.args(&invocation.args).stderr(Stdio::piped());
    let mut local = Command::new(local_tar());
    local.args(&local_args).env("COPYFILE_DISABLE", "1").stderr(Stdio::piped());

    let (mut remote, mut local) = if remote_is_source {
        let mut remote = remote.stdin(Stdio::null()).stdout(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        let data = remote.stdout.take().expect("piped stdout");
        match local.stdin(Stdio::from(data)).stdout(Stdio::null()).spawn() {
            Ok(local) => (remote, local),
            Err(e) => {
                kill(&mut remote);
                return Err(e.to_string());
            }
        }
    } else {
        let mut local = local.stdin(Stdio::null()).stdout(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        let data = local.stdout.take().expect("piped stdout");
        match remote.stdin(Stdio::from(data)).stdout(Stdio::null()).spawn() {
            Ok(remote) => (remote, local),
            Err(e) => {
                kill(&mut local);
                return Err(e.to_string());
            }
        }
    };
    let remote_err = drain(remote.stderr.take());
    let local_err = drain(local.stderr.take());

    let start = Instant::now();
    let mut remote_status = None;
    let mut local_status = None;
    while remote_status.is_none() || local_status.is_none() {
        if remote_status.is_none() {
            remote_status = remote.try_wait().map_err(|e| e.to_string())?;
        }
        if local_status.is_none() {
            local_status = local.try_wait().map_err(|e| e.to_string())?;
        }
        if start.elapsed() >= TRANSFER_TIMEOUT {
            kill(&mut remote);
            kill(&mut local);
            return Err("File transfer timed out".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let remote_err = remote_err.join().unwrap_or_default();
    let local_err = local_err.join().unwrap_or_default();
    let code = |s: Option<std::process::ExitStatus>| s.and_then(|s| s.code()).unwrap_or(-1);
    if code(remote_status) != 0 {
        return Err(failure(&remote_err, &format!("Remote tar exited {}", code(remote_status))));
    }
    if code(local_status) != 0 {
        return Err(failure(&local_err, &format!("tar exited {}", code(local_status))));
    }
    Ok(())
}

/// Trimmed stderr capped at 200 characters, else `fallback`.
pub fn failure(stderr: &str, fallback: &str) -> String {
    let text: String = stderr.trim().chars().take(200).collect();
    if text.is_empty() {
        fallback.into()
    } else {
        text
    }
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Reads a stderr pipe while the process runs (a full pipe would stall it).
fn drain(stderr: Option<ChildStderr>) -> JoinHandle<String> {
    std::thread::spawn(move || {
        let mut data = Vec::new();
        if let Some(mut pipe) = stderr {
            let _ = pipe.read_to_end(&mut data);
        }
        data.truncate(8192);
        String::from_utf8_lossy(&data).into_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_args_pack_names_from_parent() {
        let args = upload_tar_args("/p", &["a b".into(), "c".into()]);
        let tail = &args[args.len() - 6..];
        assert_eq!(tail, ["-cf", "-", "-C", "/p", "a b", "c"]);
        assert_eq!(args.contains(&"--no-xattrs".to_string()), cfg!(target_os = "macos"));
    }

    #[test]
    fn failure_text() {
        assert_eq!(failure("  \n", "tar exited 2"), "tar exited 2");
        assert_eq!(failure(" tar: x: No such file \n", "f"), "tar: x: No such file");
        assert_eq!(failure(&"e".repeat(300), "f").len(), 200);
    }

    #[test]
    fn unsupported_session_fails_fast() {
        let session = RemoteSessionType::Container { target: "d".into(), tool: boo_core::remote::ContainerTool::Adb };
        assert_eq!(
            upload(&session, &["/tmp/x".into()], "/sdcard"),
            Err("File transfer isn't supported for this session".into())
        );
    }
}
