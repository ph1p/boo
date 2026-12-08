use super::*;
fn line(value: Value) -> String {
    format!("{value}\n")
}

fn user(text: &str, time: &str) -> String {
    line(json!({"type": "user", "sessionId": "s1", "cwd": "/repo", "gitBranch": "main", "timestamp": time,
        "message": {"role": "user", "content": text}}))
}

fn assistant(id: &str, content: Value, time: &str) -> String {
    line(json!({"type": "assistant", "timestamp": time, "message": {"id": id, "model": "claude-sonnet-4-5",
        "content": content, "usage": {"input_tokens": 1000, "output_tokens": 100}}}))
}

fn bash(id: &str, command: &str) -> Value {
    json!({"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}})
}

#[test]
fn turns_fold_repeated_tools_and_count_failures() {
    let mut text = user("fix the build", "2026-01-01T10:00:00Z");
    for (index, id) in ["a", "b", "c"].iter().enumerate() {
        text += &assistant(&format!("m{index}"), json!([bash(id, "make")]), "2026-01-01T10:00:05Z");
    }
    text += &line(json!({"type": "user", "timestamp": "2026-01-01T10:00:06Z", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "c", "is_error": true, "content": "boom"}]}}));
    text += &assistant(
        "m3",
        json!([{"type": "tool_use", "id": "d", "name": "Edit", "input": {"file_path": "/repo/a.rs"}},
            {"type": "text", "text": "  Done.  "}]),
        "2026-01-01T10:00:10.500Z",
    );
    let timeline = AgentTimeline::parse(&text);
    assert_eq!(timeline.session_id.as_deref(), Some("s1"));
    assert_eq!(timeline.branch.as_deref(), Some("main"));
    assert_eq!(timeline.models, vec!["claude-sonnet-4-5".to_string()]);
    let [turn] = timeline.turns.as_slice() else { panic!("one turn: {:?}", timeline.turns) };
    assert_eq!(turn.prompt, "fix the build");
    assert_eq!(turn.tools.len(), 2);
    assert_eq!((turn.tools[0].count, turn.tools[0].failures), (3, 1));
    assert!(turn.tools[0].is_loop());
    assert_eq!(turn.tools[1].file.as_deref(), Some("/repo/a.rs"));
    assert_eq!(turn.reply.as_deref(), Some("Done."));
    assert_eq!(turn.duration(), Some(10.5));
    assert_eq!(turn.usage.input, 4000);
    assert_eq!(
        timeline.serialize(1)["turns"][0]["tools"],
        json!([
            {"tool": "Bash", "summary": "make", "count": 3, "failures": 1},
            {"tool": "Edit", "summary": "/repo/a.rs", "count": 1, "failures": 0, "file": "/repo/a.rs"},
        ])
    );
    assert_eq!(turn.context, 1000);
    assert_eq!(timeline.files, vec![("/repo/a.rs".to_string(), 1)]);
    // Sonnet 4: $3/M input, output 5x.
    assert!((timeline.cost - 4.0 * (1000.0 + 500.0) * 3.0 / 1e6).abs() < 1e-12);
    assert!(!timeline.cost_is_exact);
    assert_eq!(timeline.loop_count(), 1);
    assert_eq!(timeline.tool_count(), 4);
}

#[test]
fn commands_pastes_interrupts_and_noise() {
    let mut text = user("<command-name>/clear</command-name><command-args></command-args>", "2026-01-01T10:00:00Z");
    text += &user("<command-name>/review</command-name><command-args> 42 </command-args>", "2026-01-01T10:00:01Z");
    text += &assistant("m1", json!([{"type": "text", "text": "Looks fine"}]), "2026-01-01T10:00:02Z");
    text += &user("<system-reminder>ignore</system-reminder>", "2026-01-01T10:00:03Z");
    text += &user("look <pasted_content id=\"x\">a\nb\nc\n</pasted_content> here", "2026-01-01T10:00:04Z");
    text += &user("[Request interrupted by user]", "2026-01-01T10:00:05Z");
    text += &line(json!({"type": "user", "isCompactSummary": true, "message": {"content": "summary"}}));
    text += &line(json!({"type": "user", "isMeta": true, "message": {"content": "meta"}}));
    text += &line(json!({"type": "user", "isSidechain": true, "message": {"content": "side"}}));
    let timeline = AgentTimeline::parse(&text);
    let kinds: Vec<(TurnKind, &str, bool)> =
        timeline.turns.iter().map(|turn| (turn.kind, turn.prompt.as_str(), turn.interrupted)).collect();
    assert_eq!(
        kinds,
        vec![
            (TurnKind::Command, "/review 42", false),
            (TurnKind::Prompt, "look [pasted 3 lines] here", true),
            (TurnKind::Compacted, "Continued after compacting the context", false),
        ]
    );
}

#[test]
fn exact_cost_scales_turns_until_new_requests() {
    let mut text = user("one", "2026-01-01T10:00:00Z");
    text += &assistant("m1", json!([]), "2026-01-01T10:00:01Z");
    text += &line(json!({"type": "cost-state", "totalCostUSD": 1.5}));
    let timeline = AgentTimeline::parse(&text);
    assert!(timeline.cost_is_exact);
    assert_eq!(timeline.cost, 1.5);
    assert!((timeline.turns[0].cost - 1.5).abs() < 1e-12);
    text += &assistant("m2", json!([]), "2026-01-01T10:00:02Z");
    let timeline = AgentTimeline::parse(&text);
    assert!(!timeline.cost_is_exact);
}

#[test]
fn repeated_message_lines_count_once_and_split_lines_wait() {
    let mut parser = TimelineParser::default();
    let first = assistant("m1", json!([{"type": "text", "text": "a"}]), "2026-01-01T10:00:00Z");
    let again = assistant("m1", json!([bash("t1", "ls")]), "2026-01-01T10:00:01Z");
    let (head, tail) = again.split_at(20);
    parser.consume(first.as_bytes());
    parser.consume(head.as_bytes());
    assert_eq!(parser.timeline().tool_count(), 0);
    parser.consume(tail.as_bytes());
    assert_eq!(parser.timeline().usage.input, 1000);
    assert_eq!(parser.timeline().tool_count(), 1);
    assert_eq!(parser.timeline().turns[0].reply.as_deref(), Some("a"));
}

#[test]
fn tool_summaries() {
    let input = |value: Value| value.as_object().cloned().unwrap();
    let grep = Tool::new("Grep", &input(json!({"pattern": "foo", "path": "src"})));
    assert_eq!(grep.summary, "foo  in src");
    let other = Tool::new("mcp__x", &input(json!({"b": "second", "a": "", "c": 3})));
    assert_eq!(other.summary, "second");
    let long = Tool::new("Bash", &input(json!({"command": format!("{}\nnext", "x".repeat(300))})));
    assert_eq!(long.summary.chars().count(), 240);
    assert!(long.summary.ends_with('…'));
    assert_eq!(Tool::new("Read", &input(json!({"file_path": "/a"}))).file, None);
}

#[test]
fn serialize_keeps_the_last_turns() {
    let mut text = String::new();
    for index in 0..3 {
        text += &user(&format!("p{index}"), "2026-01-01T10:00:00Z");
    }
    let reply = AgentTimeline::parse(&text).serialize(2);
    assert_eq!(reply["prompts"], json!(3));
    assert_eq!(reply["start"], json!("2026-01-01T10:00:00Z"));
    let prompts: Vec<&Value> = reply["turns"].as_array().unwrap().iter().map(|turn| &turn["prompt"]).collect();
    assert_eq!(prompts, vec![&json!("p1"), &json!("p2")]);
    assert_eq!(reply["turns"][0]["kind"], json!("prompt"));
}

#[test]
fn iso_dates() {
    assert_eq!(iso_date(1_000_000_000.25), "2001-09-09T01:46:40Z");
    assert_eq!(iso_date(0.0), "1970-01-01T00:00:00Z");
    assert_eq!(iso_date(-1.0), "1969-12-31T23:59:59Z");
    assert_eq!(iso_date(parse_date("2024-02-29T23:00:00Z").unwrap()), "2024-02-29T23:00:00Z");
}

#[test]
fn store_reads_appended_lines_and_subagents() {
    let dir = std::env::temp_dir().join(format!("boo-timeline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("s1/subagents")).unwrap();
    let path = dir.join("s1.jsonl");
    std::fs::write(&path, user("one", "2026-01-01T10:00:00Z")).unwrap();
    let mut store = TimelineStore::default();
    assert_eq!(store.load(&path).unwrap().turns.len(), 1);
    let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
    std::io::Write::write_all(&mut file, user("two", "2026-01-01T10:01:00Z").as_bytes()).unwrap();
    std::fs::write(dir.join("s1/subagents/agent-a.jsonl"), assistant("x", json!([]), "2026-01-01T10:01:00Z")).unwrap();
    let timeline = store.load(&path).unwrap();
    assert_eq!(timeline.turns.len(), 2);
    assert_eq!(timeline.subagent_usage.input, 1000);
    // Rewritten shorter: read again from the start.
    std::fs::write(&path, user("x", "2026-01-01T10:00:00Z")).unwrap();
    assert_eq!(store.load(&path).unwrap().turns[0].prompt, "x");
    assert!(store.load(&dir.join("missing.jsonl")).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
