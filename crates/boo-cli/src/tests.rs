//! Port of `Tests/BooTests/BooCLITests.swift`.

use super::*;
use serde_json::json;

const PANE: &str = "11111111-1111-1111-1111-111111111111";

fn env() -> HashMap<String, String> {
    [("BOO_PANE_ID", PANE), ("BOO_TOKEN", "tok")].into_iter().map(|(k, v)| (k.into(), v.into())).collect()
}

fn obj(value: Value) -> Message {
    value.as_object().cloned().expect("object")
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn run_with(list: &[&str], env: HashMap<String, String>, reply: Value) -> (Output, Vec<Message>) {
    let mut sent = Vec::new();
    let reply = obj(reply);
    let output = super::run(
        &args(list),
        &env,
        "/work/repo",
        &mut |message| {
            if message.str("cmd") == Some("whoami") {
                return Ok(obj(json!({"ok": false})));
            }
            sent.push(message.clone());
            Ok(reply.clone())
        },
        &mut |_| {},
    );
    (output, sent)
}

fn run(list: &[&str]) -> (Output, Vec<Message>) {
    run_with(list, env(), json!({"ok": true}))
}

fn run_reply(list: &[&str], reply: Value) -> (Output, Vec<Message>) {
    run_with(list, env(), reply)
}

fn first(sent: &[Message]) -> Message {
    sent.first().cloned().unwrap_or_default()
}

#[test]
fn run_starts_helper_with_options() {
    let (output, sent) = run_reply(
        &["run", "--agent", "codex", "--name", "lint", "fix", "the", "lint"],
        json!({"ok": true, "handle": "t4"}),
    );
    assert_eq!(output.status, 0);
    assert_eq!(output.text, "started t4 next to this tab; it reports back here when done");
    let message = first(&sent);
    assert_eq!(message.str("cmd"), Some("new_agent_task"));
    assert_eq!(message.str("cwd"), Some("/work/repo"));
    assert_eq!(message.str("agent"), Some("codex"));
    assert_eq!(message.str("name"), Some("lint"));
    assert_eq!(message.str("prompt"), Some("fix the lint"));
    assert_eq!(message.str("token"), Some("tok"));
    assert_eq!(message.str("pane_id"), Some(PANE));
    assert!(message.get("repo").is_none());
    assert_eq!(run(&["run", "--base", "main", "x"]).0.status, 2);
}

#[test]
fn run_here_is_still_accepted() {
    let (output, sent) = run_reply(&["run", "--here", "--", "--not-a-flag"], json!({"ok": true, "handle": "t5"}));
    assert_eq!(output.text, "started t5 next to this tab; it reports back here when done");
    assert_eq!(first(&sent).str("cwd"), Some("/work/repo"));
    assert_eq!(first(&sent).str("prompt"), Some("--not-a-flag"));
}

#[test]
fn usage_errors() {
    assert_eq!(run(&[]).0.status, 2);
    assert_eq!(run(&["run"]).0.status, 2);
    assert_eq!(run(&["run", "--agent"]).0.status, 2);
    assert_eq!(run(&["run", "--bogus", "x"]).0.status, 2);
    assert_eq!(run(&["send", "t3"]).0.status, 2);
    assert_eq!(run(&["status", "sleeping"]).0.status, 2);
    assert_eq!(run(&["frobnicate"]).0.status, 2);
    assert_eq!(run(&["help"]).0.status, 0);
    assert!(run(&[]).1.is_empty(), "usage errors send nothing");
}

#[test]
fn tmux_mode_reads_and_sets() {
    let (current, asked) = run_reply(&["tmux", "mode"], json!({"ok": true, "mode": "ask"}));
    assert_eq!(current, Output::new("ask", 0));
    assert_eq!(first(&asked).str("cmd"), Some("tmux_mode"));
    assert!(first(&asked).get("mode").is_none());

    let (set, sent) = run_reply(&["tmux", "mode", "always"], json!({"ok": true, "mode": "always"}));
    assert_eq!(set.text, "always");
    assert_eq!(first(&sent).str("mode"), Some("always"));

    assert_eq!(run(&["tmux", "mode", "sometimes"]).0.status, 2);
    assert_eq!(run(&["tmux"]).0.status, 2);
}

#[test]
fn send_reports_queued_and_refusals() {
    let (queued, sent) =
        run_reply(&["send", "t3", "also", "lint"], json!({"ok": true, "status": "queued", "to": "t3 docs"}));
    assert_eq!(queued.text, "queued for t3 docs (delivered when it finishes its turn)");
    assert_eq!(first(&sent).str("cmd"), Some("agent_send"));
    assert_eq!(first(&sent).str("to"), Some("t3"));
    assert_eq!(first(&sent).str("text"), Some("also lint"));

    let (refused, _) = run_reply(&["send", "t9", "x"], json!({"ok": false, "error": "no agent t9"}));
    assert_eq!(refused, Output::new("boo: no agent t9", 1));
}

#[test]
fn status_maps_to_agent_events() {
    let mut with_agent = env();
    with_agent.insert("BOO_AGENT".into(), "ci".into());
    let (output, sent) = run_with(&["status", "done", "All", "green"], with_agent, json!({"ok": true}));
    assert_eq!(output.status, 0);
    assert_eq!(first(&sent).str("cmd"), Some("agent_event"));
    assert_eq!(first(&sent).str("event"), Some("done"));
    assert_eq!(first(&sent).str("agent"), Some("ci"));
    assert_eq!(first(&sent).str("reply"), Some("All green"));

    let (_, sent) = run(&["status", "blocked", "need", "a", "key"]);
    assert_eq!(first(&sent).str("event"), Some("needs-input"));
    assert_eq!(first(&sent).str("agent"), Some("script"));
    assert_eq!(first(&sent).str("message"), Some("need a key"));

    let (output, _) = run_with(&["status", "working"], HashMap::new(), json!({"ok": true}));
    assert_eq!(output.status, 1, "needs a Boo terminal");
}

#[test]
fn inbox_prints_envelope() {
    let (output, _) =
        run_reply(&["inbox"], json!({"ok": true, "messages": [{"from": "t2 docs", "state": "done", "text": "ok"}]}));
    assert_eq!(output.text, "<boo from=\"t2 docs\" state=\"done\">\nok\n</boo>");
}

#[test]
fn agents_table_rows() {
    let table = agents_table(
        &obj(json!({"items": [
            {"handle": "t2", "state": "working", "name": "docs", "parent": "t1", "queued": 2},
            {"handle": "t1", "state": "done", "name": "main"}
        ]})),
        None,
    );
    assert_eq!(table, "t1   done         main\nt2   working      docs  (from t1)  [2 queued]");
    assert_eq!(agents_table(&obj(json!({"items": []})), None), "no agents");
    assert_eq!(
        agents_table(
            &obj(json!({"items": [{"handle": "t2", "state": "done", "name": "poem", "tab_id": "A"}]})),
            Some("A")
        ),
        "t2   done         poem  (you)"
    );
    assert_eq!(
        agents_table(
            &obj(
                json!({"items": [{"handle": "t1", "state": "working", "name": "", "agent": "claude", "cwd": "/w/boo"}]})
            ),
            None
        ),
        "t1   working      claude in boo"
    );
}

fn wait_output(states: &[Option<&str>], timeout: Option<f64>) -> (Output, usize) {
    let mut polls = 0usize;
    let output = wait(
        "t4",
        None,
        timeout,
        &mut || {
            let state = states[polls.min(states.len() - 1)];
            polls += 1;
            Ok(match state {
                None => obj(json!({"ok": true, "items": []})),
                Some(state) => obj(json!({"ok": true, "items": [
                    {"handle": "t4", "state": state, "reply": "Tests pass.", "message": "Which DB?"}
                ]})),
            })
        },
        &mut |_| {},
        WaitTiming::default(),
    )
    .unwrap();
    (output, polls)
}

#[test]
fn wait_returns_the_answer_after_the_turn() {
    let (output, polls) = wait_output(&[None, Some("working"), Some("working"), Some("done")], None);
    assert_eq!(output, Output::new("Tests pass.", 0));
    assert_eq!(polls, 4);
}

#[test]
fn wait_ignores_the_previous_turn_until_it_settles() {
    let done = Some("done");
    let (output, polls) = wait_output(&[done, done, done, done, done], None);
    assert_eq!(output.status, 0);
    assert_eq!(polls, 4, "an idle agent counts after 3 seconds");
    assert_eq!(wait_output(&[done, Some("working"), done], None).1, 3, "a new turn ends the wait right away");
}

/// A message still queued for the agent starts its next turn: the reply
/// on hand answers the previous one.
#[test]
fn wait_skips_the_reply_while_a_message_is_queued() {
    let rows = [
        json!({"handle": "t4", "state": "done", "reply": "Old.", "queued": 1}),
        json!({"handle": "t4", "state": "done", "reply": "Old.", "queued": 1}),
        json!({"handle": "t4", "state": "working", "reply": "Old.", "queued": 0}),
        json!({"handle": "t4", "state": "done", "reply": "New.", "queued": 0}),
    ];
    let mut polls = 0usize;
    let output = wait(
        "T4",
        None,
        None,
        &mut || {
            let row = rows[polls.min(rows.len() - 1)].clone();
            polls += 1;
            Ok(obj(json!({"ok": true, "items": [row]})))
        },
        &mut |_| {},
        WaitTiming::default(),
    )
    .unwrap();
    assert_eq!(output, Output::new("New.", 0));
    assert_eq!(polls, 4);
}

/// SessionStart lists a new helper as idle before it reads its prompt:
/// that is no answer yet.
#[test]
fn wait_gives_a_new_helper_time_to_start() {
    fn row(state: &str, fresh: bool) -> Message {
        obj(json!({"ok": true, "items": [{"handle": "t4", "state": state, "fresh": fresh, "reply": "Tests pass."}]}))
    }
    let mut polls = 0;
    let output = wait(
        "t4",
        None,
        None,
        &mut || {
            polls += 1;
            Ok(if polls <= 10 {
                row("done", true)
            } else if polls == 11 {
                row("working", false)
            } else {
                row("done", false)
            })
        },
        &mut |_| {},
        WaitTiming::default(),
    )
    .unwrap();
    assert_eq!(output, Output::new("Tests pass.", 0));
    polls = 0;
    let idle = wait(
        "t4",
        None,
        None,
        &mut || {
            polls += 1;
            Ok(row("done", true))
        },
        &mut |_| {},
        WaitTiming::default(),
    )
    .unwrap();
    assert_eq!(idle, Output::new("t4 idles at its prompt", 0));
    assert_eq!(polls, 61, "a helper that never starts gives up after a minute");
}

#[test]
fn wait_reports_questions_exit_and_timeout() {
    assert_eq!(wait_output(&[Some("working"), Some("needs-input")], None).0, Output::new("t4 asks: Which DB?", 3));
    assert_eq!(wait_output(&[Some("working"), None], None).0, Output::new("t4 exited", 1));
    assert_eq!(wait_output(&[Some("working")], Some(5.0)).0.status, 124);
    assert_eq!(wait_output(&[None], None).0.status, 1, "unknown agent gives up");
}

/// Without --timeout the wait ends before an agent's shell tool kills it,
/// and says how to go on; --timeout 0 waits for good.
#[test]
fn wait_times_out_by_default_and_zero_waits_forever() {
    fn wait_cli(extra: &[&str], max_polls: usize) -> (Output, usize) {
        let mut polls = 0usize;
        let mut list = vec!["wait", "t4"];
        list.extend_from_slice(extra);
        let output = super::run(
            &args(&list),
            &env(),
            "/work/repo",
            &mut |message| {
                if message.str("cmd") != Some("agent_inbox") {
                    return Ok(obj(json!({"ok": true})));
                }
                polls += 1;
                let state = if polls > max_polls { "done" } else { "working" };
                Ok(obj(json!({"ok": true, "items": [{"handle": "t4", "state": state, "message": "running tests"}]})))
            },
            &mut |_| {},
        );
        (output, polls)
    }
    let (bounded, polls) = wait_cli(&[], usize::MAX);
    assert_eq!(bounded, Output::new("t4 still working after 9m (running tests); run boo wait t4 again", 124));
    assert_eq!(polls, DEFAULT_WAIT_TIMEOUT as usize + 1);
    assert_eq!(wait_cli(&["--timeout", "0"], 2000).0.status, 0, "0 has no limit");
    assert!(wait_cli(&["--timeout", "90"], usize::MAX).0.text.starts_with("t4 still working after 1m"));
}

/// `parent` is not a handle: the caller's own row names it.
#[test]
fn wait_for_parent_follows_the_callers_row() {
    let me = "22222222-2222-2222-2222-222222222222";
    let rows = [
        json!({"handle": "t2", "tab_id": me, "state": "working", "parent": "t1"}),
        json!({"handle": "t1", "tab_id": "p", "state": "done", "reply": "merged"}),
    ];
    let mut polls = 0;
    let output = wait(
        "parent",
        Some(me),
        None,
        &mut || {
            polls += 1;
            let mut parent = rows[1].clone();
            if polls == 1 {
                parent["state"] = json!("working");
            }
            Ok(obj(json!({"ok": true, "items": [rows[0].clone(), parent]})))
        },
        &mut |_| {},
        WaitTiming::default(),
    )
    .unwrap();
    assert_eq!(output, Output::new("merged", 0));
    let orphan = wait(
        "parent",
        Some("nobody"),
        None,
        &mut || Ok(obj(json!({"ok": true, "items": rows.clone()}))),
        &mut |_| {},
        WaitTiming::default(),
    )
    .unwrap();
    assert_eq!(orphan.status, 1);
}

#[test]
fn options_go_anywhere() {
    let (_, sent) = run_reply(&["read", "--lines", "5", "t3"], json!({"ok": true, "text": ""}));
    assert_eq!(first(&sent).str("tab_id"), Some("t3"));
    assert_eq!(first(&sent).int("lines"), Some(5));
    assert_eq!(run(&["read", "t3", "--lines"]).0.status, 2);
    assert_eq!(
        first(&run_reply(&["read", "t3", "--lines=7"], json!({"ok": true, "text": ""})).1).int("lines"),
        Some(7)
    );
    assert_eq!(run(&["wait", "t3", "--timeout", "soon"]).0.status, 2);
}

#[test]
fn read_targets_the_other_tab_not_this_pane() {
    let (output, sent) = run_reply(&["read", "t3", "--lines", "20"], json!({"ok": true, "text": "ready"}));
    assert_eq!(output.text, "ready");
    assert_eq!(first(&sent).str("cmd"), Some("get_screen"));
    assert_eq!(first(&sent).str("tab_id"), Some("t3"));
    assert_eq!(first(&sent).int("lines"), Some(20));
    assert!(first(&sent).get("pane_id").is_none(), "this pane would route the read to the caller");
    assert_eq!(first(&sent).str("token"), Some("tok"));
    assert_eq!(run(&["read"]).0.status, 2);
}

#[test]
fn close_targets_the_helper() {
    let (closed, close_sent) = run_reply(&["close", "t5"], json!({"ok": true, "closed": "t5 docs"}));
    assert_eq!(closed.text, "closed t5 docs");
    assert_eq!(first(&close_sent).str("cmd"), Some("agent_close"));
    assert_eq!(first(&close_sent).str("tab_id"), Some("t5"));
    assert_eq!(run(&["close"]).0.status, 2);
    assert_eq!(run(&["merge", "t5"]).0.status, 2);
}

#[test]
fn wait_tells_boo_the_answer_was_collected() {
    let (output, sent) =
        run_reply(&["wait", "t4"], json!({"ok": true, "items": [{"handle": "t4", "state": "done", "reply": "hi"}]}));
    assert_eq!(output.text, "hi");
    assert_eq!(sent.last().unwrap().str("cmd"), Some("agent_collected"));
    assert_eq!(sent.last().unwrap().str("tab_id"), Some("t4"));
}

#[test]
fn browser_commands() {
    let (output, sent) = run_reply(
        &["browser", "open", "localhost:3000", "--show"],
        json!({"ok": true, "tab_id": "ABCDEF12-0000-0000-0000-000000000000", "url": "http://localhost:3000/", "title": "App"}),
    );
    assert_eq!(output.text, "abcdef12  App  http://localhost:3000/");
    assert_eq!(first(&sent).str("cmd"), Some("browser_open"));
    assert_eq!(first(&sent).str("url"), Some("localhost:3000"));
    assert_eq!(first(&sent).bool("show"), Some(true));
    assert_eq!(first(&sent).str("token"), Some("tok"));

    let (_, sent) = run(&["browser", "back", "--tab", "abc"]);
    assert_eq!(first(&sent).str("cmd"), Some("browser_navigate"));
    assert_eq!(first(&sent).str("action"), Some("back"));
    assert_eq!(first(&sent).str("tab_id"), Some("abc"));

    let (output, sent) =
        run_reply(&["browser", "read", "main", "--max", "50"], json!({"ok": true, "text": "hi", "truncated": true}));
    assert_eq!(output.text, "hi\n[truncated]");
    assert_eq!(first(&sent).str("selector"), Some("main"));
    assert_eq!(first(&sent).int("max_chars"), Some(50));

    let (output, sent) = run_reply(&["browser", "shot", "out.png"], json!({"ok": true, "path": "/work/repo/out.png"}));
    // The CLI joins the shot to its folder with the platform separator.
    let shot = std::path::Path::new("/work/repo").join("out.png");
    assert_eq!(first(&sent).str("path"), shot.to_str());
    assert_eq!(output.text, "/work/repo/out.png");

    let (_, sent) = run(&["browser", "type", "--selector", "#q", "--submit", "hello", "world"]);
    assert_eq!(first(&sent).str("text"), Some("hello world"));
    assert_eq!(first(&sent).str("selector"), Some("#q"));
    assert_eq!(first(&sent).bool("submit"), Some(true));

    let (output, _) = run_reply(
        &["browser", "console"],
        json!({"ok": true, "entries": [{"level": "error", "text": "boom"}, {"level": "log", "text": "hi"}]}),
    );
    assert_eq!(output.text, "[error] boom\n[log] hi");

    let (output, _) =
        run_reply(&["browser", "eval", "1+1"], json!({"ok": true, "status": "pending", "approval_id": "x"}));
    assert_eq!(output.text, BROWSER_PENDING);

    let (output, sent) = run_reply(
        &["browser", "viewport", "mobile", "--mobile"],
        json!({"ok": true, "tab_id": "ABCDEF12-0000-0000-0000-000000000000", "url": "http://x/", "title": "",
               "viewport": {"width": 390, "height": 844, "mobile": true, "label": "390×844 mobile"}}),
    );
    assert_eq!(first(&sent).str("cmd"), Some("browser_viewport"));
    assert_eq!(first(&sent).str("viewport"), Some("mobile"));
    assert_eq!(first(&sent).bool("mobile"), Some(true));
    assert_eq!(output.text, "abcdef12  http://x/  [390×844 mobile]");

    let (_, sent) = run(&["browser", "open", "x.dev", "--viewport", "800x600"]);
    assert_eq!(first(&sent).str("viewport"), Some("800x600"));
    let (_, sent) = run_reply(&["browser", "shot", "--full"], json!({"ok": true, "path": "/p.png"}));
    assert_eq!(first(&sent).bool("full_page"), Some(true));
    assert!(first(&sent).get("path").is_none());
}

#[test]
fn browser_usage_errors() {
    assert_eq!(run(&["browser"]).0.status, 2);
    assert_eq!(run(&["browser", "open"]).0.status, 2);
    assert_eq!(run(&["browser", "click"]).0.status, 2);
    assert_eq!(run(&["browser", "read", "--max", "x"]).0.status, 2);
    assert_eq!(run(&["browser", "fly"]).0.status, 2);
    assert!(run(&["browser", "eval"]).1.is_empty());
}

mod recipe_cmd {
    use super::*;
    use crate::recipes::{self, Sources};
    use std::path::PathBuf;

    const SAMPLE: &str = r#"{"folder":"~/dev","name":"web","layout":{"split":"right","ratio":0.5,
        "a":{"tabs":[{"command":"pnpm dev"}]},"b":{"tabs":[{}]}}}"#;

    fn home() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-cli-recipe-{}", boo_core::Id::new()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn home_env(home: &Path) -> HashMap<String, String> {
        [("HOME".to_string(), home.to_string_lossy().into_owned())].into_iter().collect()
    }

    fn call(list: &[&str], env: &HashMap<String, String>, remote: Option<&str>) -> (Output, Vec<String>) {
        let mut fetched = Vec::new();
        let mut fetch = |url: &str| {
            fetched.push(url.to_string());
            remote.map(str::to_string).ok_or_else(|| "download failed".to_string())
        };
        let mut stdin = || SAMPLE.to_string();
        let output = recipes::command(&args(list), env, &mut Sources { fetch: &mut fetch, stdin: &mut stdin });
        (output, fetched)
    }

    #[test]
    fn dispatches_without_a_socket() {
        let home = home();
        let (output, sent) = run_with(&["recipe", "path"], home_env(&home), json!({"ok": true}));
        assert_eq!(output.status, 0);
        assert!(sent.is_empty());
        assert!(std::path::Path::new(&output.text).ends_with(".boo/recipes"), "{}", output.text);
    }

    #[test]
    fn import_file_then_list_and_export() {
        let home = home();
        let env = home_env(&home);
        let file = home.join("web.json");
        std::fs::write(&file, SAMPLE).unwrap();
        let (output, _) = call(&["import", file.to_str().unwrap()], &env, None);
        assert_eq!(output.status, 0, "{}", output.text);
        assert!(output.text.contains("imported \"web\""));
        assert_eq!(call(&["list"], &env, None).0.text, "web");

        let (again, _) = call(&["import", file.to_str().unwrap()], &env, None);
        assert_eq!(again.status, 1);
        assert!(again.text.contains("--force"));
        assert_eq!(call(&["import", file.to_str().unwrap(), "--force"], &env, None).0.status, 0);
        assert_eq!(call(&["import", file.to_str().unwrap(), "--name", "web2"], &env, None).0.status, 0);

        let out = home.join("out.json");
        let (exported, _) = call(&["export", "WEB", out.to_str().unwrap()], &env, None);
        assert_eq!(exported.status, 0, "{}", exported.text);
        assert!(boo_core::recipe::Recipe::parse(&std::fs::read_to_string(&out).unwrap()).is_ok());
        assert_eq!(call(&["export", "web", out.to_str().unwrap()], &env, None).0.status, 1);
        let (printed, _) = call(&["export", "web"], &env, None);
        assert!(printed.text.starts_with('{'));
        assert_eq!(call(&["export", "nope"], &env, None).0.status, 1);
    }

    #[test]
    fn import_rejects_invalid_json() {
        let home = home();
        let env = home_env(&home);
        let file = home.join("bad.json");
        std::fs::write(&file, "[1]").unwrap();
        let (output, _) = call(&["import", file.to_str().unwrap()], &env, None);
        assert_eq!(output.status, 1);
        assert!(output.text.contains("not a valid recipe"));
        assert!(call(&["list"], &env, None).0.text.starts_with("no recipes"));
    }

    #[test]
    fn import_url_normalizes_and_names_from_the_file() {
        let home = home();
        let env = home_env(&home);
        let (output, fetched) =
            call(&["import", "boo://recipe?url=https%3A%2F%2Fgist.github.com%2Fme%2Fabc123"], &env, Some(SAMPLE));
        assert_eq!(output.status, 0, "{}", output.text);
        assert_eq!(fetched, ["https://gist.githubusercontent.com/me/abc123/raw"]);
        assert_eq!(call(&["list"], &env, None).0.text, "web");
        assert_eq!(call(&["import", "https://example.com/r.json"], &env, None).0.status, 1);
        assert_eq!(call(&["import", "-", "--name", "piped"], &env, None).0.status, 0);
    }

    #[test]
    fn url_forms() {
        assert_eq!(
            recipes::normalize_url("https://github.com/o/r/blob/main/a/web.json"),
            "https://raw.githubusercontent.com/o/r/main/a/web.json"
        );
        assert_eq!(recipes::normalize_url("https://example.com/web.json"), "https://example.com/web.json");
        assert!(recipes::is_url("HTTPS://x") && !recipes::is_url("./web.json"));
    }

    #[test]
    fn bad_arguments_print_usage() {
        let env = home_env(&home());
        assert_eq!(call(&[], &env, None).0.status, 2);
        assert_eq!(call(&["import"], &env, None).0.status, 2);
        assert_eq!(call(&["export"], &env, None).0.status, 2);
        assert_eq!(call(&["import", "x", "--name"], &env, None).0.status, 2);
        assert_eq!(call(&["frob"], &env, None).0.status, 2);
    }
}

/// Runs `boo <list>` with a `whoami` reply; returns the output and every request.
fn run_whoami(list: &[&str], env: HashMap<String, String>, whoami: Result<Value, Failure>) -> (Output, Vec<Message>) {
    let mut sent = Vec::new();
    let output = super::run(
        &args(list),
        &env,
        "/work/repo",
        &mut |message| {
            sent.push(message.clone());
            if message.str("cmd") == Some("whoami") {
                return whoami.clone().map(obj);
            }
            Ok(obj(json!({"ok": true})))
        },
        &mut |_| {},
    );
    (output, sent)
}

#[test]
fn status_uses_the_tab_boo_resolves_from_the_token() {
    let mut stale = env();
    stale.insert("BOO_TAB_ID".into(), "stale-tab".into());
    let reply = json!({"ok": true, "tab_id": "fresh-tab", "pane_id": "fresh-pane"});
    let (output, sent) = run_whoami(&["status", "working"], stale, Ok(reply));
    assert_eq!(output.status, 0);
    assert_eq!(sent.len(), 2, "one whoami, then the event");
    assert_eq!(sent[0].str("cmd"), Some("whoami"));
    assert_eq!(sent[0].str("token"), Some("tok"));
    assert_eq!(sent[1].str("tab_id"), Some("fresh-tab"));
    assert_eq!(sent[1].str("pane_id"), Some("fresh-pane"));
}

#[test]
fn failed_whoami_keeps_the_env_ids() {
    let mut stale = env();
    stale.insert("BOO_TAB_ID".into(), "env-tab".into());
    for whoami in [Err(Failure("socket closed".into())), Ok(json!({"ok": false, "error": "unknown command"}))] {
        let (output, sent) = run_whoami(&["status", "working"], stale.clone(), whoami);
        assert_eq!(output.status, 0);
        assert_eq!(sent[1].str("tab_id"), Some("env-tab"));
        assert_eq!(sent[1].str("pane_id"), Some(PANE));
    }
}

#[test]
fn whoami_is_skipped_without_token_or_for_other_commands() {
    let mut no_token = env();
    no_token.remove("BOO_TOKEN");
    let (_, sent) = run_whoami(&["status", "working"], no_token, Ok(json!({"ok": true})));
    assert!(sent.iter().all(|m| m.str("cmd") != Some("whoami")));
    let (_, sent) = run_whoami(&["inbox"], env(), Ok(json!({"ok": true})));
    assert!(sent.iter().all(|m| m.str("cmd") != Some("whoami")));
}

#[test]
fn shortcuts_prints_a_table_of_bound_commands() {
    let reply = json!({"ok": true, "shortcuts": [
        {"id": "app.new_tab", "title": "New Tab", "menu": "File", "shortcut": "Primary+T", "label": "\u{2318}T"},
        {"id": "app.unbound", "title": "Unbound", "menu": "File", "shortcut": "", "label": ""},
        {"id": "app.find", "title": "Find", "menu": "Edit", "shortcut": "Primary+F", "label": "\u{2318}F"},
    ]});
    let (output, sent) = run_reply(&["shortcuts"], reply.clone());
    assert_eq!(first(&sent).str("cmd"), Some("list_shortcuts"));
    assert_eq!(output.status, 0);
    let lines: Vec<&str> = output.text.lines().collect();
    assert_eq!(lines.len(), 2, "unbound commands are left out");
    assert!(lines[0].starts_with("File") && lines[0].contains("New Tab") && lines[0].ends_with("\u{2318}T"));
    assert!(lines[1].starts_with("Edit") && lines[1].ends_with("\u{2318}F"));
}

#[test]
fn shortcuts_of_headless_boo_say_so() {
    let (output, _) = run_reply(&["shortcuts"], json!({"ok": true, "shortcuts": [], "headless": true}));
    assert_eq!(output.status, 0);
    assert_eq!(output.text, "No keyboard shortcuts (headless Boo).");
    let (output, _) = run_reply(&["shortcuts", "--json"], json!({"ok": true, "shortcuts": [], "headless": true}));
    assert_eq!(output.text, "[]");
}

#[test]
fn shortcuts_json_lists_every_command() {
    let reply = json!({"ok": true, "shortcuts": [
        {"id": "a", "title": "A", "menu": "File", "shortcut": "", "label": ""},
        {"id": "b", "title": "B", "menu": "Edit", "shortcut": "Primary+F", "label": "\u{2318}F"},
    ]});
    let (output, _) = run_reply(&["shortcuts", "--json"], reply);
    let parsed: Value = serde_json::from_str(&output.text).expect("json");
    assert_eq!(parsed.as_array().map(Vec::len), Some(2));
    assert_eq!(parsed[1]["id"], "b");
}

#[test]
fn shortcuts_rejects_unknown_options_and_reports_refusals() {
    let (output, sent) = run(&["shortcuts", "--xml"]);
    assert_eq!(output.status, 2);
    assert!(sent.is_empty());
    let (output, _) =
        run_reply(&["shortcuts"], json!({"ok": false, "error": "unknown control command: list_shortcuts"}));
    assert_eq!(output.status, 1);
    assert!(output.text.contains("unknown control command"));
}

#[test]
fn panel_opens_an_island_beside_the_pane() {
    let (output, sent) =
        run_reply(&["panel", "git", "--direction", "down"], json!({"ok": true, "pane_id": "p2", "created": true}));
    assert_eq!(output, Output::new("opened git in pane p2", 0));
    let message = first(&sent);
    assert_eq!(message.str("cmd"), Some("open_panel"));
    assert_eq!(message.str("panel"), Some("git"));
    assert_eq!(message.str("direction"), Some("down"));
    assert_eq!(message.bool("focus"), Some(false));
    assert_eq!(message.str("pane_id"), Some(PANE));

    let (again, _) = run_reply(&["panel", "git", "--focus"], json!({"ok": true, "pane_id": "p2", "created": false}));
    assert_eq!(again.text, "focused git in pane p2");
    assert_eq!(run(&["panel"]).0.status, 2);
    assert_eq!(run(&["panel", "git", "--bogus"]).0.status, 2);
}

#[test]
fn layout_saves_and_forgets_per_scope() {
    let (saved, sent) = run_reply(&["layout", "save"], json!({"ok": true, "path": "/h/.boo/layouts/~-app.json"}));
    assert_eq!(saved, Output::new("saved /h/.boo/layouts/~-app.json", 0));
    assert_eq!(first(&sent).str("cmd"), Some("save_layout"));
    assert_eq!(first(&sent).bool("global"), Some(false));
    assert_eq!(first(&sent).str("pane_id"), Some(PANE));

    let (forgot, sent) = run_reply(&["layout", "forget", "--global"], json!({"ok": true, "forgot": true}));
    assert_eq!(forgot.text, "forgot the layout");
    assert_eq!(first(&sent).str("cmd"), Some("forget_layout"));
    assert_eq!(first(&sent).bool("global"), Some(true));
    assert_eq!(run_reply(&["layout", "forget"], json!({"ok": true, "forgot": false})).0.text, "no saved layout");
    assert_eq!(run(&["layout"]).0.status, 2);
    assert_eq!(run(&["layout", "load"]).0.status, 2);
}

/// Runs `boo <list>` against replies per command; a command's list is
/// answered in order and its last reply repeats.
fn run_scripted(list: &[&str], replies: &[(&str, Vec<Value>)]) -> (Output, Vec<String>) {
    let mut sent = Vec::new();
    let mut served: HashMap<String, usize> = HashMap::new();
    let output = super::run(
        &args(list),
        &env(),
        "/work/repo",
        &mut |message| {
            let cmd = message.str("cmd").unwrap_or_default().to_string();
            sent.push(cmd.clone());
            let list = &replies.iter().find(|(name, _)| *name == cmd).expect("scripted").1;
            let index = served.entry(cmd).or_default();
            let reply = list[(*index).min(list.len() - 1)].clone();
            *index += 1;
            Ok(obj(reply))
        },
        &mut |_| {},
    );
    (output, sent)
}

#[test]
fn remote_install_waits_until_the_host_connects() {
    let (output, sent) = run_scripted(
        &["remote", "install", "web"],
        &[
            ("remote_install", vec![json!({"ok": true})]),
            (
                "remote_status",
                vec![
                    json!({"ok": true, "host": "web", "status": "missing", "reason": "boo-server is not installed on the host"}),
                    json!({"ok": true, "host": "web", "status": "installing", "reason": "Copying"}),
                    json!({"ok": true, "host": "web", "status": "connected"}),
                ],
            ),
        ],
    );
    assert_eq!((output.status, output.text.as_str()), (0, "installed boo-server on web; connected"));
    assert_eq!(sent, ["remote_install", "remote_status", "remote_status", "remote_status"]);
}

#[test]
fn remote_install_reports_a_failed_install() {
    let (output, _) = run_scripted(
        &["remote", "install", "web"],
        &[
            ("remote_install", vec![json!({"ok": true})]),
            (
                "remote_status",
                vec![
                    json!({"ok": true, "host": "web", "status": "installing", "reason": "Checking the host"}),
                    json!({"ok": true, "host": "web", "status": "missing", "reason": "Install failed: no network"}),
                ],
            ),
        ],
    );
    assert_eq!((output.status, output.text.as_str()), (1, "boo: web: Install failed: no network"));
}

#[test]
fn remote_uninstall_prints_what_the_host_said() {
    let (output, sent) = run_scripted(
        &["remote", "uninstall", "web"],
        &[
            ("remote_uninstall", vec![json!({"ok": true})]),
            (
                "remote_uninstalled",
                vec![
                    json!({"ok": true, "state": "running", "message": ""}),
                    json!({"ok": true, "state": "done", "message": "Removed /home/u/.local/bin/boo-server"}),
                ],
            ),
        ],
    );
    assert_eq!((output.status, output.text.as_str()), (0, "Removed /home/u/.local/bin/boo-server"));
    assert_eq!(sent, ["remote_uninstall", "remote_uninstalled", "remote_uninstalled"]);
}

#[test]
fn remote_status_lists_hosts_and_checks_its_arguments() {
    let (output, _) = run_scripted(
        &["remote", "status"],
        &[(
            "remote_status",
            vec![json!({"ok": true, "hosts": [
                {"host": "a", "status": "connected", "reason": null},
                {"host": "b", "status": "missing", "reason": "boo-server is not installed on the host"},
            ]})],
        )],
    );
    assert_eq!(output.text, "a: connected\nb: missing (boo-server is not installed on the host)");
    assert_eq!(run(&["remote", "install"]).0.status, 2);
    assert_eq!(run(&["remote", "uninstall", "-oProxyCommand=x"]).0.status, 2);
}

/// `boo help wait` prints only wait's lines, so an agent reads a few lines
/// instead of the whole usage.
#[test]
fn help_for_one_command() {
    let wait = run(&["help", "wait"]).0;
    assert_eq!(wait.status, 0);
    assert!(wait.text.contains("wait <agent> [--timeout S]"));
    assert!(wait.text.contains("0 waits forever"), "continuation lines belong to it");
    assert!(!wait.text.contains("read <agent>"));

    let run_help = run(&["help", "run"]).0.text;
    assert!(run_help.contains("--agent") && run_help.contains("--profile"));
    assert!(!run_help.contains("send <to>"));

    assert_eq!(run(&["help", "recipe"]).0.text.matches("\n  recipe ").count(), 3);
    assert!(run(&["help", "browser"]).0.text.starts_with("usage: boo browser"));
    assert_eq!(run(&["help", "frobnicate"]).0.status, 2);
}

#[test]
fn card_add_sends_its_options() {
    let (output, sent) = run_reply(
        &["card", "add", "--owner", "t4", "--after", "1,2", "--accept", "write", "the", "docs"],
        json!({"ok": true, "id": 3}),
    );
    assert_eq!(output.text, "#3");
    let message = first(&sent);
    assert_eq!(message.str("cmd"), Some("card"));
    assert_eq!(message.str("op"), Some("add"));
    assert_eq!(message.str("title"), Some("write the docs"));
    assert_eq!(message.str("owner"), Some("t4"));
    assert_eq!(message.str("after"), Some("1,2"));
    assert_eq!(message.bool("accept"), Some(true));
    assert_eq!(message.str("pane_id"), Some(PANE));
    assert_eq!(run(&["card", "add"]).0.status, 2);
    assert_eq!(run(&["card", "add", "x", "--owner"]).0.status, 2);
}

#[test]
fn card_list_prints_a_table() {
    let board = json!({"ok": true, "board": {"complete": false, "cards": [
        {"id": 1, "state": "done", "title": "api", "owner": "t4", "after": [], "ready": true, "member_handle": "t4"},
        {"id": 2, "state": "todo", "title": "docs", "after": [1, 3], "ready": false},
    ]}});
    let (output, sent) = run_reply(&["card", "list"], board.clone());
    assert_eq!(first(&sent).str("op"), Some("list"));
    let lines: Vec<&str> = output.text.lines().collect();
    assert_eq!(lines[0], "#   STATE  OWNER  TITLE  AFTER  MEMBER");
    assert_eq!(lines[1], "#1  done   t4     api           t4");
    assert_eq!(lines[2], "#2  waits         docs   #1,#3");
    let (empty, _) = run_reply(&["card"], json!({"ok": true, "board": {"cards": []}}));
    assert_eq!(empty.text, "no cards yet: boo card add <title>");
    let (raw, _) = run_reply(&["card", "list", "--json"], board);
    assert!(raw.text.contains("\"title\": \"docs\""));
}

#[test]
fn card_done_block_and_limit() {
    let (done, sent) = run_reply(
        &["card", "done", "#2", "all", "green"],
        json!({"ok": true, "id": 2, "state": "done", "complete": true}),
    );
    assert_eq!(done.text, "#2 done; the board is complete");
    assert_eq!(first(&sent).str("id"), Some("#2"));
    assert_eq!(first(&sent).str("note"), Some("all green"));
    assert_eq!(run(&["card", "block", "2"]).0.status, 2);
    let (limit, sent) = run_reply(&["card", "limit", "2"], json!({"ok": true, "max_members": 2}));
    assert_eq!(limit.text, "at most 2 members at once");
    assert_eq!(first(&sent).int("max_members"), Some(2));
    assert_eq!(run(&["card", "limit", "x"]).0.status, 2);
    assert_eq!(run(&["card", "shuffle"]).0.status, 2);
}

#[test]
fn card_take_sends_its_number() {
    let (take, sent) = run_reply(&["card", "take", "#3"], json!({"ok": true, "id": 3, "state": "doing"}));
    assert_eq!(take.text, "#3 doing");
    assert_eq!(first(&sent).str("op"), Some("take"));
    assert_eq!(first(&sent).str("id"), Some("#3"));
    assert_eq!(run(&["card", "take"]).0.status, 2);
    assert_eq!(run(&["card", "take", "1", "2"]).0.status, 2);
}

#[test]
fn run_crew_starts_a_lead_or_lists_the_crews() {
    let (output, sent) =
        run_reply(&["run", "--crew", "app", "add", "a", "filter"], json!({"ok": true, "handle": "t6"}));
    assert_eq!(output.text, "started crew app: its lead is t6, in a new tab");
    let message = first(&sent);
    assert_eq!(message.str("cmd"), Some("new_agent_task"));
    assert_eq!(message.str("crew"), Some("app"));
    assert_eq!(message.str("prompt"), Some("add a filter"));

    let (no_goal, sent) = run_reply(&["run", "--crew", "app"], json!({"ok": true, "handle": "t7"}));
    assert_eq!(no_goal.status, 0, "the goal is optional: the lead asks for it");
    assert_eq!(first(&sent).str("prompt"), Some(""));

    let crews = json!({
        "ok": true,
        "folder": "/work",
        "crews": [{"name": "app", "scope": "project", "lead": "po", "members": ["dev"], "description": "Builds.", "missing": ["dev"]}],
        "shadowed": [{"kind": "agent", "name": "po", "hidden": "/h/.boo/agents/po.md", "by": "/work/.boo/agents/po.md"}],
        "problems": [{"path": "/work/.boo/crews/x.md", "error": "no lead: name the lead's agent"}]
    });
    let (listed, sent) = run_reply(&["run", "--crew"], crews);
    assert_eq!(first(&sent).str("cmd"), Some("crews"));
    assert_eq!(
        listed.text,
        "app (project): lead po, members dev\n  Builds.\n  no agent file: dev\n\
         hidden agent po: /h/.boo/agents/po.md (used: /work/.boo/agents/po.md)\n\
         broken /work/.boo/crews/x.md: no lead: name the lead's agent\n\
         start one: boo run --crew <name> <goal>"
    );
    let (none, _) = run_reply(&["run", "--crew"], json!({"ok": true, "folder": "/work", "crews": []}));
    assert_eq!(none.text, "no crews in /work/.boo/crews or ~/.boo/crews");
}
