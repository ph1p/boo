#![cfg(unix)]
//! The daemon in-process on a temp socket: terminals outlive the clients.

use boo_server::client::{connect_or_start_idle, Client, Event};
use boo_server::proto::SpawnReq;
use boo_server::server::{Config, Server};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

fn temp_socket(name: &str) -> PathBuf {
    // Short: unix socket paths top out near 100 bytes.
    let dir = std::env::temp_dir().join(format!("bpd-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("s")
}

fn start(name: &str) -> (PathBuf, std::thread::JoinHandle<()>) {
    let socket = temp_socket(name);
    let server = Server::bind(Config::new(&socket)).unwrap();
    let handle = std::thread::spawn(move || server.run().unwrap());
    (socket, handle)
}

fn sh(id: &str, script: &str) -> SpawnReq {
    SpawnReq {
        id: id.into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cols: 80,
        rows: 24,
        ..Default::default()
    }
}

/// Collects output until `needle` shows up or the time is up.
fn wait_for(seed: &[u8], rx: &Receiver<Event>, needle: &str) -> Vec<u8> {
    let mut all = seed.to_vec();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !String::from_utf8_lossy(&all).contains(needle) && Instant::now() < deadline {
        if let Ok(Event::Output(bytes)) = rx.recv_timeout(Duration::from_millis(100)) {
            all.extend(bytes);
        }
    }
    all
}

#[test]
fn terminal_survives_detach_and_replays() {
    let (socket, server) = start("survive");
    let client = Client::connect(&socket).unwrap();
    let pid = client.spawn(&sh("t1", "echo hi; sleep 5")).unwrap();
    assert!(pid > 0);

    let (replay, rx) = client.attach("t1", 0, 0).unwrap();
    let seen = wait_for(&replay.bytes, &rx, "hi");
    assert!(String::from_utf8_lossy(&seen).contains("hi"));
    client.detach("t1");
    drop(rx);

    // A second connection, as after an app restart, still sees it.
    drop(client);
    let client = Client::connect(&socket).unwrap();
    let listed = client.list().unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].alive);
    assert_eq!(listed[0].id, "t1");
    let (replay, _rx) = client.attach("t1", 100, 30).unwrap();
    assert!(String::from_utf8_lossy(&replay.bytes).contains("hi"));
    // The replay tells how the terminal ran: the size before this attach resized it.
    assert_eq!((replay.pid, replay.alive), (pid, true));
    assert_eq!((replay.cols, replay.rows), (listed[0].cols, listed[0].rows));
    assert_eq!(client.list().unwrap()[0].cols, 100);

    let info = client.query("t1").unwrap();
    assert!(info.fg_pid > 0);

    client.kill("t1", 0).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !client.list().unwrap().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(client.list().unwrap().is_empty());

    client.shutdown().unwrap();
    server.join().unwrap();
    assert!(!socket.exists());
}

#[test]
fn input_reaches_the_program_and_exit_is_reported() {
    let (socket, server) = start("input");
    let client = Client::connect(&socket).unwrap();
    client.spawn(&sh("t2", "read x; echo got:$x; exit 7")).unwrap();
    let (replay, rx) = client.attach("t2", 0, 0).unwrap();
    client.input("t2", b"abc\n").unwrap();
    let seen = wait_for(&replay.bytes, &rx, "got:abc");
    assert!(String::from_utf8_lossy(&seen).contains("got:abc"));
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut code = None;
    while code.is_none() && Instant::now() < deadline {
        if let Ok(Event::Exited { code: c, .. }) = rx.recv_timeout(Duration::from_millis(100)) {
            code = Some(c);
        }
    }
    assert_eq!(code, Some(7));
    // Dead terminals stay listed with their code until killed.
    let entry = client.list().unwrap().remove(0);
    assert!(!entry.alive);
    assert_eq!(entry.exit_code, Some(7));
    client.kill("t2", 0).unwrap();
    client.shutdown().unwrap();
    server.join().unwrap();
}

#[test]
fn unknown_terminal_and_duplicate_spawn_are_errors() {
    let (socket, server) = start("errors");
    let client = Client::connect(&socket).unwrap();
    assert!(client.attach("nope", 0, 0).is_err());
    client.spawn(&sh("t3", "sleep 5")).unwrap();
    assert!(client.spawn(&sh("t3", "sleep 5")).is_err());
    client.ping().unwrap();
    client.shutdown().unwrap();
    server.join().unwrap();
}

#[test]
fn idle_daemon_exits() {
    let socket = temp_socket("idle");
    let mut config = Config::new(&socket);
    config.idle_exit = Duration::from_millis(600);
    let server = Server::bind(config).unwrap();
    let started = Instant::now();
    std::thread::spawn(move || server.run().unwrap()).join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!socket.exists());
}

/// A daemon from another build, in-process on its own socket.
fn start_stale(name: &str) -> (PathBuf, std::thread::JoinHandle<()>) {
    let socket = temp_socket(name);
    let mut config = Config::new(&socket);
    config.build = "0.0.1-old".into();
    let server = Server::bind(config).unwrap();
    let handle = std::thread::spawn(move || server.run().unwrap());
    (socket, handle)
}

#[test]
fn a_stale_idle_daemon_is_replaced() {
    let (socket, old) = start_stale("stale-idle");
    assert!(!Client::connect(&socket).unwrap().is_current());
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_boo-server"));
    let client = connect_or_start_idle(&socket, exe, Duration::from_secs(5), Some(Duration::from_secs(1))).unwrap();
    old.join().unwrap();
    assert!(client.is_current(), "runs {:?}", client.daemon_build());
    client.shutdown().unwrap();
}

#[test]
fn a_stale_daemon_with_terminals_stays() {
    let (socket, old) = start_stale("stale-busy");
    let first = Client::connect(&socket).unwrap();
    first.spawn(&sh("t1", "sleep 30")).unwrap();
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_boo-server"));
    let client = connect_or_start_idle(&socket, exe, Duration::from_secs(5), None).unwrap();
    assert_eq!(client.daemon_build(), "0.0.1-old");
    client.shutdown().unwrap();
    old.join().unwrap();
}
