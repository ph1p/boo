//! What the port scan asks Windows: the process list, the listening sockets
//! and the end of a process.

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;

/// `(pid, parent, executable name)` of every process.
pub fn processes() -> Vec<(i32, i32, String)> {
    // SAFETY: plain call; the handle is closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
        return Vec::new();
    }
    let mut found = Vec::new();
    // SAFETY: a zeroed PROCESSENTRY32W is valid once dwSize is set.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: `snapshot` is open and `entry` is a live, sized out-struct.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while more {
        let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
        found.push((entry.th32ProcessID as i32, entry.th32ParentProcessID as i32, name));
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    // SAFETY: `snapshot` is open and not used again.
    unsafe { CloseHandle(snapshot) };
    found
}

/// `(port, pid)` of every listening TCP socket, IPv4 and IPv6.
pub fn listening() -> Vec<(u16, i32)> {
    let mut found: Vec<(u16, i32)> = rows::<MIB_TCPROW_OWNER_PID>(AF_INET)
        .iter()
        .map(|row| (port(row.dwLocalPort), row.dwOwningPid as i32))
        .collect();
    found.extend(
        rows::<MIB_TCP6ROW_OWNER_PID>(AF_INET6).iter().map(|row| (port(row.dwLocalPort), row.dwOwningPid as i32)),
    );
    found
}

/// The low two bytes hold the port in network order.
fn port(raw: u32) -> u16 {
    u16::from_be(raw as u16)
}

/// The rows of the listener table of `family`: a count, then `Row`s. `Row`
/// must be the owner-pid row of that family.
fn rows<Row: Copy>(family: u32) -> Vec<Row> {
    // Room for the table to grow between two calls.
    let mut size = 16 * 1024u32;
    for _ in 0..4 {
        // u32s, as both row types are made of 4-byte aligned fields.
        let mut buffer = vec![0u32; (size as usize).div_ceil(4)];
        size = (buffer.len() * 4) as u32;
        // SAFETY: `buffer` is `size` bytes long and lives through the call.
        let result = unsafe {
            GetExtendedTcpTable(buffer.as_mut_ptr().cast(), &mut size, 0, family, TCP_TABLE_OWNER_PID_LISTENER, 0)
        };
        if result == 0 {
            let fits = (buffer.len() - 1) * 4 / std::mem::size_of::<Row>();
            let count = (buffer[0] as usize).min(fits);
            // SAFETY: `count` plain-data rows start after the count, inside
            // the buffer and aligned to 4 bytes.
            return unsafe { std::slice::from_raw_parts(buffer.as_ptr().add(1).cast::<Row>(), count) }.to_vec();
        }
        // Too small: `size` now says how much it takes.
        size = size.saturating_add(4 * 1024);
    }
    Vec::new()
}

/// Ends `pid`; Windows has no signal to ask it with.
pub fn terminate(pid: i32) -> bool {
    let Ok(pid) = u32::try_from(pid) else { return false };
    if pid == 0 {
        return false;
    }
    // SAFETY: the handle is checked, used once and closed.
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if process.is_null() {
            return false;
        }
        let ended = TerminateProcess(process, 1) != 0;
        CloseHandle(process);
        ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_listener_of_this_process() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let me = std::process::id() as i32;
        assert!(listening().contains(&(port, me)));
        assert!(processes().iter().any(|(pid, _, name)| *pid == me && !name.is_empty()));
    }
}
