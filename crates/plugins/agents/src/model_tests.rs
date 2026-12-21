use super::*;
use boo_core::agents::timeline::Tool;
use boo_core::agents::Usage;
use boo_core::review::{self, Hunk};
use boo_plugin::serde_json::json;

fn reply(value: Value) -> Reply {
    match value {
        Value::Object(map) => map,
        _ => panic!("not an object"),
    }
}

fn inbox_reply() -> Reply {
    reply(json!({
        "ok": true,
        "attention": 1,
        "items": [
            {"tab_id": "A", "agent": "claude", "state": "needs-input", "attention": true,
             "message": "Allow Bash?", "reply": null, "tool": "Bash", "session_id": "s1",
             "cwd": "/w/a", "fresh": false, "updated_at": 100.5, "handle": "t1"},
            {"tab_id": "B", "agent": "codex", "state": "working", "attention": false,
             "message": null, "tool": "Edit", "session_id": null, "cwd": "/w/b", "updated_at": 90.0,
             "started_at": 30.0},
            {"tab_id": "C", "agent": "claude", "state": "bogus"},
            {"agent": "claude", "state": "done"}
        ]
    }))
}

#[test]
fn inbox_parses_rows_and_skips_broken_ones() {
    let inbox = Inbox::parse(&inbox_reply()).unwrap();
    assert_eq!(inbox.attention, 1);
    assert_eq!(inbox.items.len(), 2);
    let a = &inbox.items[0];
    assert_eq!(a.handle.as_deref(), Some("t1"));
    assert_eq!(a.state, AgentState::NeedsInput);
    assert_eq!(a.session_id.as_deref(), Some("s1"));
    assert_eq!(a.updated_at, 100.5);
    assert_eq!(inbox.items[1].session_id, None);
}

#[test]
fn inbox_reports_errors() {
    let err = Inbox::parse(&reply(json!({"ok": false, "error": "nope", "hint": "try again"}))).unwrap_err();
    assert_eq!(err, "nope try again");
}

#[test]
fn summaries_follow_swift() {
    let inbox = Inbox::parse(&inbox_reply()).unwrap();
    let (a, b) = (&inbox.items[0], &inbox.items[1]);
    assert_eq!(a.summary(false), "Claude: Allow Bash?");
    assert_eq!(a.summary(true), "Claude needs your input");
    assert_eq!(b.summary(false), "Codex is working (Edit)");
    let mut done = a.clone();
    done.state = AgentState::Done;
    done.message = Some("Claude finished the task".into());
    assert_eq!(done.summary(false), "Claude finished the task");
    assert_eq!(done.tone(), Tone::Success);
    done.attention = false;
    assert_eq!(done.tone(), Tone::Muted);
}

#[test]
fn status_label_counts_waiting_agents() {
    let mut inbox = Inbox::parse(&inbox_reply()).unwrap();
    assert_eq!(inbox.status_label(), Some(("Claude needs your input".to_string(), Tone::Warning)));
    inbox.items[1].attention = true;
    inbox.items[1].state = AgentState::Error;
    assert_eq!(inbox.status_label(), Some(("2 agents waiting".to_string(), Tone::Warning)));
    for item in &mut inbox.items {
        item.attention = false;
    }
    assert_eq!(inbox.status_label(), Some(("2 agents".to_string(), Tone::Muted)));
    inbox.items.truncate(1);
    assert_eq!(inbox.status_label(), Some(("1 agent".to_string(), Tone::Muted)));
    assert_eq!(Inbox::default().status_label(), None);
}

fn layout_reply() -> Reply {
    reply(json!({
        "ok": true, "scope": "app", "attention": 0,
        "windows": [
            {"active": true, "workspaces": [
                {"id": "W1", "name": "boo", "folder": "/w/a", "active": true, "panes": [
                    {"id": "P1", "active": true, "tabs": [
                        {"id": "X", "title": "zsh", "type": "terminal", "active": true, "cwd": "/w/a"},
                        {"id": "A", "title": "claude", "type": "terminal", "active": false, "cwd": "/w/a",
                         "process": "claude"},
                        {"id": "E", "title": "notes.md", "type": "editor", "active": false}
                    ]}
                ]}
            ]},
            {"active": false, "workspaces": [
                {"id": "W2", "name": "task", "folder": "/w/b", "panes": [
                    {"id": "P2", "tabs": [
                        {"id": "B", "title": "codex", "type": "terminal", "cwd": "/w/b"},
                        {"id": "S", "title": "swift agent", "type": "terminal", "cwd": "/w/b",
                         "agent": {"agent": "claude", "state": "done", "message": null, "tool": null,
                                   "updated_at": 120.0, "owned": true}}
                    ]}
                ]}
            ]}
        ]
    }))
}

#[test]
fn layout_flattens_tabs_with_their_workspace() {
    let tabs = parse_layout(&layout_reply()).unwrap();
    assert_eq!(tabs.len(), 5);
    let a = tabs.iter().find(|tab| tab.tab_id == "A").unwrap();
    assert_eq!((a.workspace.as_str(), a.folder.as_str(), a.window), ("boo", "/w/a", 0));
    assert_eq!(a.process.as_deref(), Some("claude"));
    let s = tabs.iter().find(|tab| tab.tab_id == "S").unwrap();
    assert_eq!(s.window, 1);
    assert_eq!(s.agent.as_ref().map(|agent| agent.owned), Some(true));
}

#[test]
fn agent_rows_join_inbox_and_layout() {
    let inbox = Inbox::parse(&inbox_reply()).unwrap();
    let tabs = parse_layout(&layout_reply()).unwrap();
    let rows = agent_rows(&inbox, &tabs);
    let ids: Vec<&str> = rows.iter().map(|row| row.item.tab_id.as_str()).collect();
    assert_eq!(ids, ["A", "B", "S"], "layout order, whatever the state");
    let row = |id: &str| rows.iter().find(|row| row.item.tab_id == id).unwrap();
    assert_eq!(row("A").label(), "boo \u{2014} Claude needs your input");
    assert!(row("S").owned);
    assert_eq!(row("B").workspace.as_deref(), Some("task"));
}

#[test]
fn task_candidates_prefer_the_agent_tab() {
    let inbox = Inbox::parse(&inbox_reply()).unwrap();
    let tabs = parse_layout(&layout_reply()).unwrap();
    let candidates = task_candidates(&tabs, &inbox);
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0].tab_id, "A");
    assert_eq!(candidates[0].agent.as_deref(), Some("Claude"));
    assert_eq!(candidates[1].tab_id, "B");
    assert_eq!(candidates[1].folder, "/w/b");
}

#[test]
fn events_parse_and_accumulate() {
    let first = parse_events(&reply(json!({
        "ok": true, "seq": 3, "missed": false,
        "events": [
            {"type": "task_spawned", "seq": 1, "time": 10.0, "tab_id": "A", "name": "fix-bug",
             "branch": "boo/fix-bug", "agent": "claude", "handle": "t1"},
            {"type": "state_changed", "seq": 2, "time": 11.0, "tab_id": "A", "agent": "claude",
             "state": "needs-input", "previous": "working", "message": "Allow Bash?", "owned": true},
            {"type": "approval_resolved", "seq": 3, "time": 12.0, "approval_id": "q", "cmd": "merge_task",
             "outcome": "denied", "tab_ids": ["A"]},
            {"type": "broken"}
        ]
    })))
    .unwrap();
    assert_eq!(first.events.len(), 3);
    assert_eq!(first.events[0].describe(), "started fix-bug");
    assert_eq!(first.events[1].describe(), "working \u{2192} needs input: Allow Bash?");
    assert_eq!(first.events[1].tone(), Tone::Warning);
    assert_eq!(first.events[2].describe(), "merge_task denied");
    assert!(first.events[2].concerns("A"));

    let mut log = EventLog::new(3);
    log.absorb(first.clone());
    assert_eq!(log.since, 3);
    log.absorb(first);
    assert_eq!(log.events().count(), 3, "seen events are not added twice");
    let next = parse_events(&reply(json!({
        "ok": true, "seq": 4, "missed": true,
        "events": [{"type": "pane_closed", "seq": 4, "time": 13.0, "tab_id": "B", "owned": false}]
    })))
    .unwrap();
    log.absorb(next);
    assert!(log.missed);
    assert_eq!(log.events().count(), 3, "capped at the limit");
    assert_eq!(log.for_tab("A").count(), 2);
    assert_eq!(log.for_tab("B").next().map(AgentEvent::describe).as_deref(), Some("closed"));
}

#[test]
fn reply_error_ignores_success() {
    assert_eq!(reply_error(&reply(json!({"ok": true}))), None);
    assert_eq!(reply_error(&reply(json!({"merged": true}))), None);
    assert_eq!(reply_error(&reply(json!({"ok": false}))).as_deref(), Some("The command failed."));
}

#[test]
fn numbers_read_well() {
    assert_eq!(format_tokens(950), "950");
    assert_eq!(format_tokens(12_345), "12.3k");
    assert_eq!(format_tokens(1_200_000), "1.2M");
    assert_eq!(format_duration(8.2), "8s");
    assert_eq!(format_duration(245.0), "4m 05s");
    assert_eq!(format_duration(3720.0), "1h 02m");
    assert_eq!(relative_time(1000.0, 990.0), "now");
    assert_eq!(relative_time(1000.0, 700.0), "5m ago");
    assert_eq!(relative_time(100_000.0, 0.0), "1d ago");
    assert_eq!(short_model("claude-opus-4"), "opus-4");
}

fn turn(id: usize, tools: Vec<Tool>) -> Turn {
    Turn {
        id,
        kind: TurnKind::Prompt,
        prompt: "fix it".into(),
        start: Some(100.0),
        end: Some(165.0),
        tools,
        reply: Some("done".into()),
        usage: Usage { output: 2100, ..Usage::default() },
        context: 80_000,
        model: None,
        interrupted: false,
    }
}

fn tool(name: &str, count: usize, failures: usize) -> Tool {
    Tool { name: name.into(), summary: "cargo test".into(), file: None, count, failures }
}

#[test]
fn timeline_rows_and_filters() {
    let timeline = AgentTimeline {
        models: vec!["claude-opus-4".into()],
        branch: Some("boo/fix".into()),
        start: Some(0.0),
        usage: Usage { input: 1000, output: 500, cache_read: 9000, ..Usage::default() },
        turns: vec![
            turn(0, vec![tool("Bash", 1, 0)]),
            turn(1, vec![tool("Bash", 4, 0)]),
            turn(2, vec![tool("Read", 1, 1)]),
        ],
        ..AgentTimeline::default()
    };
    assert_eq!(
        timeline_subtitle(&timeline, "Claude", 600.0),
        "Claude \u{00B7} opus-4 \u{00B7} boo/fix \u{00B7} started 10m ago"
    );
    assert_eq!(timeline_totals(&timeline), "10.0k in \u{00B7} 500 out");
    let first = &timeline.turns[0];
    assert_eq!(turn_meta(first), "1 tool \u{00B7} 1m 05s \u{00B7} 2.1k out \u{00B7} context 80.0k");
    assert!(turn_has_loop(&timeline.turns[1]));
    assert_eq!(visible_turns(&timeline, false).len(), 3);
    let problems = visible_turns(&timeline, true);
    assert_eq!(problems.len(), 2);
    assert_eq!(problems[0].id, 2, "newest first");
}

#[test]
fn hunk_headers_split_and_number() {
    assert_eq!(hunk_starts("@@ -12,5 +14,7 @@ fn x"), Some((12, 14)));
    assert_eq!(hunk_starts("@@ -1 +1 @@"), Some((1, 1)));
    assert_eq!(hunk_starts("garbage"), None);
    assert_eq!(split_hunk_header("@@ -1,2 +1,3 @@ fn main()"), ("@@ -1,2 +1,3 @@", "fn main()"));
    assert_eq!(split_hunk_header("@@ -1 +1 @@"), ("@@ -1 +1 @@", ""));
}

#[test]
fn diff_rows_carry_line_numbers() {
    let files = review::parse(
        "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,3 +10,3 @@ fn a()\n keep\n-old\n+new\n tail\n",
    );
    let rows = diff_rows(&files[0]);
    let numbers: Vec<(RowKind, Option<u32>, Option<u32>)> = rows.iter().map(|r| (r.kind, r.old, r.new)).collect();
    assert_eq!(
        numbers,
        [
            (RowKind::Hunk, None, None),
            (RowKind::Context, Some(10), Some(10)),
            (RowKind::Removed, Some(11), None),
            (RowKind::Added, None, Some(11)),
            (RowKind::Context, Some(12), Some(12)),
        ]
    );
    let empty = FileDiff { hunks: vec![Hunk { header: "@@ -0,0 +1 @@".into(), lines: vec![] }], ..files[0].clone() };
    assert_eq!(diff_rows(&empty).len(), 1);
}

#[test]
fn paths_letters_and_review_text() {
    assert_eq!(split_path("src/bin/main.rs"), ("main.rs", "src/bin"));
    assert_eq!(split_path("README.md"), ("README.md", ""));
    assert_eq!(status_letter(FileStatus::Deleted), ("D", Tone::Error));
    assert_eq!(compose_review(&[], "  "), None);
    let comments = [LineComment { path: "src/a.rs".into(), line: 11, text: "why? ".into() }];
    assert_eq!(
        compose_review(&comments, "Looks good otherwise."),
        Some("Review of your changes:\n- src/a.rs:11: why?\n\nLooks good otherwise.".into())
    );
}

fn crew_row(state: AgentState, folder: Option<&str>, cwd: Option<&str>, workspace: Option<&str>) -> AgentRow {
    let mut item = Inbox::parse(&inbox_reply()).unwrap().items[0].clone();
    item.state = state;
    item.cwd = cwd.map(str::to_string);
    AgentRow {
        item,
        workspace: workspace.map(str::to_string),
        folder: folder.map(str::to_string),
        title: None,
        window: None,
        owned: false,
        depth: 0,
        last: false,
        helpers: false,
    }
}

#[test]
fn the_headline_is_the_task_from_the_tab_title_else_the_agent() {
    let row = |title: Option<&str>| {
        let mut row = crew_row(AgentState::Done, Some("/Users/me/dev/boo"), None, None);
        row.item.agent = "claude".into();
        row.item.tool = None;
        row.item.updated_at = 0.0;
        row.title = title.map(str::to_string);
        row
    };
    assert_eq!(row(Some("\u{2733} Fix the resume order")).headline(), "Fix the resume order");
    for generic in [None, Some("Claude Code"), Some("\u{280b} claude"), Some("boo"), Some("~/dev/boo")] {
        assert_eq!(row(generic).headline(), "Claude", "{generic:?}");
    }
}

#[test]
fn the_headline_prefers_the_crew_task_and_the_detail_names_the_harness() {
    let mut row = crew_row(AgentState::Done, Some("/Users/me/dev/boo"), None, None);
    row.item.agent = "codex".into();
    row.item.tool = None;
    row.item.updated_at = 0.0;
    row.title = Some("codex".into());
    row.item.task = Some("Ancient plugin resume".into());
    assert_eq!(row.headline(), "Ancient plugin resume");
    row.item.task = Some("shell".into());
    assert_eq!(row.headline(), "Codex", "a task that names nothing falls back");
}

#[test]
fn state_badges_name_every_state() {
    let words: Vec<&str> = [AgentState::Working, AgentState::NeedsInput, AgentState::Done, AgentState::Error]
        .into_iter()
        .map(AgentState::badge)
        .collect();
    assert_eq!(words, ["Working", "Waiting", "Done", "Error"]);
}

#[test]
fn project_is_the_last_folder_of_the_tab_then_the_cwd_then_the_workspace() {
    let row = |folder, cwd, workspace| crew_row(AgentState::Working, folder, cwd, workspace).project();
    assert_eq!(row(Some("/Users/me/dev/boo/"), Some("/tmp/x"), Some("ws")).as_deref(), Some("boo"));
    assert_eq!(row(None, Some("/Users/me/dev/api"), Some("ws")).as_deref(), Some("api"));
    assert_eq!(row(Some("/"), None, Some("ws")).as_deref(), Some("ws"), "a root folder names nothing");
    assert_eq!(row(None, None, None), None);
}

#[test]
fn crew_summary_counts_agents_and_who_waits() {
    assert_eq!(crew_summary(&[]), "");
    let working = crew_row(AgentState::Working, None, None, None);
    let waiting = crew_row(AgentState::NeedsInput, None, None, None);
    assert_eq!(crew_summary(std::slice::from_ref(&working)), "1 agent");
    assert_eq!(waiting_count(std::slice::from_ref(&working)), 0);
    let rows = [working.clone(), waiting.clone(), waiting];
    assert_eq!(waiting_count(&rows), 2);
    assert_eq!(crew_summary(&rows), "3 agents \u{b7} 2 waiting");
}

#[test]
fn runtime_starts_at_started_at_or_falls_back_to_updated_at() {
    let inbox = Inbox::parse(&inbox_reply()).unwrap();
    assert_eq!(inbox.item("B").unwrap().started_at, 30.0);
    assert_eq!(inbox.item("A").unwrap().started_at, 100.5, "an older backend sends no start");
}

#[test]
fn helpers_follow_the_agent_that_started_them() {
    let row = |handle: &str, parent: Option<&str>| {
        let mut row = crew_row(AgentState::Working, None, None, None);
        row.item.handle = Some(handle.into());
        row.item.parent = parent.map(str::to_string);
        row
    };
    // Sorted by recency: helpers came first, their parent last.
    let rows = nest(vec![
        row("t3", Some("t1")),
        row("t4", None),
        row("t5", Some("t3")),
        row("t2", Some("t1")),
        row("t1", None),
        row("t9", Some("t8")),
    ]);
    let shape: Vec<(&str, usize, bool, bool)> =
        rows.iter().map(|r| (r.item.handle.as_deref().unwrap(), r.depth, r.last, r.helpers)).collect();
    assert_eq!(
        shape,
        [
            ("t4", 0, false, false),
            ("t1", 0, false, true),
            ("t3", 1, false, true),
            ("t5", 2, true, false),
            ("t2", 1, true, false),
            ("t9", 0, false, false),
        ]
    );
}

#[test]
fn a_parent_loop_keeps_every_row() {
    let row = |handle: &str, parent: &str| {
        let mut row = crew_row(AgentState::Working, None, None, None);
        row.item.handle = Some(handle.into());
        row.item.parent = Some(parent.into());
        row
    };
    let rows = nest(vec![row("t1", "t2"), row("t2", "t1")]);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].depth, 0);
    assert_eq!(rows[1].depth, 1);
}

#[test]
fn the_second_line_is_the_last_message_else_when_it_changed() {
    let mut row = crew_row(AgentState::Done, Some("/Users/me/dev/boo"), None, Some("Website"));
    row.item.message = Some("Allow Bash?".into());
    row.item.reply = Some("\n## **Fixed the tab bar.**\nMore detail".into());
    assert_eq!(row.last_line(0.0), "Fixed the tab bar.", "a finished agent shows its reply");
    row.item.state = AgentState::NeedsInput;
    assert_eq!(row.last_line(0.0), "Allow Bash?", "a waiting agent shows its question");
    row.item.message = None;
    row.item.reply = None;
    row.item.updated_at = 0.0;
    assert_eq!(row.last_line(0.0), "");
}

#[test]
fn rows_group_by_workspace_with_helpers_under_their_agent() {
    let row = |workspace: &str, depth: usize, tab: &str| {
        let mut row = crew_row(AgentState::Working, None, None, Some(workspace));
        row.depth = depth;
        row.item.tab_id = tab.into();
        row
    };
    // The helper "b2" runs in another workspace but stays under "b".
    let rows = [row("api", 0, "a"), row("web", 0, "b"), row("api", 1, "b2"), row("api", 0, "c")];
    let groups = by_workspace(&rows);
    let tabs = |index: usize| groups[index].1.iter().map(|row| row.item.tab_id.as_str()).collect::<Vec<_>>();
    assert_eq!(groups.len(), 2);
    assert_eq!((groups[0].0, tabs(0)), (Some("api"), vec!["a", "c"]));
    assert_eq!((groups[1].0, tabs(1)), (Some("web"), vec!["b", "b2"]));
}

#[test]
fn boards_parse_from_the_inbox_reply() {
    let inbox = Inbox::parse(&reply(json!({
        "ok": true,
        "items": [],
        "boards": [{"lead": "L", "lead_label": "t1 lead", "complete": false, "cards": [
            {"id": 1, "title": "api", "state": "done", "after": [], "ready": true, "member": "M", "member_handle": "t2"},
            {"id": 2, "title": "docs", "owner": "t3", "state": "todo", "after": [1, 4], "ready": false},
            {"title": "no id"},
        ]}, {"lead_label": "no lead"}],
    })))
    .unwrap();
    assert_eq!(inbox.boards.len(), 1);
    let board = &inbox.boards[0];
    assert_eq!((board.lead_label.as_str(), board.done_count(), board.cards.len()), ("t1 lead", 1, 2));
    let (api, docs) = (&board.cards[0], &board.cards[1]);
    assert_eq!(api.detail(), "t2 \u{b7} done");
    assert_eq!(api.look(), (Icon::CircleCheck, Tone::Success));
    assert_eq!(docs.detail(), "t3 \u{b7} after #1, #4 \u{b7} waits");
    assert_eq!(docs.look(), (Icon::Circle, Tone::Muted));
}

#[test]
fn a_crew_board_is_titled_with_its_crew() {
    let board = CrewBoard::parse(&reply(json!({"lead": "1", "lead_label": "po", "crew": "app", "cards": []}))).unwrap();
    assert_eq!(board.title(), "Crew app \u{b7} po");
    let plain =
        CrewBoard { complete: true, ..CrewBoard::parse(&reply(json!({"lead": "1", "lead_label": "t1"}))).unwrap() };
    assert_eq!(plain.title(), "Board \u{b7} t1 \u{b7} complete");
}

#[test]
fn crew_rows_count_members_and_warn_about_missing_files() {
    let root = std::env::temp_dir().join(format!("boo-crewrows-{}", std::process::id()));
    let global = root.join("home/.boo");
    let project = root.join("project");
    for (path, text) in [
        (project.join(".boo/crews/app.md"), "---\ndescription: Ships features\nlead: po\nmembers: [dev, qa]\n---\n"),
        (project.join(".boo/agents/po.md"), "---\ndescription: plans\nboo:\n  agent: claude\n---\n"),
        (project.join(".boo/agents/dev.md"), "---\ndescription: builds\nboo:\n  agent: codex\n---\n"),
        (global.join("crews/solo.md"), "---\nlead: po\nmembers: [po2]\n---\n"),
        (global.join("agents/po2.md"), "---\ndescription: helps\n---\n"),
    ] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let rows = crew_rows(&Catalog::load(&project, Some(&global)), None);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].name, "app");
    assert_eq!(rows[0].detail, "project \u{b7} 2 members");
    // As the catalog joins it: `CREW_DIR`, then the file (`\` on Windows).
    let path = project.join(".boo/crews").join("app.md").display().to_string();
    assert_eq!(rows[0].hover, format!("Ships features\nLead: po\nMembers: dev, qa\nNo agent file: qa\n{path}"));
    assert!(rows[0].warn);
    assert_eq!(rows[0].line, "No agent file: qa");
    assert_eq!(rows[0].marks, ["claude", "codex", "claude"]);
    assert_eq!(rows[1].line, "Led by po \u{b7} 1 member");
    let files: Vec<&str> = rows[0].files.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(files, ["po", "dev"]);
    assert_eq!((rows[1].detail.as_str(), rows[1].warn), ("global \u{b7} 1 member", false));
    std::fs::remove_dir_all(&root).ok();
}
