//! Running commands in a remote session: ssh over an existing ControlMaster
//! socket, or the container tool's exec. The argv builders are pure; [`run`] and the
//! socket and binary lookups touch the system. Everything here blocks:
//! call it from a background task.

use std::path::Path;
use std::time::Duration;

use boo_core::remote::{ContainerTool, RemoteSessionType};
use boo_plugin::process;

use crate::model::shell_escape;

/// How long one captured command may take (listing, file operations).
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);

/// A program and its arguments, not yet started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub program: String,
    pub args: Vec<String>,
}

impl Invocation {
    fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        Self { program: program.into(), args }
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// The ssh target: the alias the user typed, else the host.
pub fn ssh_target(session: &RemoteSessionType) -> Option<&str> {
    match session {
        RemoteSessionType::Ssh { .. } | RemoteSessionType::Mosh { .. } => Some(session.ssh_connection_target()),
        RemoteSessionType::Container { .. } => None,
    }
}

/// Non-interactive ssh options, the control socket, then `target command`.
pub fn ssh_arguments(target: &str, command: &str, socket: Option<&str>) -> Vec<String> {
    let mut args =
        strings(&["-o", "ConnectTimeout=3", "-o", "StrictHostKeyChecking=accept-new", "-o", "BatchMode=yes"]);
    if let Some(socket) = socket {
        args.push("-o".into());
        args.push(format!("ControlPath={socket}"));
    }
    args.push(target.into());
    args.push(command.into());
    args
}

/// vagrant and colima reach their VM over ssh themselves.
pub fn ssh_based_tool_arguments(target: &str, tool: ContainerTool, command: &str) -> Vec<String> {
    match tool {
        ContainerTool::Vagrant if target.is_empty() => strings(&["ssh", "-c", command]),
        ContainerTool::Vagrant => strings(&["ssh", target, "-c", command]),
        ContainerTool::Colima if target.is_empty() => strings(&["ssh", "--", "sh", "-c", command]),
        ContainerTool::Colima => strings(&["ssh", "--profile", target, "--", "sh", "-c", command]),
        _ => strings(&[tool.exec_subcommand(), target, "sh", "-c", command]),
    }
}

/// The argv that runs `command` once and captures its output. `binary`
/// resolves a container tool's path.
pub fn capture_invocation(
    session: &RemoteSessionType,
    command: &str,
    socket: Option<&str>,
    binary: impl Fn(&str) -> Option<String>,
) -> Option<Invocation> {
    match session {
        RemoteSessionType::Ssh { .. } | RemoteSessionType::Mosh { .. } => {
            let target = ssh_target(session)?;
            // -n: no stdin, so a password prompt can't block.
            let mut args = vec!["-n".to_string()];
            args.extend(ssh_arguments(target, command, socket));
            Some(Invocation::new("/usr/bin/ssh", args))
        }
        RemoteSessionType::Container { target, tool } => {
            let program = binary(tool.raw())?;
            let sub = tool.exec_subcommand();
            let args = match tool {
                ContainerTool::Vagrant | ContainerTool::Colima => ssh_based_tool_arguments(target, *tool, command),
                ContainerTool::Kubectl
                | ContainerTool::Oc
                | ContainerTool::Lxc
                | ContainerTool::Distrobox
                | ContainerTool::Toolbox => strings(&[sub, target, "--", "sh", "-c", command]),
                ContainerTool::Limactl => strings(&[sub, target, "sh", "-c", command]),
                // adb joins its arguments with spaces before the device shell
                // parses them, so the command travels as one quoted word.
                ContainerTool::Adb => vec![sub.to_string(), format!("sh -c {}", shell_escape(command))],
                _ => strings(&[sub, target, "sh", "-c", command]),
            };
            Some(Invocation::new(program, args))
        }
    }
}

/// Whether the session can stream binary stdin/stdout: `adb shell` mangles
/// line endings, distrobox/toolbox `enter` allocate a tty.
pub fn transfer_supported(session: &RemoteSessionType) -> bool {
    !matches!(
        session,
        RemoteSessionType::Container {
            tool: ContainerTool::Adb | ContainerTool::Distrobox | ContainerTool::Toolbox,
            ..
        }
    )
}

/// The argv that runs `script` with stdin/stdout connected (tar streams).
pub fn stream_invocation(
    session: &RemoteSessionType,
    script: &str,
    socket: Option<&str>,
    binary: impl Fn(&str) -> Option<String>,
) -> Option<Invocation> {
    if !transfer_supported(session) {
        return None;
    }
    match session {
        RemoteSessionType::Ssh { .. } | RemoteSessionType::Mosh { .. } => {
            let command = format!("sh -c {}", shell_escape(script));
            Some(Invocation::new("/usr/bin/ssh", ssh_arguments(ssh_target(session)?, &command, socket)))
        }
        RemoteSessionType::Container { target, tool } => {
            let program = binary(tool.raw())?;
            let sub = tool.exec_subcommand();
            let args = match tool {
                ContainerTool::Vagrant | ContainerTool::Colima => ssh_based_tool_arguments(target, *tool, script),
                ContainerTool::Kubectl | ContainerTool::Oc => strings(&[sub, "-i", target, "--", "sh", "-c", script]),
                ContainerTool::Lxc => strings(&[sub, target, "--", "sh", "-c", script]),
                ContainerTool::Limactl => strings(&[sub, target, "sh", "-c", script]),
                _ => strings(&[sub, "-i", target, "sh", "-c", script]),
            };
            Some(Invocation::new(program, args))
        }
    }
}

/// Whether `term` stands in a socket file name as a whole word: no letter,
/// digit or `.` on either side, case-insensitive. A plain substring test let
/// `db1` match `cm-deploy@db10:22`, and commands ran on the other host.
pub fn socket_name_contains(name: &str, term: &str) -> bool {
    if term.is_empty() {
        return false;
    }
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let term: Vec<char> = term.to_lowercase().chars().collect();
    let word = |c: &char| c.is_alphanumeric() || *c == '.';
    (0..name.len().saturating_sub(term.len() - 1)).any(|i| {
        name[i..].starts_with(&term)
            && (i == 0 || !word(&name[i - 1]))
            && name.get(i + term.len()).is_none_or(|c| !word(c))
    })
}

/// The terms a socket name must hold for `host` (`user@host` needs both).
pub fn socket_terms(host: &str) -> Vec<String> {
    let lowered = host.to_lowercase();
    match lowered.split_once('@') {
        Some((user, hostname)) => vec![user.to_string(), hostname.to_string()],
        None => vec![lowered],
    }
}

/// The file name of the ControlMaster socket Boo's own SSH manager makes
/// for `alias`.
pub fn managed_socket_name(alias: &str) -> String {
    let prefix: String = alias.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).take(32).collect();
    let hash: String = sha256(alias.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    format!("boo-cm-{prefix}-{}", &hash[..12])
}

/// A live socket for `target`: Boo's managed one, else one of the user's
/// ControlMaster sockets in `~/.ssh`, `~/.ssh/sockets` or `~/.ssh/cm` (never
/// `/tmp`: world-writable, attacker-plantable).
pub fn find_socket(target: &str) -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    let managed = format!("{home}/.boo/ssh-sockets/{}", managed_socket_name(target));
    if is_own_socket(Path::new(&managed)) {
        return Some(managed);
    }
    let terms = socket_terms(target);
    for dir in [format!("{home}/.ssh"), format!("{home}/.ssh/sockets"), format!("{home}/.ssh/cm")] {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !terms.iter().all(|t| socket_name_contains(&name, t)) {
                continue;
            }
            let path = entry.path();
            if is_own_socket(&path) {
                return Some(path.to_string_lossy().into_owned());
            }
        }
    }
    None
}

#[cfg(unix)]
fn is_own_socket(path: &Path) -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    // SAFETY: getuid has no preconditions and can't fail.
    let uid = unsafe { libc::getuid() };
    std::fs::metadata(path).is_ok_and(|m| m.file_type().is_socket() && m.uid() == uid)
}

#[cfg(not(unix))]
fn is_own_socket(_path: &Path) -> bool {
    false
}

/// A tool's binary in the usual install folders, then on `PATH` (an app
/// launched from Finder has a minimal one).
pub fn find_binary(name: &str) -> Option<String> {
    let fixed = ["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin", "/snap/bin"].map(|dir| format!("{dir}/{name}"));
    let from_path = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).map(|d| d.join(name).to_string_lossy().into_owned()).collect::<Vec<_>>())
        .unwrap_or_default();
    fixed.into_iter().chain(from_path).find(|p| Path::new(p).is_file())
}

/// The socket for the session, when it is ssh-based.
/// The socket to reach `session`'s host through: one already open, or a
/// master opened now. Blocks while it logs in, so call it off the UI thread.
pub fn session_socket(session: &RemoteSessionType) -> Option<String> {
    let target = ssh_target(session)?;
    #[cfg(unix)]
    return find_socket(target).or_else(|| crate::master::open(target));
    #[cfg(not(unix))]
    find_socket(target)
}

/// Runs `command` in the session; `None` when the session is unreachable
/// (spawn failure, timeout or a non-zero exit).
pub fn run(session: &RemoteSessionType, command: &str, timeout: Duration) -> Option<String> {
    let socket = session_socket(session);
    let invocation = capture_invocation(session, command, socket.as_deref(), find_binary)?;
    let args: Vec<&str> = invocation.args.iter().map(String::as_str).collect();
    let output = process::run(&invocation.program, &args, None, timeout).ok()?;
    output.success().then_some(output.stdout)
}

/// Runs a POSIX `script` through `sh -c`, whatever the login shell is.
pub fn run_script(session: &RemoteSessionType, script: &str) -> Option<String> {
    run(session, &format!("sh -c {}", shell_escape(script)), COMMAND_TIMEOUT)
}

/// SHA-256 of `data`; only for the managed socket name, so no crate.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] =
        [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for chunk in message.chunks(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, value) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bin(name: &str) -> Option<String> {
        Some(format!("/bin/{name}"))
    }

    fn container(tool: ContainerTool, target: &str) -> RemoteSessionType {
        RemoteSessionType::Container { target: target.into(), tool }
    }

    #[test]
    fn ssh_capture_uses_alias_and_socket() {
        let session = RemoteSessionType::Ssh { host: "10.0.0.1".into(), alias: Some("prod".into()) };
        let inv = capture_invocation(&session, "echo ~", Some("/s"), bin).unwrap();
        assert_eq!(inv.program, "/usr/bin/ssh");
        assert_eq!(
            inv.args,
            strings(&[
                "-n",
                "-o",
                "ConnectTimeout=3",
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-o",
                "BatchMode=yes",
                "-o",
                "ControlPath=/s",
                "prod",
                "echo ~"
            ])
        );
        let mosh = RemoteSessionType::Mosh { host: "box".into() };
        let inv = capture_invocation(&mosh, "x", None, bin).unwrap();
        assert_eq!(&inv.args[inv.args.len() - 2..], &strings(&["box", "x"]));
    }

    #[test]
    fn container_capture_argv() {
        let argv = |tool, target| capture_invocation(&container(tool, target), "ls", None, bin).unwrap().args;
        assert_eq!(argv(ContainerTool::Docker, "web"), strings(&["exec", "web", "sh", "-c", "ls"]));
        assert_eq!(argv(ContainerTool::Kubectl, "pod"), strings(&["exec", "pod", "--", "sh", "-c", "ls"]));
        assert_eq!(argv(ContainerTool::Limactl, "vm"), strings(&["shell", "vm", "sh", "-c", "ls"]));
        assert_eq!(argv(ContainerTool::Adb, "dev"), strings(&["shell", "sh -c ls"]));
        assert_eq!(argv(ContainerTool::Vagrant, ""), strings(&["ssh", "-c", "ls"]));
        assert_eq!(argv(ContainerTool::Vagrant, "web"), strings(&["ssh", "web", "-c", "ls"]));
        assert_eq!(argv(ContainerTool::Colima, "p"), strings(&["ssh", "--profile", "p", "--", "sh", "-c", "ls"]));
        assert_eq!(argv(ContainerTool::Distrobox, "box"), strings(&["enter", "box", "--", "sh", "-c", "ls"]));
        let inv = capture_invocation(&container(ContainerTool::Docker, "web"), "ls", None, bin).unwrap();
        assert_eq!(inv.program, "/bin/docker");
        assert_eq!(capture_invocation(&container(ContainerTool::Docker, "web"), "ls", None, |_| None), None);
    }

    #[test]
    fn stream_argv() {
        let argv = |tool, target| stream_invocation(&container(tool, target), "tar", None, bin).map(|i| i.args);
        assert_eq!(argv(ContainerTool::Docker, "web"), Some(strings(&["exec", "-i", "web", "sh", "-c", "tar"])));
        assert_eq!(argv(ContainerTool::Oc, "pod"), Some(strings(&["exec", "-i", "pod", "--", "sh", "-c", "tar"])));
        assert_eq!(argv(ContainerTool::Lxc, "c"), Some(strings(&["exec", "c", "--", "sh", "-c", "tar"])));
        assert_eq!(argv(ContainerTool::Adb, "d"), None);
        assert_eq!(argv(ContainerTool::Toolbox, "t"), None);
        let ssh = RemoteSessionType::Ssh { host: "h".into(), alias: None };
        let inv = stream_invocation(&ssh, "cd /x && exec tar -xf -", None, bin).unwrap();
        assert_eq!(inv.args[0], "-o", "no -n: stdin carries the archive");
        assert_eq!(inv.args.last().unwrap(), "sh -c 'cd /x && exec tar -xf -'");
    }

    #[test]
    fn socket_names_match_whole_words() {
        assert!(socket_name_contains("cm-deploy@db1:22", "db1"));
        assert!(!socket_name_contains("cm-deploy@db10:22", "db1"));
        assert!(!socket_name_contains("cm-deploy@db1.example:22", "db1"));
        assert!(socket_name_contains("DB1-22", "db1"));
        assert!(!socket_name_contains("x", ""));
        assert_eq!(socket_terms("Root@Host"), vec!["root".to_string(), "host".to_string()]);
    }

    #[test]
    fn sha256_known_vectors() {
        let hex = |d: &[u8]| sha256(d).iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(hex(&[b'a'; 64]), "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb");
    }

    #[test]
    fn managed_socket_names() {
        assert_eq!(managed_socket_name("abc"), "boo-cm-abc-ba7816bf8f01");
        assert!(managed_socket_name("me@host.example.com").starts_with("boo-cm-me-host-example-com-"));
    }

    #[cfg(unix)]
    #[test]
    fn transfer_support() {
        assert!(transfer_supported(&RemoteSessionType::Mosh { host: "h".into() }));
        assert!(!transfer_supported(&container(ContainerTool::Distrobox, "b")));
        assert!(find_binary("sh").is_some());
    }
}
