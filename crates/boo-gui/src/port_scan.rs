//! The listening TCP ports of every terminal in Boo, for the status bar's
//! ports chip.
//!
//! A [`PortMonitor`] polls on its own thread, only while the status bar keeps
//! asking for it: the bar hands it the shell pids of the terminal tabs each
//! frame, and the thread walks their descendants and collects every process
//! that listens. Linux reads `/proc`; macOS asks `lsof` and `ps` (libc has no
//! socket-info structs); Windows asks Toolhelp and the IP helper.

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How often the monitor looks while servers and terminals come and go.
const POLL: Duration = Duration::from_secs(2);
/// The longest it waits once nothing changes. A scan runs `ps` and `lsof` on
/// macOS, about 0.1 s of CPU time.
const POLL_MAX: Duration = Duration::from_secs(8);
/// The monitor stops when nobody asked for this long.
const IDLE: Duration = Duration::from_secs(6);
/// The chip names this many ports before it only counts them.
const NAMED_PORTS: usize = 3;

/// One listening server: a port, the process that holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortServer {
    pub port: u16,
    pub pid: i32,
    pub process: String,
    /// The shell it was started from, one of the roots of the scan.
    pub shell: i32,
}

impl PortServer {
    /// `http://localhost:3000`
    pub fn url(&self) -> String {
        format!("http://localhost:{}", self.port)
    }
}

/// The chip's text: `⇄ 3000 · 5173`, or `⇄ 4 ports` past three.
pub fn label(servers: &[PortServer]) -> String {
    if servers.len() <= NAMED_PORTS {
        let ports: Vec<String> = servers.iter().map(|s| s.port.to_string()).collect();
        format!("\u{21C4} {}", ports.join(" \u{00B7} "))
    } else {
        format!("\u{21C4} {} ports", servers.len())
    }
}

/// Sorts by port and keeps the first process per port.
pub fn dedup(mut servers: Vec<PortServer>) -> Vec<PortServer> {
    servers.sort_by_key(|s| (s.port, s.pid));
    servers.dedup_by_key(|s| s.port);
    servers
}

/// The `roots` and everything below them in the process tree, from `(pid,
/// parent)` pairs, each with its nearest root.
pub fn descendants(roots: &[i32], parents: &[(i32, i32)]) -> HashMap<i32, i32> {
    let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
    for &(pid, parent) in parents {
        children.entry(parent).or_default().push(pid);
    }
    let mut found: HashMap<i32, i32> = roots.iter().filter(|pid| **pid > 0).map(|pid| (*pid, *pid)).collect();
    let mut stack: Vec<(i32, i32)> = found.iter().map(|(pid, root)| (*pid, *root)).collect();
    while let Some((pid, root)) = stack.pop() {
        for &child in children.get(&pid).into_iter().flatten() {
            if let Entry::Vacant(slot) = found.entry(child) {
                slot.insert(root);
                stack.push((child, root));
            }
        }
    }
    found
}

/// The listening sockets in the text of `/proc/net/tcp` or `tcp6`: local
/// port and inode of every line in the LISTEN state (`0A`).
pub fn parse_proc_net_tcp(text: &str) -> Vec<(u16, u64)> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            // sl local_address rem_address st tx:rx tr:when retrnsmt uid timeout inode
            if fields.get(3) != Some(&"0A") {
                return None;
            }
            let port = u16::from_str_radix(fields.get(1)?.rsplit(':').next()?, 16).ok()?;
            let inode = fields.get(9)?.parse().ok()?;
            Some((port, inode))
        })
        .collect()
}

/// `pid ppid` lines, as `ps -axo pid=,ppid=` prints them.
pub fn parse_ps(text: &str) -> Vec<(i32, i32)> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some((fields.next()?.parse().ok()?, fields.next()?.parse().ok()?))
        })
        .collect()
}

/// `lsof -nP -iTCP -sTCP:LISTEN -Fpcn` output: a `p` line per process, its
/// `c` command, then an `n` line per listening address (`*:3000`,
/// `[::1]:5173`). Returns `(pid, command, port)`.
pub fn parse_lsof(text: &str) -> Vec<(i32, String, u16)> {
    let (mut pid, mut command) = (0, String::new());
    let mut found = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.get(1..) else { continue };
        match line.as_bytes()[0] {
            b'p' => pid = rest.parse().unwrap_or(0),
            b'c' => command = rest.to_string(),
            b'n' => {
                let port = rest.trim_end_matches(" (LISTEN)").rsplit(':').next().and_then(|p| p.parse().ok());
                if let (true, Some(port)) = (pid > 0, port) {
                    found.push((pid, command.clone(), port));
                }
            }
            _ => {}
        }
    }
    found
}

/// Every `(pid, parent)` pair on the machine.
#[cfg(target_os = "macos")]
fn process_parents() -> Vec<(i32, i32)> {
    run("ps", &["-axo", "pid=,ppid="]).map(|text| parse_ps(&text)).unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn process_parents() -> Vec<(i32, i32)> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten()
        .filter_map(|entry| {
            let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            // Fields after the command's closing paren: state ppid ...
            let rest = &stat[stat.rfind(')')? + 1..];
            Some((pid, rest.split_whitespace().nth(1)?.parse().ok()?))
        })
        .collect()
}

#[cfg(windows)]
fn process_parents() -> Vec<(i32, i32)> {
    windows::processes().into_iter().map(|(pid, parent, _)| (pid, parent)).collect()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn process_parents() -> Vec<(i32, i32)> {
    Vec::new()
}

/// The listening servers among `pids`, which name the shell of each process.
#[cfg(target_os = "macos")]
fn listeners(pids: &HashMap<i32, i32>) -> Vec<PortServer> {
    // Only these processes: lsof is slow over the whole machine.
    let list: Vec<String> = pids.keys().map(i32::to_string).collect();
    let args = ["-nP", "-a", "-p", &list.join(","), "-iTCP", "-sTCP:LISTEN", "-Fpcn"];
    let Some(text) = run("lsof", &args) else { return Vec::new() };
    parse_lsof(&text)
        .into_iter()
        .filter_map(|(pid, process, port)| Some(PortServer { port, pid, process, shell: *pids.get(&pid)? }))
        .collect()
}

#[cfg(target_os = "linux")]
fn listeners(pids: &HashMap<i32, i32>) -> Vec<PortServer> {
    let mut by_inode: HashMap<u64, u16> = HashMap::new();
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        by_inode.extend(parse_proc_net_tcp(&text).into_iter().map(|(port, inode)| (inode, port)));
    }
    let mut found = Vec::new();
    for (&pid, &shell) in pids {
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
        let process = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default().trim().to_string();
        for fd in fds.flatten() {
            let Ok(link) = std::fs::read_link(fd.path()) else { continue };
            let inode = link.to_str().and_then(|s| s.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok());
            if let Some(port) = inode.and_then(|inode| by_inode.get(&inode)) {
                found.push(PortServer { port: *port, pid, process: process.clone(), shell });
            }
        }
    }
    found
}

#[cfg(windows)]
fn listeners(pids: &HashMap<i32, i32>) -> Vec<PortServer> {
    let found: Vec<(u16, i32)> = windows::listening().into_iter().filter(|(_, pid)| pids.contains_key(pid)).collect();
    if found.is_empty() {
        return Vec::new();
    }
    let names: HashMap<i32, String> = windows::processes().into_iter().map(|(pid, _, name)| (pid, name)).collect();
    let name = |pid: i32| names.get(&pid).map(|name| name.trim_end_matches(".exe").to_string()).unwrap_or_default();
    found.into_iter().map(|(port, pid)| PortServer { port, pid, process: name(pid), shell: pids[&pid] }).collect()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn listeners(_pids: &HashMap<i32, i32>) -> Vec<PortServer> {
    Vec::new()
}

#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = boo_core::process::command(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    // lsof exits 1 when nothing listens; its stdout is still the answer.
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The servers listening under the shells `roots`, by port.
pub fn scan(roots: &[i32]) -> Vec<PortServer> {
    if roots.is_empty() {
        return Vec::new();
    }
    let pids = descendants(roots, &process_parents());
    dedup(listeners(&pids))
}

/// Stops a server (SIGTERM; Windows ends the process), after checking `pid` still listens on `port`
/// under one of `roots` (the pid may have been reused since the last scan).
pub fn stop(server: &PortServer, roots: &[i32]) -> bool {
    if !scan(roots).iter().any(|s| s.pid == server.pid && s.port == server.port) {
        return false;
    }
    terminate(server.pid)
}

#[cfg(unix)]
fn terminate(pid: i32) -> bool {
    // SAFETY: kill(2) takes plain integers.
    pid > 1 && unsafe { libc::kill(pid, libc::SIGTERM) } == 0
}

#[cfg(windows)]
use windows::terminate;

#[derive(Default)]
struct Shared {
    roots: Mutex<Vec<i32>>,
    servers: Mutex<Vec<PortServer>>,
    /// When the status bar last asked.
    asked: Mutex<Option<Instant>>,
    running: AtomicBool,
    ctx: Mutex<Option<egui::Context>>,
}

/// The background poller. Cheap to clone; all clones share one thread.
#[derive(Clone, Default)]
pub struct PortMonitor {
    shared: Arc<Shared>,
}

/// The one monitor of the app.
pub fn monitor() -> &'static PortMonitor {
    static MONITOR: OnceLock<PortMonitor> = OnceLock::new();
    MONITOR.get_or_init(PortMonitor::default)
}

impl PortMonitor {
    /// Declares interest in the servers under `roots` and returns the latest
    /// scan. Starts the thread if it is not running; the thread repaints
    /// `ctx` when the answer changes.
    pub fn request(&self, roots: Vec<i32>, ctx: &egui::Context) -> Vec<PortServer> {
        let shared = &self.shared;
        *shared.asked.lock().unwrap() = Some(Instant::now());
        *shared.ctx.lock().unwrap() = Some(ctx.clone());
        // Servers of closed terminals go at once, new ones wait for the scan.
        shared.servers.lock().unwrap().retain(|server| roots.contains(&server.shell));
        *shared.roots.lock().unwrap() = roots;
        if !shared.running.swap(true, Ordering::SeqCst) {
            let shared = Arc::clone(shared);
            std::thread::spawn(move || poll(&shared));
        }
        shared.servers.lock().unwrap().clone()
    }

    /// The pids the last request named.
    pub fn roots(&self) -> Vec<i32> {
        self.shared.roots.lock().unwrap().clone()
    }
}

/// The wait after a scan: [`POLL`] after a change, else twice the last wait
/// up to [`POLL_MAX`].
fn next_wait(last: Duration, changed: bool) -> Duration {
    if changed {
        POLL
    } else {
        (last * 2).min(POLL_MAX)
    }
}

fn poll(shared: &Shared) {
    let mut wait = POLL;
    let mut scanned = Vec::new();
    loop {
        let roots = shared.roots.lock().unwrap().clone();
        let found = scan(&roots);
        let changed = {
            let mut servers = shared.servers.lock().unwrap();
            let changed = *servers != found;
            *servers = found;
            changed
        };
        if changed {
            if let Some(ctx) = shared.ctx.lock().unwrap().as_ref() {
                ctx.request_repaint();
            }
        }
        wait = next_wait(wait, changed || roots != scanned);
        scanned = roots;
        // In short steps, so a new terminal is not left waiting.
        let start = Instant::now();
        while start.elapsed() < wait {
            std::thread::sleep(POLL.min(wait - start.elapsed().min(wait)));
            if *shared.roots.lock().unwrap() != scanned {
                break;
            }
        }
        let idle = shared.asked.lock().unwrap().is_none_or(|at| at.elapsed() > IDLE);
        // The last answer stays, so the chip does not blink out until the
        // next scan.
        if idle {
            shared.running.store(false, Ordering::SeqCst);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(port: u16, pid: i32) -> PortServer {
        PortServer { port, pid, process: "node".into(), shell: 1 }
    }

    #[test]
    fn scans_slow_down_until_something_changes() {
        let waits: Vec<u64> = std::iter::successors(Some(POLL), |&last| Some(next_wait(last, false)))
            .take(4)
            .map(|wait| wait.as_secs())
            .collect();
        assert_eq!(waits, [2, 4, 8, 8]);
        assert_eq!(next_wait(POLL_MAX, true), POLL);
    }

    #[test]
    fn the_label_names_three_ports_then_counts() {
        assert_eq!(label(&[server(3000, 1)]), "\u{21C4} 3000");
        assert_eq!(label(&[server(3000, 1), server(5173, 2)]), "\u{21C4} 3000 \u{00B7} 5173");
        let four: Vec<PortServer> = (0..4).map(|i| server(3000 + i, 1)).collect();
        assert_eq!(label(&four), "\u{21C4} 4 ports");
    }

    #[test]
    fn servers_sort_by_port_and_keep_one_per_port() {
        let got = dedup(vec![server(5173, 4), server(3000, 9), server(3000, 2)]);
        assert_eq!(got, vec![server(3000, 2), server(5173, 4)]);
    }

    #[test]
    fn proc_net_tcp_keeps_only_listeners() {
        let text = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 00000000:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 12345 1 0 100 4 0\n\
   1: 0100007F:1F90 0100007F:D2A0 01 00000000:00000000 00:00000000 00000000  1000        0 777 1 0 100 4 0\n\
   2: 00000000000000000000000001000000:14E5 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 999 1 0 100 4 0\n";
        assert_eq!(parse_proc_net_tcp(text), vec![(3000, 12345), (5349, 999)]);
    }

    #[test]
    fn lsof_output_gives_pid_command_and_port() {
        let text = "p100\ncnode\nn*:3000\nn[::1]:3000\np200\ncpython3\nn127.0.0.1:8000\n";
        assert_eq!(
            parse_lsof(text),
            vec![(100, "node".to_string(), 3000), (100, "node".to_string(), 3000), (200, "python3".to_string(), 8000)]
        );
    }

    #[test]
    fn ps_lines_are_pid_and_parent() {
        assert_eq!(parse_ps("  1     0\n 20     1\nbad\n"), vec![(1, 0), (20, 1)]);
    }

    #[test]
    fn descendants_walk_the_tree_below_the_roots() {
        let parents = [(2, 1), (3, 2), (4, 2), (5, 99), (6, 3)];
        let got = descendants(&[2], &parents);
        assert_eq!(got, HashMap::from([(2, 2), (3, 2), (4, 2), (6, 2)]));
        // A shell below another shell keeps its own children.
        assert_eq!(descendants(&[2, 3], &parents)[&6], 3);
        assert!(descendants(&[0, -1], &parents).is_empty());
    }
}
