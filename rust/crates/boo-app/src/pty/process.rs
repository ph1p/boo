//! Process lookups for local terminals: orphaned daemon terminals and the
//! foreground process group.

#[cfg(unix)]
use std::collections::HashSet;
#[cfg(unix)]
use std::time::Duration;

/// The ids of terminals to kill: alive, attached by nobody (`clients` is
/// known and zero) and not in `referenced`.
#[cfg(unix)]
pub(super) fn orphans(entries: &[boo_ptyd::proto::Entry], referenced: &HashSet<String>) -> Vec<String> {
    entries
        .iter()
        .filter(|entry| entry.alive && entry.clients == 0 && !referenced.contains(&entry.id))
        .map(|entry| entry.id.clone())
        .collect()
}

/// How long [`PtyFrontend::reap_orphans`] waits between its two looks, so a
/// terminal spawned and about to be attached is not taken for an orphan.
#[cfg(unix)]
pub(super) const REAP_GRACE: Duration = Duration::from_secs(2);

/// The foreground process group of the terminal `pid` runs on.
#[cfg(target_os = "linux")]
pub(super) fn foreground_group(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Fields after the command's closing paren: state ppid pgrp session tty_nr tpgid.
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(5)?.parse().ok().filter(|group: &i32| *group > 0)
}

#[cfg(target_os = "macos")]
pub(super) fn foreground_group(pid: i32) -> Option<i32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a writable proc_bsdinfo of `size` bytes.
    let written = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size)
    };
    if written != size {
        return None;
    }
    i32::try_from(info.e_tpgid).ok().filter(|group| *group > 0)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn foreground_group(_pid: i32) -> Option<i32> {
    None
}
