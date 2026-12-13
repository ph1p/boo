//! Command name and line of a process by pid: what the daemon reports as a
//! terminal's foreground program, so a client on another machine can tell
//! `claude` from the shell without a process table of its own.

/// Longest command line sent, in bytes.
const MAX_CMD: usize = 1024;

/// A process's command name and full command line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcDesc {
    pub name: String,
    pub cmd: String,
}

/// Looks `pid` up; `None` when it is gone or unreadable.
pub fn describe(pid: i32) -> Option<ProcDesc> {
    if pid <= 0 {
        return None;
    }
    platform::describe(pid)
}

/// Who owns `pid` and when it started (an opaque, per-boot value), so a
/// reused pid does not pass for the process that had it before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub started: u64,
    pub uid: u32,
}

/// The identity of `pid`; `None` when it is gone or unreadable.
pub fn identity(pid: i32) -> Option<Identity> {
    if pid <= 0 {
        return None;
    }
    platform::identity(pid)
}

/// The foreground process group of the terminal `pid` runs on.
pub fn foreground_group(pid: i32) -> Option<i32> {
    if pid <= 0 {
        return None;
    }
    platform::foreground_group(pid).filter(|group| *group > 0)
}

/// Joins argv with spaces, capped at [`MAX_CMD`] bytes on a char boundary.
pub fn join_cmd(args: &[String]) -> String {
    let mut cmd = args.join(" ");
    if cmd.len() > MAX_CMD {
        let mut end = MAX_CMD;
        while !cmd.is_char_boundary(end) {
            end -= 1;
        }
        cmd.truncate(end);
    }
    cmd
}

/// The arguments of a Linux `/proc/<pid>/cmdline` (NUL-terminated strings).
pub fn parse_cmdline(raw: &[u8]) -> Vec<String> {
    raw.split(|b| *b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect()
}

/// The arguments of a macOS `KERN_PROCARGS2` buffer: `argc` (native i32), the
/// executable path, NUL padding, then `argc` NUL-terminated arguments (the
/// environment follows and is ignored).
pub fn parse_procargs2(raw: &[u8]) -> Vec<String> {
    let Some(head) = raw.get(..4) else { return Vec::new() };
    let argc = i32::from_ne_bytes([head[0], head[1], head[2], head[3]]);
    let mut rest = &raw[4..];
    // The executable path, then its padding.
    let Some(end) = rest.iter().position(|b| *b == 0) else { return Vec::new() };
    rest = &rest[end..];
    while let Some((0, tail)) = rest.split_first() {
        rest = tail;
    }
    let mut args = Vec::new();
    for _ in 0..argc.max(0) {
        let Some(end) = rest.iter().position(|b| *b == 0) else { break };
        args.push(String::from_utf8_lossy(&rest[..end]).into_owned());
        rest = &rest[end + 1..];
    }
    args
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{join_cmd, parse_cmdline, Identity, ProcDesc};
    use std::os::unix::fs::MetadataExt;

    /// The fields of `/proc/<pid>/stat` after the command's closing paren,
    /// starting with `state` (field 3).
    fn stat_field(pid: i32, index: usize) -> Option<String> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        stat[stat.rfind(')')? + 1..].split_whitespace().nth(index).map(str::to_string)
    }

    pub fn identity(pid: i32) -> Option<Identity> {
        // Field 22, `starttime`.
        let started = stat_field(pid, 19)?.parse().ok()?;
        let uid = std::fs::metadata(format!("/proc/{pid}")).ok()?.uid();
        Some(Identity { started, uid })
    }

    pub fn foreground_group(pid: i32) -> Option<i32> {
        // Field 8, `tpgid`.
        stat_field(pid, 5)?.parse().ok()
    }

    pub fn describe(pid: i32) -> Option<ProcDesc> {
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
        let args = std::fs::read(format!("/proc/{pid}/cmdline")).map(|raw| parse_cmdline(&raw)).unwrap_or_default();
        Some(ProcDesc { name: comm.trim().to_string(), cmd: join_cmd(&args) })
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{join_cmd, parse_procargs2, Identity, ProcDesc};

    const CTL_KERN: libc::c_int = 1;
    const KERN_PROCARGS2: libc::c_int = 49;

    pub fn describe(pid: i32) -> Option<ProcDesc> {
        let mut name = [0u8; 256];
        // SAFETY: `name` is a writable buffer of the length given.
        let len = unsafe { libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) };
        if len <= 0 {
            return None;
        }
        let name = String::from_utf8_lossy(&name[..len as usize]).into_owned();
        Some(ProcDesc { name, cmd: join_cmd(&args(pid)) })
    }

    pub fn identity(pid: i32) -> Option<Identity> {
        let info = bsd_info(pid)?;
        Some(Identity { started: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec, uid: info.pbi_uid })
    }

    pub fn foreground_group(pid: i32) -> Option<i32> {
        i32::try_from(bsd_info(pid)?.e_tpgid).ok()
    }

    fn bsd_info(pid: i32) -> Option<libc::proc_bsdinfo> {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is a writable proc_bsdinfo of `size` bytes.
        let written = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size)
        };
        (written == size).then_some(info)
    }

    fn args(pid: i32) -> Vec<String> {
        let mut buf = vec![0u8; 64 * 1024];
        let mut mib = [CTL_KERN, KERN_PROCARGS2, pid];
        let mut size: libc::size_t = buf.len();
        // SAFETY: `mib` names three ints, `buf` is writable for `size` bytes.
        let rc =
            unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) };
        if rc != 0 {
            return Vec::new();
        }
        parse_procargs2(&buf[..size.min(buf.len())])
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use super::{Identity, ProcDesc};

    pub fn describe(_pid: i32) -> Option<ProcDesc> {
        None
    }

    #[cfg(not(windows))]
    pub fn identity(_pid: i32) -> Option<Identity> {
        None
    }

    /// The creation time (100 ns ticks since 1601) and the login session of
    /// a running process. The session stands in for the Unix uid: session 0
    /// holds services, as uid 0 holds root.
    #[cfg(windows)]
    pub fn identity(pid: i32) -> Option<Identity> {
        use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, STILL_ACTIVE};
        use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let pid = u32::try_from(pid).ok()?;
        // SAFETY: OpenProcess takes no pointers; a null handle means failure.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return None;
        }
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        let mut code = 0u32;
        // SAFETY: `process` is a valid handle, every out pointer points to a
        // live local, and the handle is closed once below.
        let (timed, alive) = unsafe {
            let timed = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) != 0;
            let alive = GetExitCodeProcess(process, &mut code) != 0 && code == STILL_ACTIVE as u32;
            CloseHandle(process);
            (timed, alive)
        };
        if !timed || !alive {
            return None;
        }
        let mut session = 0u32;
        // SAFETY: `session` is a live local the call writes to.
        if unsafe { ProcessIdToSessionId(pid, &mut session) } == 0 {
            return None;
        }
        let started = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        Some(Identity { started, uid: session })
    }

    pub fn foreground_group(_pid: i32) -> Option<i32> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmdline_splits_on_nul() {
        assert_eq!(parse_cmdline(b"node\0/x/claude\0--resume\0"), ["node", "/x/claude", "--resume"]);
        assert!(parse_cmdline(b"").is_empty());
    }

    #[test]
    fn procargs2_skips_path_and_padding_and_env() {
        let mut raw = 2i32.to_ne_bytes().to_vec();
        raw.extend_from_slice(b"/usr/bin/codex\0\0\0\0codex\0--yolo\0HOME=/root\0");
        assert_eq!(parse_procargs2(&raw), ["codex", "--yolo"]);
        assert!(parse_procargs2(&[1, 0]).is_empty());
        assert!(parse_procargs2(&1i32.to_ne_bytes()).is_empty());
    }

    #[test]
    fn long_command_lines_are_cut_on_a_char_boundary() {
        let args = vec!["ü".repeat(MAX_CMD)];
        let cmd = join_cmd(&args);
        assert!(cmd.len() <= MAX_CMD);
        assert!(cmd.chars().all(|c| c == 'ü'));
    }

    #[test]
    fn describes_this_process() {
        assert!(describe(0).is_none());
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        assert!(!describe(std::process::id() as i32).unwrap().name.is_empty());
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        assert!(identity(std::process::id() as i32).is_some());
        assert!(identity(0).is_none());
    }
}
