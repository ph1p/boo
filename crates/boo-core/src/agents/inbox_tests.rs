use super::*;
use crate::agents::fake::FakeHost;
use serde_json::{json, Map, Value};

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// Applies `event` at the host's clock.
fn apply(inbox: &mut AgentInbox, host: &FakeHost, tab: Id, event: Event) -> Option<State> {
    let now = host.now();
    inbox.apply(tab, event, now, host)
}

fn state(inbox: &AgentInbox, tab: Id) -> Option<State> {
    inbox.items.get(&tab).map(|item| item.state)
}

#[test]
fn permission_needs_attention_until_agent_works_again() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();

    assert_eq!(apply(&mut inbox, &host, tab, Event::new("prompt")), None);
    assert_eq!(state(&inbox, tab), Some(State::Working));
    assert_eq!(inbox.attention_count(), 0);

    let entered =
        apply(&mut inbox, &host, tab, Event::new("permission").message("Claude needs your permission to use Bash"));
    assert_eq!(entered, Some(State::NeedsInput), "entering needs-input asks the caller to notify");
    assert_eq!(inbox.attention_count(), 1);
    inbox.mark_seen(tab);
    assert_eq!(inbox.attention_count(), 1, "a permission prompt waits even after being looked at");
    assert_eq!(apply(&mut inbox, &host, tab, Event::new("permission")), None, "repeat events do not notify twice");

    apply(&mut inbox, &host, tab, Event::new("tool").tool("Bash"));
    let item = &inbox.items[&tab];
    assert_eq!(item.state, State::Working);
    assert_eq!(item.tool.as_deref(), Some("Bash"));
    assert_eq!(item.message, None);
    assert_eq!(inbox.attention_count(), 0);
}

/// SessionStart lists an idle agent (a resumed task) without asking for
/// attention, and never resets one that is already listed.
#[test]
fn a_started_session_is_listed_idle_once() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    assert_eq!(apply(&mut inbox, &host, tab, Event::new("start").cwd("/src/api")), None);
    let item = &inbox.items[&tab];
    assert_eq!(item.state, State::Done);
    assert!(!item.needs_attention());
    assert_eq!(item.cwd.as_deref(), Some("/src/api"));
    assert!(item.fresh, "no turn yet");
    apply(&mut inbox, &host, tab, Event::new("working"));
    assert!(!inbox.items[&tab].fresh);
    apply(&mut inbox, &host, tab, Event::new("start"));
    assert_eq!(state(&inbox, tab), Some(State::Working), "/clear and compaction also start a session");
}

#[test]
fn a_question_keeps_its_text_when_the_permission_notice_follows() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("prompt"));
    apply(&mut inbox, &host, tab, Event::new("question").message("Red or blue?").tool("AskUserQuestion"));
    apply(&mut inbox, &host, tab, Event::new("permission").message("Claude needs your permission"));
    let item = &inbox.items[&tab];
    assert_eq!(item.state, State::NeedsInput);
    assert_eq!(item.message.as_deref(), Some("Red or blue?"));
    assert!(item.asks_question, "no Allow / Deny: Return would pick option 1");

    apply(&mut inbox, &host, tab, Event::new("tool").tool("AskUserQuestion"));
    apply(&mut inbox, &host, tab, Event::new("permission").message("Claude needs your permission to use Bash"));
    let item = &inbox.items[&tab];
    assert_eq!(
        item.message.as_deref(),
        Some("Claude needs your permission to use Bash"),
        "a new prompt has its own text"
    );
    assert!(!item.asks_question, "a permission prompt takes Allow / Deny");
}

#[test]
fn done_waits_until_seen_and_end_removes() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("prompt").session("s1").cwd("/repo"));

    assert_eq!(apply(&mut inbox, &host, tab, Event::new("stop")), Some(State::Done));
    assert_eq!(inbox.attention_count(), 1);
    assert_eq!(inbox.items[&tab].session_id.as_deref(), Some("s1"), "later events keep session and cwd");
    assert_eq!(inbox.items[&tab].cwd.as_deref(), Some("/repo"));
    inbox.mark_seen(tab);
    assert_eq!(inbox.attention_count(), 0);
    assert!(inbox.items.contains_key(&tab), "seen agents stay listed");

    apply(&mut inbox, &host, tab, Event::new("end"));
    assert!(!inbox.items.contains_key(&tab));
    assert_eq!(apply(&mut inbox, &host, tab, Event::new("bogus")), None);
    assert!(inbox.items.is_empty());
}

/// A `claude -p` the agent runs in its tab inherits the tab's ID: its
/// events must not end or overwrite the working agent's row.
#[test]
fn nested_session_leaves_the_working_agent_alone() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("prompt").session("outer"));
    apply(&mut inbox, &host, tab, Event::new("prompt").session("inner"));
    apply(&mut inbox, &host, tab, Event::new("stop").session("inner"));
    apply(&mut inbox, &host, tab, Event::new("end").session("inner"));
    assert_eq!(state(&inbox, tab), Some(State::Working));
    assert_eq!(inbox.items[&tab].session_id.as_deref(), Some("outer"));

    apply(&mut inbox, &host, tab, Event::new("stop").session("outer"));
    apply(&mut inbox, &host, tab, Event::new("prompt").session("cleared"));
    assert_eq!(inbox.items[&tab].session_id.as_deref(), Some("cleared"), "after its turn a new session takes the tab");
    apply(&mut inbox, &host, tab, Event::new("end").session("cleared"));
    assert!(!inbox.items.contains_key(&tab));
}

/// Runtime counts from the session's first report: tool calls and turns
/// keep it, a new session in the tab restarts it.
#[test]
fn started_at_survives_turns_and_resets_on_a_new_session() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("prompt").session("a"));
    let started = inbox.items[&tab].started_at;
    apply(&mut inbox, &host, tab, Event::new("tool").tool("Bash").session("a"));
    apply(&mut inbox, &host, tab, Event::new("stop").session("a"));
    apply(&mut inbox, &host, tab, Event::new("prompt").session("a"));
    let item = &inbox.items[&tab];
    assert_eq!(item.started_at, started);
    assert!(item.updated_at > started);
    assert_eq!(AgentInbox::serialize(item)["started_at"], json!(started));

    apply(&mut inbox, &host, tab, Event::new("stop").session("a"));
    apply(&mut inbox, &host, tab, Event::new("prompt").session("b"));
    assert!(inbox.items[&tab].started_at > started);
}

#[test]
fn sorts_waiting_agents_first() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let (working, done, asking) = (Id::new(), Id::new(), Id::new());
    inbox.apply(done, Event::new("stop"), 1000.0, &host);
    inbox.apply(asking, Event::new("permission"), 990.0, &host);
    inbox.apply(working, Event::new("prompt"), 1010.0, &host);

    let order: Vec<Id> = inbox.sorted_items().iter().map(|item| item.tab_id).collect();
    assert_eq!(order, vec![asking, done, working]);
}

#[test]
fn summaries() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("permission").message("Claude needs your permission to use Bash"));
    let item = &inbox.items[&tab];
    assert_eq!(AgentInbox::summary(item, false), "Claude needs your permission to use Bash");
    assert_eq!(AgentInbox::summary(item, true), "Claude needs your input");

    apply(&mut inbox, &host, tab, Event::new("stop").agent("codex"));
    assert_eq!(AgentInbox::summary(&inbox.items[&tab], false), "Codex is done");
}

#[test]
fn socket_event_needs_a_known_tab() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let json = object(json!({ "event": "stop", "tab_id": Id::new().to_string() }));
    let reply = inbox.handle_socket_command("agent_event", &json, &mut host).unwrap();
    assert_eq!(reply["ok"], json!(false));
    let reply = inbox.handle_socket_command("agent_event", &Map::new(), &mut host).unwrap();
    assert_eq!(reply["error"], json!("missing event"));
    assert_eq!(inbox.handle_socket_command("get_layout", &Map::new(), &mut host), None, "other commands pass through");
    let reply = inbox.handle_socket_command("agent_inbox", &Map::new(), &mut host).unwrap();
    assert_eq!(reply["attention"], json!(0));
}

#[test]
fn socket_event_lowercase_tab_id_and_pane_id_resolve() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = host.tab();
    let pane = host.open[&tab].pane_id;
    let json = object(json!({ "event": "prompt", "tab_id": tab.to_string().to_lowercase() }));
    assert_eq!(inbox.handle_socket_event(&json, &mut host)["state"], json!("working"));
    let json = object(json!({ "event": "stop", "pane_id": pane.to_string(), "reply": "ok" }));
    assert_eq!(inbox.handle_socket_event(&json, &mut host)["state"], json!("done"));
    assert_eq!(inbox.items[&tab].reply.as_deref(), Some("ok"));
    assert_eq!(host.signals.len(), 1, "a finished agent not looked at is signalled");
}

/// A shell that outlived a restart reports its first run's tab id: the pane id
/// still finds its tab, so the agent is listed instead of dropped.
#[test]
fn a_stale_tab_id_falls_back_to_the_pane() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = host.tab();
    let pane = host.open[&tab].pane_id;
    let json = object(json!({ "event": "prompt", "tab_id": Id::new().to_string(), "pane_id": pane.to_string() }));
    assert_eq!(inbox.handle_socket_event(&json, &mut host)["state"], json!("working"));
    assert_eq!(inbox.items[&tab].state, State::Working);
    // A live tab id still wins over the pane.
    let other = host.tab();
    let json = object(json!({ "event": "stop", "tab_id": other.to_string(), "pane_id": pane.to_string() }));
    inbox.handle_socket_event(&json, &mut host);
    assert_eq!(inbox.items[&other].state, State::Done);
    assert_eq!(inbox.items[&tab].state, State::Working);
}

#[test]
fn agents_off_ignores_hook_events() {
    let mut host = FakeHost::new();
    host.enabled = false;
    let mut inbox = AgentInbox::new();
    let tab = host.tab();
    let reply = inbox.handle_socket_event(&object(json!({ "tab_id": tab.to_string(), "event": "stop" })), &mut host);
    assert_eq!(reply, json!({ "ok": true, "state": null }));
    assert!(inbox.items.is_empty());
}

#[test]
fn prune_drops_closed_tabs() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let open = host.tab();
    let closed = Id::new();
    apply(&mut inbox, &host, open, Event::new("stop"));
    apply(&mut inbox, &host, closed, Event::new("stop"));

    inbox.prune(&host);

    assert_eq!(inbox.items.keys().copied().collect::<Vec<_>>(), vec![open]);
    host.focused = None;
    assert!(inbox.jump_to_last_finished(&mut host));
    assert_eq!(host.focused, Some(open));
    assert!(inbox.items[&open].seen, "a jump marks the agent seen");
}

/// Hooks are separate processes: a report sent before the last one but
/// handled after it is dropped.
#[test]
fn a_late_report_is_dropped() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    let start = 5000.0;
    apply(&mut inbox, &host, tab, Event::new("prompt").reported_at(start + 2.0));
    apply(&mut inbox, &host, tab, Event::new("stop").reported_at(start + 1.0));
    assert_eq!(state(&inbox, tab), Some(State::Working));
    apply(&mut inbox, &host, tab, Event::new("stop").reported_at(start + 3.0));
    assert_eq!(state(&inbox, tab), Some(State::Done));
}

/// A nested `claude -p` shares the agent's process; another process with
/// another session is a new agent in the tab, even while the old one worked.
#[test]
fn another_process_is_a_new_agent_not_a_nested_session() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("prompt").session("outer").pid(100));
    apply(&mut inbox, &host, tab, Event::new("stop").session("nested").pid(100));
    assert_eq!(state(&inbox, tab), Some(State::Working), "the nested session is ignored");

    apply(&mut inbox, &host, tab, Event::new("start").session("outer-clear").pid(100));
    assert_eq!(state(&inbox, tab), Some(State::Working), "the agent's own restart keeps its row");

    apply(&mut inbox, &host, tab, Event::new("start").session("new").pid(200));
    let item = &inbox.items[&tab];
    assert_eq!(item.state, State::Done);
    assert!(item.fresh, "a new agent replaced the one that quit");
    assert_eq!(item.pid, Some(200));
}

/// Codex reports a turn end twice; the second report has no reply.
#[test]
fn a_repeated_stop_keeps_the_reply() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("prompt"));
    apply(&mut inbox, &host, tab, Event::new("stop").reply("Done."));
    apply(&mut inbox, &host, tab, Event::new("stop"));
    assert_eq!(inbox.items[&tab].reply.as_deref(), Some("Done."));
    apply(&mut inbox, &host, tab, Event::new("prompt"));
    apply(&mut inbox, &host, tab, Event::new("stop"));
    assert_eq!(inbox.items[&tab].reply, None, "a new turn does not inherit the old reply");
}

/// OpenCode idles after session.error; the stop must not hide the error.
#[test]
fn a_stop_after_an_error_keeps_the_error() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("prompt"));
    apply(&mut inbox, &host, tab, Event::new("error").message("rate limit"));
    apply(&mut inbox, &host, tab, Event::new("stop"));
    assert_eq!(state(&inbox, tab), Some(State::Error));
    assert_eq!(inbox.items[&tab].message.as_deref(), Some("Stopped: rate limit"));
    apply(&mut inbox, &host, tab, Event::new("prompt"));
    assert_eq!(state(&inbox, tab), Some(State::Working), "the next prompt clears the error");
}

#[test]
fn presence_follows_the_agent_process() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    host.foreground.insert(tab, 100);
    assert_eq!(inbox.presence(tab, &host), Presence::Foreground, "unknown counts as present");
    apply(&mut inbox, &host, tab, Event::new("stop").pid(100));
    assert_eq!(inbox.presence(tab, &host), Presence::Foreground);
    host.foreground.insert(tab, 99);
    assert_eq!(inbox.presence(tab, &host), Presence::Background);
    host.dead.insert(100);
    assert_eq!(inbox.presence(tab, &host), Presence::Gone);
    host.foreground.remove(&tab);
    assert_eq!(inbox.presence(tab, &host), Presence::Foreground, "a closed terminal is not judged");
}

#[test]
fn remote_presence_follows_the_shell_prompt() {
    let mut host = FakeHost::new();
    host.remote = true;
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("prompt"));
    assert_eq!(inbox.items[&tab].pid, None, "a remote pid is never kept");
    assert_eq!(inbox.presence(tab, &host), Presence::Foreground, "unknown counts as present");
    host.at_shell = Some(false);
    assert_eq!(inbox.presence(tab, &host), Presence::Foreground);
    host.at_shell = Some(true);
    assert_eq!(inbox.presence(tab, &host), Presence::Gone);
    host.remote = false;
    assert_eq!(inbox.presence(tab, &host), Presence::Foreground, "a local tab without a pid is not judged");
}

/// A turn that ends while background commands run is not done: the agent
/// stays working until they end, then finishes with that turn's reply.
#[test]
fn stop_with_background_shells_holds_working_until_they_end() {
    let mut host = FakeHost::new();
    host.shells.insert(42, [7].into());
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    let start = 5000.0;
    inbox.apply(tab, Event::new("prompt").pid(42), start, &host);

    assert_eq!(inbox.apply(tab, Event::new("stop").reply("Started the build.").pid(42), start, &host), None);
    assert_eq!(state(&inbox, tab), Some(State::Working));
    assert_eq!(inbox.items[&tab].tool.as_deref(), Some(AgentInbox::BACKGROUND_TOOL));
    assert_eq!(inbox.attention_count(), 0, "no ping while background work runs");
    assert!(inbox.wants_background_watch());

    inbox.check_background(start + 60.0, &mut host);
    assert_eq!(state(&inbox, tab), Some(State::Working), "still running");

    host.shells.clear();
    inbox.check_background(start + 62.0, &mut host);
    assert_eq!(state(&inbox, tab), Some(State::Working), "waits for the turn Claude starts on its own");
    inbox.check_background(start + 62.0 + AgentInbox::BACKGROUND_GRACE, &mut host);
    assert_eq!(state(&inbox, tab), Some(State::Done));
    assert_eq!(inbox.items[&tab].reply.as_deref(), Some("Started the build."));
    assert_eq!(inbox.attention_count(), 1);
    assert!(!inbox.wants_background_watch(), "no held agent left to watch");
}

/// The turn Claude starts when its background work ends takes over; its own
/// Stop finishes the agent.
#[test]
fn the_next_turn_ends_the_hold() {
    let mut host = FakeHost::new();
    host.shells.insert(42, [7].into());
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("prompt").pid(42));
    apply(&mut inbox, &host, tab, Event::new("stop").pid(42));
    assert!(inbox.items[&tab].holds_for_background());

    host.shells.clear();
    apply(&mut inbox, &host, tab, Event::new("tool").tool("Read").pid(42));
    assert!(!inbox.items[&tab].holds_for_background());
    assert_eq!(inbox.items[&tab].tool.as_deref(), Some("Read"));
    assert_eq!(apply(&mut inbox, &host, tab, Event::new("stop").reply("Build passed.").pid(42)), Some(State::Done));
    assert_eq!(inbox.items[&tab].reply.as_deref(), Some("Build passed."));
}

/// A background subagent holds the agent; its own tool calls do not end
/// the hold, its SubagentStop does.
#[test]
fn background_subagent_holds_until_it_stops() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    let start = 5000.0;
    inbox.apply(tab, Event::new("prompt"), start, &host);
    inbox.apply(tab, Event::new("subagent-start").subagent("fg"), start, &host);
    inbox.apply(tab, Event::new("subagent-stop").subagent("fg"), start, &host);
    inbox.apply(tab, Event::new("subagent-start").subagent("bg"), start, &host);

    assert_eq!(inbox.apply(tab, Event::new("stop"), start, &host), None);
    assert_eq!(state(&inbox, tab), Some(State::Working));
    inbox.apply(tab, Event::new("tool").tool("Grep").subagent("bg"), start + 5.0, &host);
    assert!(inbox.items[&tab].holds_for_background(), "the subagent's tools are not a new turn");
    assert_eq!(inbox.items[&tab].tool.as_deref(), Some(AgentInbox::BACKGROUND_TOOL));

    inbox.apply(tab, Event::new("subagent-stop").subagent("bg"), start + 6.0, &host);
    inbox.check_background(start + 10.0, &mut host);
    inbox.check_background(start + 10.0 + AgentInbox::BACKGROUND_GRACE, &mut host);
    assert_eq!(state(&inbox, tab), Some(State::Done));
}

/// Hooks run as separate processes: a stop that arrives before its start
/// leaves no subagent behind.
#[test]
fn a_subagent_stop_before_its_start_counts_nothing() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("prompt"));
    apply(&mut inbox, &host, tab, Event::new("subagent-stop").subagent("a"));
    apply(&mut inbox, &host, tab, Event::new("subagent-start").subagent("a"));
    assert!(inbox.items[&tab].subagents.is_empty());
    // A repeated stop does not bring a finished subagent back.
    apply(&mut inbox, &host, tab, Event::new("subagent-start").subagent("b"));
    apply(&mut inbox, &host, tab, Event::new("subagent-stop").subagent("b"));
    apply(&mut inbox, &host, tab, Event::new("subagent-stop").subagent("b"));
    assert!(inbox.items[&tab].subagents.is_empty());
    assert_eq!(apply(&mut inbox, &host, tab, Event::new("stop")), Some(State::Done));
}

/// An interrupted subagent sends no SubagentStop: once it is quiet for
/// `SUBAGENT_QUIET` it holds neither the current turn nor a later one.
#[test]
fn a_quiet_subagent_stops_holding_the_agent() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    let start = 5000.0;
    inbox.apply(tab, Event::new("prompt"), start, &host);
    inbox.apply(tab, Event::new("subagent-start").subagent("lost"), start, &host);
    assert_eq!(inbox.apply(tab, Event::new("stop"), start, &host), None);
    assert!(inbox.items[&tab].holds_for_background());

    let quiet = start + AgentInbox::SUBAGENT_QUIET;
    inbox.check_background(quiet, &mut host);
    inbox.check_background(quiet + AgentInbox::BACKGROUND_GRACE, &mut host);
    assert_eq!(state(&inbox, tab), Some(State::Done), "done long before BACKGROUND_LIMIT");

    inbox.apply(tab, Event::new("prompt"), quiet + 60.0, &host);
    assert_eq!(
        inbox.apply(tab, Event::new("stop"), quiet + 70.0, &host),
        Some(State::Done),
        "the lost subagent holds no later turn"
    );
    assert!(inbox.items[&tab].subagents.is_empty());
}

/// Esc ends a turn without a Stop and kills its foreground subagents.
#[test]
fn an_interrupt_ends_the_turn_and_forgets_its_subagents() {
    let host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("prompt"));
    apply(&mut inbox, &host, tab, Event::new("subagent-start").subagent("fg"));
    let now = host.now();
    inbox.interrupted(tab, now, &host);
    let item = &inbox.items[&tab];
    assert_eq!(item.state, State::Done);
    assert!(item.seen, "the user did it: no attention");
    assert!(item.subagents.is_empty());
    assert!(item.interrupted);
    apply(&mut inbox, &host, tab, Event::new("tool").tool("Bash"));
    assert_eq!(state(&inbox, tab), Some(State::Done), "after an interrupt only a new prompt starts work");
}

/// The sweep drops agents whose tab closed and agents whose process exited
/// without a SessionEnd. One with no known process stays while its tab does.
#[test]
fn sweep_drops_closed_tabs_and_exited_agents() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let (open, exited, remote) = (host.tab(), host.tab(), host.tab());
    let closed = Id::new();
    host.dead.insert(2);
    apply(&mut inbox, &host, open, Event::new("prompt").pid(1));
    apply(&mut inbox, &host, closed, Event::new("prompt").pid(1));
    apply(&mut inbox, &host, exited, Event::new("stop").pid(2));
    apply(&mut inbox, &host, remote, Event::new("working"));

    inbox.sweep(&host);
    let mut left: Vec<Id> = inbox.items.keys().copied().collect();
    let mut expected = vec![open, remote];
    left.sort();
    expected.sort();
    assert_eq!(left, expected);
}

/// Only Claude Code's shells are known; other agents end their turn as before.
#[test]
fn other_agents_are_not_held() {
    let mut host = FakeHost::new();
    host.shells.insert(42, [7].into());
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    apply(&mut inbox, &host, tab, Event::new("prompt").agent("codex").pid(42));
    assert_eq!(apply(&mut inbox, &host, tab, Event::new("stop").agent("codex").pid(42)), Some(State::Done));
}

/// A watcher never exits: after `BACKGROUND_LIMIT` the agent is done, and
/// the same watcher holds no later turn.
#[test]
fn a_watcher_is_waited_out_once() {
    let mut host = FakeHost::new();
    host.shells.insert(42, [7].into());
    let mut inbox = AgentInbox::new();
    let tab = Id::new();
    let start = 5000.0;
    inbox.apply(tab, Event::new("prompt").pid(42), start, &host);
    inbox.apply(tab, Event::new("stop").reply("Watching.").pid(42), start, &host);

    inbox.check_background(start + AgentInbox::BACKGROUND_LIMIT - 1.0, &mut host);
    assert_eq!(state(&inbox, tab), Some(State::Working));
    inbox.check_background(start + AgentInbox::BACKGROUND_LIMIT, &mut host);
    assert_eq!(state(&inbox, tab), Some(State::Done));
    assert_eq!(inbox.items[&tab].reply.as_deref(), Some("Watching."));

    let later = start + AgentInbox::BACKGROUND_LIMIT + 10.0;
    inbox.apply(tab, Event::new("prompt").pid(42), later, &host);
    assert_eq!(
        inbox.apply(tab, Event::new("stop").pid(42), later + 1.0, &host),
        Some(State::Done),
        "the watcher was waited out"
    );
    host.shells.get_mut(&42).unwrap().insert(8);
    inbox.apply(tab, Event::new("prompt").pid(42), later + 2.0, &host);
    assert_eq!(
        inbox.apply(tab, Event::new("stop").pid(42), later + 3.0, &host),
        None,
        "a new background command holds again"
    );
}

/// An agent at a permission prompt in an open tab; its tab and `updated_at`.
fn waiting(inbox: &mut AgentInbox, host: &mut FakeHost) -> (Id, f64) {
    let tab = host.tab();
    apply(inbox, host, tab, Event::new("permission").message("Claude needs your permission to use Bash"));
    (tab, inbox.items[&tab].updated_at)
}

#[test]
fn approve_types_return_and_marks_working() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let (tab, shown) = waiting(&mut inbox, &mut host);
    let json = object(json!({ "tab_id": tab.to_string(), "response": "approve", "updated_at": shown }));
    let reply = inbox.respond(&json, "remote control", &mut host);
    assert_eq!(reply["ok"], json!(true));
    assert_eq!(host.responses, vec![(tab, Response::Approve)]);
    assert_eq!(state(&inbox, tab), Some(State::Working));
    assert_eq!(inbox.attention_count(), 0);
}

#[test]
fn deny_types_escape_and_leaves_agent_done_and_seen() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let (tab, _) = waiting(&mut inbox, &mut host);
    let json = object(json!({ "tab_id": tab.to_string(), "response": "deny" }));
    let reply = inbox.handle_socket_command("agent_respond", &json, &mut host).unwrap();
    assert_eq!(reply["ok"], json!(true));
    assert_eq!(host.responses, vec![(tab, Response::Deny)]);
    assert_eq!(state(&inbox, tab), Some(State::Done));
    assert_eq!(inbox.items[&tab].message.as_deref(), Some("Denied from remote control"));
    assert_eq!(inbox.attention_count(), 0);
}

#[test]
fn refuses_when_nothing_waits_or_the_question_changed() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let (tab, shown) = waiting(&mut inbox, &mut host);
    let id = tab.to_string();

    let reply = inbox.respond(
        &object(json!({ "tab_id": id, "response": "approve", "updated_at": shown - 5.0 })),
        "r",
        &mut host,
    );
    assert_eq!(reply["ok"], json!(false), "an answer to an older question is dropped");
    let reply = inbox.respond(&object(json!({ "tab_id": id, "response": "maybe" })), "r", &mut host);
    assert_eq!(reply["ok"], json!(false));
    let reply = inbox.respond(&object(json!({ "response": "approve" })), "r", &mut host);
    assert_eq!(reply["ok"], json!(false));

    apply(&mut inbox, &host, tab, Event::new("question").message("Red or blue?"));
    let reply = inbox.respond(&object(json!({ "tab_id": id, "response": "approve" })), "r", &mut host);
    assert_eq!(reply["ok"], json!(false), "Return would pick a question's first option");

    apply(&mut inbox, &host, tab, Event::new("tool"));
    let reply = inbox.respond(&object(json!({ "tab_id": id, "response": "approve" })), "r", &mut host);
    assert_eq!(reply["ok"], json!(false), "a working agent is not typed into");
    assert!(host.responses.is_empty());
}

#[test]
fn closed_terminal_keeps_the_request() {
    let mut host = FakeHost::new();
    host.terminals_open = false;
    let mut inbox = AgentInbox::new();
    let (tab, _) = waiting(&mut inbox, &mut host);
    let reply = inbox.respond(&object(json!({ "tab_id": tab.to_string(), "response": "approve" })), "r", &mut host);
    assert_eq!(reply["ok"], json!(false));
    assert_eq!(state(&inbox, tab), Some(State::NeedsInput));
}

#[test]
fn text_is_typed_into_an_idle_agent() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = host.tab();
    apply(&mut inbox, &host, tab, Event::new("stop"));

    let reply = inbox.respond(&object(json!({ "tab_id": tab.to_string(), "text": "also add tests" })), "r", &mut host);
    assert_eq!(reply["ok"], json!(true));
    assert_eq!(host.typed, vec![(tab, "also add tests".to_string())]);
    assert_eq!(state(&inbox, tab), Some(State::Working));

    let reply = inbox.respond(&object(json!({ "tab_id": tab.to_string(), "text": "  " })), "r", &mut host);
    assert_eq!(reply["ok"], json!(false));
    let reply = inbox.respond(&object(json!({ "tab_id": Id::new().to_string(), "text": "hi" })), "r", &mut host);
    assert_eq!(reply["ok"], json!(false), "no agent in that tab");

    let (asking, _) = waiting(&mut inbox, &mut host);
    let reply = inbox.respond(&object(json!({ "tab_id": asking.to_string(), "text": "hi" })), "r", &mut host);
    assert_eq!(reply["ok"], json!(false), "a permission prompt takes approve or deny");
    assert_eq!(host.typed.len(), 1);
    assert!(host.responses.is_empty());
}

#[test]
fn remote_items_list_waiting_agents_with_a_preview() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let (tab, _) = waiting(&mut inbox, &mut host);
    host.screens.insert(tab, "Allow Bash?\n  1. Yes   \n\n".to_string());
    let idle = host.tab();
    apply(&mut inbox, &host, idle, Event::new("prompt"));

    let items = inbox.remote_items(&host);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["tab_id"], json!(tab.to_string()));
    assert_eq!(items[0]["label"], json!("Claude — ws"));
    assert_eq!(items[0]["preview"], json!("Allow Bash?\n  1. Yes"));
    assert_eq!(items[0]["asks_question"], json!(false));
}

#[test]
fn preview_keeps_the_end_without_trailing_blanks() {
    let screen = (1..=30).map(|n| format!("line {n}   ")).collect::<Vec<_>>().join("\n") + "\n\n   \n";
    assert_eq!(AgentInbox::preview(&screen, 3), "line 28\nline 29\nline 30");
    assert_eq!(AgentInbox::preview("\n\n", AgentInbox::PREVIEW_LINES), "");
}

fn report<'a>(state: ProgramState, app: Option<&'a str>, message: Option<&'a str>) -> Option<ProgramReport<'a>> {
    Some(ProgramReport { state, app, message, question: false })
}

#[test]
fn program_status_maps_osc_7501_states() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = host.tab();

    inbox.handle_program_status(tab, report(ProgramState::Working, Some("my-agent"), None), &mut host);
    assert_eq!(state(&inbox, tab), Some(State::Working));
    assert_eq!(inbox.items[&tab].agent, "my-agent");
    assert!(host.signals.is_empty());

    inbox.handle_program_status(tab, report(ProgramState::Blocked, None, Some("pick one")), &mut host);
    assert_eq!(state(&inbox, tab), Some(State::NeedsInput));
    assert_eq!(inbox.items[&tab].agent, "my-agent", "no app keeps the known agent");
    assert_eq!(inbox.items[&tab].message.as_deref(), Some("pick one"));
    assert_eq!(host.signals.len(), 1);

    inbox.handle_program_status(tab, report(ProgramState::Blocked, None, None), &mut host);
    assert_eq!(host.signals.len(), 1, "a repeat does not signal twice");

    inbox.handle_program_status(tab, report(ProgramState::Done, None, None), &mut host);
    assert_eq!(state(&inbox, tab), Some(State::Done));
    assert!(inbox.items[&tab].needs_attention());
    assert_eq!(host.signals.len(), 2);

    inbox.handle_program_status(tab, report(ProgramState::Idle, None, None), &mut host);
    assert_eq!(state(&inbox, tab), Some(State::Done));
    assert!(!inbox.items[&tab].needs_attention(), "idle is done and seen");

    inbox.handle_program_status(tab, report(ProgramState::Error, None, Some("boom")), &mut host);
    assert_eq!(state(&inbox, tab), Some(State::Error));
    assert_eq!(host.signals.len(), 3);

    inbox.handle_program_status(tab, None, &mut host);
    assert_eq!(state(&inbox, tab), None, "clearing the last record drops the row");

    host.enabled = false;
    inbox.handle_program_status(tab, report(ProgramState::Working, None, None), &mut host);
    assert_eq!(state(&inbox, tab), None, "agents off ignores reports");
}

#[test]
fn program_status_without_app_or_row_is_a_generic_agent() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = host.tab();
    inbox.handle_program_status(tab, report(ProgramState::Idle, None, None), &mut host);
    assert_eq!(inbox.items[&tab].agent, "agent");
    assert!(!inbox.items[&tab].needs_attention());
}

#[test]
fn a_blocked_question_is_answered_in_its_tab() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = host.tab();
    let blocked = Some(ProgramReport {
        state: ProgramState::Blocked,
        app: Some("claude"),
        message: Some("trust this folder"),
        question: true,
    });
    inbox.handle_program_status(tab, blocked, &mut host);
    assert_eq!(state(&inbox, tab), Some(State::NeedsInput));
    assert!(inbox.items[&tab].asks_question);
    let reply = inbox.respond(&object(json!({ "tab_id": tab.to_string(), "response": "approve" })), "r", &mut host);
    assert_eq!(reply["ok"], json!(false), "{reply}");
    assert!(host.responses.is_empty(), "no key reaches the dialog");
}

/// Claude Code names itself "claude-code" in OSC 7501; the row must keep the
/// name the crew types messages for ("claude"), or they never arrive.
#[test]
fn program_status_app_aliases_become_the_agent_name() {
    let mut host = FakeHost::new();
    let mut inbox = AgentInbox::new();
    let tab = host.tab();
    inbox.handle_program_status(tab, report(ProgramState::Idle, Some("claude-code"), None), &mut host);
    assert_eq!(inbox.items[&tab].agent, "claude");
    let other = host.tab();
    inbox.handle_program_status(other, report(ProgramState::Idle, Some("my-tool"), None), &mut host);
    assert_eq!(inbox.items[&other].agent, "my-tool");
}
