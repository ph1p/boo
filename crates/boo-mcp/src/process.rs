//! Whether this process runs below a Boo app process.

/// Executable paths that are Boo: the macOS bundle, or a Rust frontend
/// binary (`boo-app`, `boo-gui`, `boo-headless`; `.exe` on Windows).
pub fn is_boo_executable(path: &str) -> bool {
    if path.ends_with(".app/Contents/MacOS/Boo") {
        return true;
    }
    // Both separators on every host: a Windows path has `\`.
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let name = match name.len().checked_sub(4) {
        Some(cut) if name.get(cut..).is_some_and(|ext| ext.eq_ignore_ascii_case(".exe")) => &name[..cut],
        _ => name,
    };
    ["boo-app", "boo-gui", "boo-headless"].iter().any(|boo| name.eq_ignore_ascii_case(boo))
}

/// Walks up to 64 parents of this process and reports whether one is Boo.
/// Agents started from a Boo terminal without `BOO_PANE_ID` (a sanitized
/// environment) still count as inside Boo.
pub fn has_boo_ancestor() -> bool {
    let table = process_table();
    let Some(mut current) = table.iter().find(|entry| entry.0 == std::process::id()).map(|entry| entry.1) else {
        return false;
    };
    for _ in 0..64 {
        if current <= 1 {
            return false;
        }
        let Some((_, parent, path)) = table.iter().find(|entry| entry.0 == current) else { return false };
        if is_boo_executable(path) {
            return true;
        }
        if *parent == current || *parent == 0 {
            return false;
        }
        current = *parent;
    }
    false
}

/// `(pid, parent pid, executable path)` of every process.
#[cfg(target_os = "linux")]
fn process_table() -> Vec<(u32, u32, String)> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            // The command name in parentheses may hold spaces: split after it.
            let after = &stat[stat.rfind(')')? + 1..];
            let parent: u32 = after.split_whitespace().nth(1)?.parse().ok()?;
            let path = std::fs::read_link(entry.path().join("exe"))
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default();
            Some((pid, parent, path))
        })
        .collect()
}

#[cfg(all(unix, not(target_os = "linux")))]
#[allow(clippy::disallowed_methods)] // Unix only: no console windows there.
fn process_table() -> Vec<(u32, u32, String)> {
    let Ok(output) = std::process::Command::new("/bin/ps").args(["-A", "-o", "pid=,ppid=,comm="]).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.trim_start().splitn(2, char::is_whitespace);
            let pid = fields.next()?.parse().ok()?;
            let rest = fields.next()?.trim_start();
            let mut fields = rest.splitn(2, char::is_whitespace);
            let parent = fields.next()?.parse().ok()?;
            Some((pid, parent, fields.next().unwrap_or("").trim().to_string()))
        })
        .collect()
}

/// Windows: a Toolhelp snapshot. Executable names only (no full path), which
/// [`is_boo_executable`] accepts.
#[cfg(windows)]
fn process_table() -> Vec<(u32, u32, String)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };

    // SAFETY: plain call; the handle is closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
        return Vec::new();
    }
    let mut table = Vec::new();
    // SAFETY: zeroed PROCESSENTRY32W is valid once dwSize is set.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: `snapshot` is open and `entry` is a live, sized out-struct.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while more {
        let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
        table.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    // SAFETY: `snapshot` is open and not used again.
    unsafe { CloseHandle(snapshot) };
    table
}

#[cfg(not(any(unix, windows)))]
fn process_table() -> Vec<(u32, u32, String)> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_boo_executables() {
        assert!(is_boo_executable("/Applications/Boo.app/Contents/MacOS/Boo"));
        assert!(is_boo_executable("/usr/bin/boo-app"));
        assert!(is_boo_executable("/usr/local/bin/boo-gui"));
        assert!(is_boo_executable("boo-headless"));
        assert!(is_boo_executable("C:\\Program Files\\Boo\\boo-gui.exe"));
        assert!(is_boo_executable("BOO-GUI.EXE"));
        assert!(!is_boo_executable("/usr/bin/boo"));
        assert!(!is_boo_executable("C:\\Tools\\boo.exe"));
        assert!(!is_boo_executable("/usr/bin/boo-mcp"));
        assert!(!is_boo_executable("/Applications/Boot.app/Contents/MacOS/Boot"));
    }

    #[test]
    fn process_table_lists_this_process() {
        #[cfg(any(unix, windows))]
        assert!(process_table().iter().any(|entry| entry.0 == std::process::id()));
    }
}
