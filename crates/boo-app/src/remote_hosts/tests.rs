use super::*;

fn listed(id: &str, alive: bool, pid: u32, fg_pid: u32, fg_name: &str) -> boo_server::proto::Entry {
    boo_server::proto::Entry {
        id: id.into(),
        pid,
        cwd: None,
        alive,
        cols: 80,
        rows: 24,
        exit_code: None,
        clients: 1,
        fg_pid,
        fg_name: fg_name.into(),
        fg_cmd: format!("{fg_name} --x"),
    }
}

#[test]
fn the_foreground_map_keeps_live_terminals_that_reported_one() {
    let map = foreground_map(&[
        listed("a", true, 10, 10, "zsh"),
        listed("b", true, 11, 90, "codex"),
        listed("dead", false, 12, 12, "zsh"),
        listed("old", true, 13, 0, ""),
    ]);
    assert_eq!(map.len(), 2);
    assert!(map["a"].at_shell());
    let b = &map["b"];
    assert!(!b.at_shell());
    assert_eq!((b.name.as_str(), b.pid, b.shell_pid), ("codex", 90, 11));
    assert_eq!(b.cmd, "codex --x");
}

#[test]
fn the_cache_answers_per_host_and_forgets_a_host() {
    let host = "cache-test-host";
    lock(foreground_cache()).insert(host.into(), foreground_map(&[listed("t", true, 1, 5, "claude")]));
    assert_eq!(foreground(host, "t").unwrap().name, "claude");
    assert!(foreground(host, "other").is_none());
    assert!(foreground("elsewhere", "t").is_none());
    forget_foreground(host);
    assert!(foreground(host, "t").is_none());
}

#[test]
fn hosts_that_look_like_options_or_shell_text_are_refused() {
    assert!(valid_host("devbox"));
    assert!(valid_host("me@dev-box.example.com"));
    assert!(valid_host("10.0.0.7"));
    assert!(!valid_host(""));
    assert!(!valid_host("-oProxyCommand=evil"));
    assert!(!valid_host("a b"));
    assert!(!valid_host("host;rm"));
    assert!(!valid_host("$(x)"));
}

#[test]
fn queued_kills_wait_for_their_own_host_and_do_not_repeat() {
    let mut queue = KillQueue::default();
    queue.push("a", "t1");
    queue.push("a", "t1");
    queue.push("a", "t2");
    queue.push("b", "t3");
    assert_eq!(queue.take("a"), vec!["t1".to_string(), "t2".to_string()]);
    assert!(queue.take("a").is_empty());
    assert_eq!(queue.take("b"), vec!["t3".to_string()]);
}

#[test]
fn a_kill_for_a_host_that_is_not_attached_is_queued() {
    assert!(!kill_terminal("queue-test-host", "tq1"));
    assert_eq!(lock(kill_queue()).take("queue-test-host"), vec!["tq1".to_string()]);
}

#[test]
fn a_timed_out_list_names_the_host() {
    let error = std::io::Error::from(std::io::ErrorKind::TimedOut);
    assert!(list_error("devbox", &error).contains("devbox did not answer"));
}

#[test]
fn the_local_socket_lives_under_run_remote() {
    let run = Path::new("/home/me/.boo/run");
    assert_eq!(socket_for(run, "devbox"), PathBuf::from("/home/me/.boo/run/remote/devbox.sock"));
    assert_eq!(socket_for(run, "me@box:22"), PathBuf::from("/home/me/.boo/run/remote/me_box_22.sock"));
}

#[test]
fn a_long_host_name_falls_back_to_a_short_hashed_socket() {
    let run = Path::new("/home/me/.boo/run");
    let long = "h".repeat(120);
    let path = socket_for(run, &long);
    assert!(path.as_os_str().len() <= MAX_SOCKET_PATH);
    assert_eq!(path, socket_for(run, &long));
    assert_ne!(path, socket_for(run, &"g".repeat(120)));
}

#[test]
fn the_tunnel_command_is_batch_mode_with_a_forward_and_no_mux() {
    let args = ssh_args("me@box", Some((Path::new("/l/box.sock"), "/r/server.sock")), "run it");
    let joined = args.join(" ");
    assert!(joined.contains("-o BatchMode=yes"));
    assert!(joined.contains("-o StrictHostKeyChecking=accept-new"));
    assert!(joined.contains("-o ControlPath=none"));
    assert!(joined.contains("-o ExitOnForwardFailure=yes"));
    assert!(args.windows(2).any(|pair| pair == ["-L", "/l/box.sock:/r/server.sock"]));
    assert_eq!(&args[args.len() - 3..], ["--", "me@box", "run it"]);
}

#[test]
fn the_ensure_command_has_no_forward() {
    let args = ssh_args("box", None, ENSURE);
    assert!(!args.iter().any(|arg| arg == "-L"));
    assert_eq!(args.last().map(String::as_str), Some(ENSURE));
}

#[test]
fn the_socket_line_is_the_last_absolute_path() {
    assert_eq!(parse_socket_line("/home/u/.boo/run/server.sock\n"), Some("/home/u/.boo/run/server.sock".into()));
    assert_eq!(parse_socket_line("motd noise\n/tmp/a.sock\n\n"), Some("/tmp/a.sock".into()));
    assert_eq!(parse_socket_line("relative.sock"), None);
    assert_eq!(parse_socket_line(""), None);
}

#[test]
fn backoff_doubles_up_to_thirty_seconds() {
    let secs: Vec<u64> = (0..8).map(|attempt| backoff(attempt).as_secs()).collect();
    assert_eq!(secs, [1, 2, 4, 8, 16, 30, 30, 30]);
}

#[test]
fn status_names() {
    assert_eq!(Status::Connecting.name(), "connecting");
    assert_eq!(Status::Connected.name(), "connected");
    assert_eq!(Status::Disconnected("x".into()).name(), "disconnected");
    assert_eq!(Status::Missing("x".into()).name(), "missing");
    assert_eq!(Status::Installing("x".into()).name(), "installing");
    assert_eq!(Status::Uninstalling.name(), "uninstalling");
}

#[test]
fn an_unknown_host_has_no_status_and_detach_says_so() {
    assert_eq!(status("never-attached.invalid"), None);
    assert!(!detach("never-attached.invalid"));
    assert!(attach("-bad").is_err());
}

#[test]
fn the_status_json_carries_the_text_of_each_state() {
    let reason = |status: Status| status_json("h", &status)["reason"].clone();
    assert_eq!(reason(Status::Missing(NOT_INSTALLED.into())), json!(NOT_INSTALLED));
    assert_eq!(reason(Status::Installing("Copying".into())), json!("Copying"));
    assert_eq!(reason(Status::Disconnected("refused".into())), json!("refused"));
    assert_eq!(reason(Status::Connected), Value::Null);
}

#[test]
fn a_missing_host_is_offered_an_install_once() {
    let (missing, failed) = ("offer-test-missing", "offer-test-failed");
    for (name, status) in
        [(missing, Status::Missing(NOT_INSTALLED.into())), (failed, Status::Missing("Install failed: x".into()))]
    {
        let entry = Host::new(name);
        entry.set(status);
        lock(hosts()).insert(name.into(), Arc::new(entry));
    }
    let first = take_install_prompts();
    assert!(first.contains(&missing.to_string()));
    // A failed install is shown, not asked about again.
    assert!(!first.contains(&failed.to_string()));
    assert!(!take_install_prompts().contains(&missing.to_string()));
    lock(hosts()).remove(missing);
    lock(hosts()).remove(failed);
}

#[test]
fn uname_maps_to_the_release_targets() {
    use install::target_for_uname;
    assert_eq!(target_for_uname("Linux x86_64"), Some("x86_64-unknown-linux-musl"));
    assert_eq!(target_for_uname("Linux aarch64\n"), Some("aarch64-unknown-linux-musl"));
    assert_eq!(target_for_uname("Darwin arm64"), Some("aarch64-apple-darwin"));
    assert_eq!(target_for_uname("Darwin x86_64"), Some("x86_64-apple-darwin"));
    assert_eq!(target_for_uname("FreeBSD amd64"), None);
    assert_eq!(target_for_uname("Linux"), None);
    assert_eq!(install::asset_name("0.4.0", "x86_64-unknown-linux-musl"), "boo-server-0.4.0-x86_64-unknown-linux-musl");
}

#[test]
fn an_output_detail_prefers_stderr() {
    use std::os::unix::process::ExitStatusExt;
    let output = |out: &str, err: &str| Output { status: ExitStatus::from_raw(256), out: out.into(), err: err.into() };
    assert_eq!(output("out\n", "first\nlast\n\n").detail(), "last");
    assert_eq!(output("only out\n", "").detail(), "only out");
    assert_eq!(output("", "").detail(), "no details");
}
