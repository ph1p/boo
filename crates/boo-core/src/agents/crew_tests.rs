use super::*;
use crate::agents::fake::FakeHost;
use crate::agents::{Agents, Card, CardStart, CardState};

/// The inbox and the crew over a fake host, kept in step like the app does.
struct World {
    agents: Agents,
    host: FakeHost,
}

impl World {
    fn new() -> Self {
        Self { agents: Agents::new(), host: FakeHost::new() }
    }

    fn tab(&mut self) -> Id {
        self.host.tab()
    }

    /// Applies a hook event and lets the crew see the new inbox.
    fn apply(&mut self, tab: Id, event: Event) {
        let now = self.host.now();
        self.agents.inbox.apply(tab, event, now, &self.host);
        self.agents.sync(&mut self.host);
    }

    fn event(&mut self, name: &str, tab: Id) {
        self.apply(tab, Event::new(name));
    }

    fn link(&mut self, child: Id, parent: Id, name: &str) {
        self.agents.link(child, parent, name);
    }

    fn send(&mut self, to: Id, from: Option<Id>, text: &str) -> Delivery {
        self.agents.send(to, from, text, &mut self.host)
    }

    fn command(&mut self, cmd: &str, json: Value, caller: Option<Id>) -> Option<Value> {
        let json = match json {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        self.agents.handle_socket_command(cmd, &json, caller, &mut self.host)
    }

    fn label(&mut self, tab: Id) -> String {
        self.agents.crew.label(tab, &self.agents.inbox, &self.host)
    }

    fn name(&self, tab: Id) -> String {
        self.agents.crew.name(tab, &self.agents.inbox, &self.host)
    }

    fn state(&self, tab: Id) -> Option<State> {
        self.agents.inbox.items.get(&tab).map(|item| item.state)
    }

    fn typed_text(&self) -> Vec<&str> {
        self.host.typed.iter().map(|(_, text)| text.as_str()).collect()
    }

    fn check_starts(&mut self) {
        self.agents.check_starts(&mut self.host);
    }
}

#[test]
fn handles_resolve_by_number_handle_parent_and_uuid() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.link(child, parent, "fix-tests");
    let crew = &mut w.agents.crew;
    assert_eq!(crew.handle(parent), "t1");
    assert_eq!(crew.handle(child), "t2");
    assert_eq!(crew.resolve("t2", None), Some(child));
    assert_eq!(crew.resolve("T2", None), Some(child));
    assert_eq!(crew.resolve("2", None), Some(child));
    assert_eq!(crew.resolve("parent", Some(child)), Some(parent));
    assert_eq!(crew.resolve("parent", Some(parent)), None);
    assert_eq!(crew.resolve(&parent.to_string(), None), Some(parent));
    assert_eq!(crew.resolve(&parent.to_string().to_lowercase(), None), Some(parent));
    assert_eq!(crew.resolve("t9", None), None);
    assert_eq!(crew.children(parent), vec![child]);
    assert_eq!(w.label(child), "t2 fix-tests");
}

#[test]
fn envelope() {
    let text =
        AgentCrew::envelope(&[Message::new("t3 docs", Some("done"), "All good."), Message::new("user", None, "hi")]);
    assert_eq!(text, "<boo from=\"t3 docs\" state=\"done\">\nAll good.\n</boo>\n\n<boo from=\"user\">\nhi\n</boo>");
}

#[test]
fn queues_while_working_and_delivers_when_turn_ends() {
    let mut w = World::new();
    let target = w.tab();
    w.event("working", target);
    assert_eq!(w.send(target, None, "also lint"), Delivery::Queued);
    assert!(w.host.typed.is_empty(), "never types into a working agent");
    assert_eq!(w.agents.crew.outbox().get(&target).map(Vec::len), Some(1));

    w.apply(target, Event::new("permission").message("Bash?"));
    assert!(w.host.typed.is_empty(), "never types into a permission prompt");

    w.event("stop", target);
    assert_eq!(w.typed_text(), vec!["<boo from=\"user\">\nalso lint\n</boo>"]);
    assert!(!w.agents.crew.outbox().contains_key(&target));
    assert_eq!(w.state(target), Some(State::Working), "shows as working after delivery");
}

#[test]
fn delivers_right_away_to_an_idle_agent() {
    let mut w = World::new();
    let target = w.tab();
    w.event("stop", target);
    assert_eq!(w.send(target, None, "next"), Delivery::Delivered);
    assert_eq!(w.host.typed.len(), 1);
}

#[test]
fn a_draft_holds_a_message_until_it_is_sent_or_cleared() {
    let mut w = World::new();
    let target = w.tab();
    w.event("stop", target);
    w.host.drafts.insert(target);
    assert_eq!(w.send(target, None, "next"), Delivery::Queued);
    w.agents.sweep(&mut w.host);
    assert!(w.host.typed.is_empty());
    w.host.drafts.remove(&target);
    w.agents.sweep(&mut w.host);
    assert_eq!(w.host.typed.len(), 1);
}

#[test]
fn child_reports_done_with_its_reply_to_parent() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.event("stop", parent);
    w.link(child, parent, "docs");
    w.event("working", child);
    assert!(w.host.typed.is_empty(), "working is not reported");
    w.apply(child, Event::new("stop").reply("Docs updated."));
    assert_eq!(
        w.host.typed,
        vec![(parent, "<boo from=\"t2 docs\" state=\"done\">\nDocs updated.\n</boo>".to_string())]
    );
    assert!(!w.agents.inbox.items[&child].needs_attention(), "the parent read it; the user doesn't have to");
}

/// A session start lists the idle agent with a handle but reports nothing:
/// it has not finished a turn.
#[test]
fn a_starting_helper_is_listed_but_not_reported() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.event("stop", parent);
    w.link(child, parent, "docs");
    w.event("start", child);
    assert_eq!(w.state(child), Some(State::Done));
    let fields = w.agents.crew.fields(child, &w.agents.inbox, &w.host);
    assert_eq!(fields["handle"], json!("t2"));
    assert!(w.host.typed.is_empty());
    w.event("working", child);
    w.apply(child, Event::new("stop").reply("Docs updated."));
    assert_eq!(w.host.typed.len(), 1, "its first real turn still reports");
}

#[test]
fn child_question_is_reported_with_how_to_answer() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.event("stop", parent);
    w.link(child, parent, "docs");
    w.apply(child, Event::new("question").message("Which branch?"));
    assert_eq!(w.host.typed.len(), 1);
    assert!(w.host.typed[0].1.contains("state=\"needs-input\""));
    assert!(w.host.typed[0].1.contains("Which branch?\nAnswer with send_message to t2"));
}

#[test]
fn report_waits_while_parent_works() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.event("working", parent);
    w.link(child, parent, "docs");
    w.apply(child, Event::new("stop").reply("Done."));
    assert!(w.host.typed.is_empty());
    w.event("stop", parent);
    assert_eq!(w.host.typed.iter().map(|(tab, _)| *tab).collect::<Vec<_>>(), vec![parent]);
}

/// An agent that quit without a SessionEnd leaves its shell in the
/// foreground: a message for it is not typed into the shell, and its
/// parent learns it exited.
#[test]
fn a_message_for_an_agent_that_quit_is_not_typed_into_its_shell() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.host.foreground.insert(child, 100);
    w.host.dead.insert(100);
    w.event("stop", parent);
    w.link(child, parent, "docs");
    w.apply(child, Event::new("stop").reply("Done.").pid(100));
    w.event("stop", parent); // took the report, idle again
    w.host.typed.clear();

    w.host.foreground.insert(child, 99);
    assert_ne!(w.send(child, Some(parent), "next"), Delivery::Delivered);
    assert!(!w.host.typed.iter().any(|(tab, _)| *tab == child), "nothing typed into the shell");
    assert!(!w.agents.inbox.items.contains_key(&child));
    assert_eq!(w.typed_text().last(), Some(&"<boo from=\"t2 docs\" state=\"exited\">\nThe agent exited.\n</boo>"));
}

/// A suspended agent (or a program it runs in the foreground) is alive
/// but does not read the prompt: messages wait.
#[test]
fn messages_wait_while_the_agent_is_not_in_the_foreground() {
    let mut w = World::new();
    let target = w.tab();
    w.host.foreground.insert(target, 100);
    w.apply(target, Event::new("stop").pid(100));

    w.host.foreground.insert(target, 99);
    assert_eq!(w.send(target, None, "next"), Delivery::Queued);
    assert!(w.host.typed.is_empty());
    assert!(w.agents.inbox.items.contains_key(&target), "still listed");
}

#[test]
fn child_exit_is_reported() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.event("stop", parent);
    w.link(child, parent, "docs");
    w.event("working", child);
    w.event("end", child);
    assert_eq!(w.typed_text().last(), Some(&"<boo from=\"t2 docs\" state=\"exited\">\nThe agent exited.\n</boo>"));
}

#[test]
fn a_helper_that_exits_before_reporting_is_reported_once_its_shell_is_back() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.host.at_shell = Some(false);
    w.host.recent.insert(child, "zsh: command not found: claude\n".to_string());
    w.event("stop", parent);
    w.link(child, parent, "docs");
    assert!(w.agents.crew.wants_start_watch());

    w.check_starts();
    w.host.at_shell = Some(true);
    w.check_starts();
    w.check_starts();
    assert!(w.host.typed.is_empty(), "two checks at the shell are not enough");
    w.host.at_shell = Some(false);
    w.check_starts();
    w.host.at_shell = Some(true);
    w.check_starts();
    w.check_starts();
    assert!(w.host.typed.is_empty(), "a running program starts the count over");
    w.check_starts();
    assert_eq!(
        w.typed_text().last(),
        Some(
            &"<boo from=\"t2 docs\" state=\"exited\">\nThe agent exited before it reported to Boo; it may not have started.\nLast lines of its terminal:\nzsh: command not found: claude\n</boo>"
        )
    );
    assert_eq!(w.agents.crew.links().get(&child).map(|link| link.parent), Some(parent), "a later start still reports");

    w.check_starts();
    assert_eq!(w.host.typed.len(), 1, "reported once");
    assert!(!w.agents.crew.wants_start_watch());
}

#[test]
fn a_helper_that_reports_is_not_checked_again() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.host.at_shell = Some(true);
    w.event("stop", parent);
    w.link(child, parent, "docs");
    w.event("start", child);
    w.event("end", child);
    w.host.typed.clear();
    for _ in 0..AgentCrew::START_CHECKS {
        w.check_starts();
    }
    assert!(w.host.typed.is_empty(), "its exit was already reported by the inbox");
}

#[test]
fn a_closed_helper_is_not_reported_as_unstarted() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.host.at_shell = Some(true);
    w.event("stop", parent);
    w.link(child, parent, "docs");
    w.agents.tab_closed(child, &mut w.host);
    for _ in 0..AgentCrew::START_CHECKS {
        w.check_starts();
    }
    assert!(w.host.typed.is_empty());
    assert!(!w.agents.crew.links().contains_key(&child));
}

#[test]
fn scripts_are_never_typed_into_and_read_their_inbox() {
    let mut w = World::new();
    let script = w.tab();
    w.apply(script, Event::new("stop").agent("my-script"));
    assert_eq!(w.send(script, None, "hello"), Delivery::Queued);
    assert!(w.host.typed.is_empty());
    let reply = w.command("agent_messages", json!({}), Some(script)).unwrap();
    assert_eq!(reply["messages"][0]["text"], json!("hello"));
    assert!(!w.agents.crew.outbox().contains_key(&script), "reading clears the inbox");
}

#[test]
fn shell_tabs_without_an_agent_are_never_typed_into() {
    let mut w = World::new();
    let shell = w.tab();
    assert_eq!(w.send(shell, None, "rm -rf /"), Delivery::Queued);
    assert!(w.host.typed.is_empty());
}

#[test]
fn agent_send_refusals() {
    let mut w = World::new();
    let caller = w.tab();
    let other = w.tab();
    let send = |w: &mut World, json: Value| w.command("agent_send", json, Some(caller)).unwrap();
    let error = |reply: Value| reply["error"].as_str().map(str::to_string);
    assert_eq!(
        error(send(&mut w, json!({ "tab_id": caller.to_string(), "text": "x" }))).as_deref(),
        Some("that is your own tab")
    );
    assert_eq!(
        error(send(&mut w, json!({ "tab_id": other.to_string(), "text": "  " }))).as_deref(),
        Some("text is empty")
    );
    assert!(error(send(&mut w, json!({ "tab_id": Id::new().to_string(), "text": "x" }))).is_some(), "closed tab");
    assert!(error(send(&mut w, json!({ "text": "x" }))).is_some(), "missing target");
    let ok = send(&mut w, json!({ "tab_id": other.to_string(), "text": "x" }));
    assert_eq!(ok["ok"], json!(true));
    assert_eq!(ok["status"], json!("queued"));
    let crew = &mut w.agents.crew;
    assert_eq!(
        crew.handle_socket_command("agent_inbox", &Map::new(), Some(caller), &mut w.agents.inbox, &mut w.host),
        None
    );
}

#[test]
fn messages_between_two_agents_are_capped() {
    let mut w = World::new();
    let a = w.tab();
    let b = w.tab();
    let send = |w: &mut World, from: Id, to: Id| {
        w.command("agent_send", json!({ "tab_id": to.to_string(), "text": "x" }), Some(from)).unwrap()["ok"]
            == json!(true)
    };
    for i in 0..AgentCrew::MAX_MESSAGES {
        let (from, to) = if i % 2 == 0 { (a, b) } else { (b, a) };
        assert!(send(&mut w, from, to));
    }
    assert!(!send(&mut w, a, b), "both directions count toward one limit");
    let third = w.tab();
    assert!(send(&mut w, a, third), "other pairs are not affected");
    assert_eq!(w.send(b, None, "from the user"), Delivery::Queued, "the user is never capped");
    w.host.clock.set(w.host.clock.get() + AgentCrew::MESSAGE_WINDOW + 1.0);
    assert!(send(&mut w, a, b), "the limit resets after the window");
}

#[test]
fn helpers_close_with_the_tab_that_started_them() {
    let mut w = World::new();
    let parent = w.tab();
    let helper = w.tab();
    let other = w.tab();
    w.link(helper, parent, "docs");
    w.event("working", parent);
    w.event("working", helper);
    w.host.open.remove(&parent);
    w.agents.tab_closed(parent, &mut w.host);
    assert_eq!(w.host.closed, vec![helper]);
    assert!(!w.host.closed.contains(&other));
    assert!(!w.agents.crew.links().contains_key(&helper));
    w.event("end", helper);
    assert!(w.host.typed.is_empty(), "no exit report to a closed parent");
}

#[test]
fn agent_close_leaves_its_own_tab() {
    let mut w = World::new();
    let parent = w.tab();
    let helper = w.tab();
    w.link(helper, parent, "docs");
    let close = |w: &mut World, tab: Id, caller: Option<Id>| {
        w.command("agent_close", json!({ "tab_id": tab.to_string() }), caller).unwrap()["ok"].clone()
    };

    assert_eq!(close(&mut w, parent, Some(parent)), json!(false), "not its own tab");
    assert!(w.host.closed.is_empty());

    assert_eq!(close(&mut w, helper, Some(parent)), json!(true));
    assert_eq!(w.host.closed, vec![helper]);
    assert_eq!(close(&mut w, helper, Some(parent)), json!(false), "already closed");
    assert_eq!(close(&mut w, helper, None), json!(false));
}

/// The caller closed its helper itself, so no "exited" report wakes it.
#[test]
fn a_closed_helper_does_not_report_its_exit() {
    let mut w = World::new();
    let parent = w.tab();
    let helper = w.tab();
    w.event("stop", parent);
    w.link(helper, parent, "docs");
    w.event("working", helper);
    w.apply(helper, Event::new("stop").reply("Done."));
    w.event("stop", parent); // took the report, idle again
    w.host.typed.clear();

    let reply = w.command("agent_close", json!({ "tab_id": helper.to_string() }), Some(parent)).unwrap();
    assert_eq!(reply["ok"], json!(true));
    w.event("end", helper);
    w.agents.sync(&mut w.host);
    assert!(w.host.typed.is_empty(), "no exit report: {:?}", w.host.typed);
}

#[test]
fn agent_close_refuses_tabs_the_caller_did_not_start() {
    let mut w = World::new();
    let parent = w.tab();
    let stranger = w.tab();
    let helper = w.tab();
    let unlinked = w.tab();
    w.link(helper, parent, "docs");
    let close = |w: &mut World, tab: Id, caller: Id| {
        w.command("agent_close", json!({ "tab_id": tab.to_string() }), Some(caller)).unwrap()
    };

    let reply = close(&mut w, helper, stranger);
    assert_eq!(reply["ok"], json!(false));
    assert!(reply["error"].as_str().unwrap().contains("not started by you"));
    assert_eq!(close(&mut w, unlinked, parent)["ok"], json!(false), "a tab nobody started");
    assert!(w.host.closed.is_empty());
    assert_eq!(close(&mut w, helper, parent)["ok"], json!(true));
}

#[test]
fn helpers_close_when_the_parent_agent_leaves_the_inbox() {
    let mut w = World::new();
    let parent = w.tab();
    let helper = w.tab();
    w.link(helper, parent, "docs");
    w.event("working", parent);
    w.host.open.remove(&parent);
    w.event("end", parent);
    assert_eq!(w.host.closed, vec![helper]);
}

#[test]
fn helpers_stay_when_the_parent_agent_exits_but_its_tab_stays() {
    let mut w = World::new();
    let parent = w.tab();
    let helper = w.tab();
    w.link(helper, parent, "docs");
    w.event("working", parent);
    w.event("end", parent);
    assert!(w.host.closed.is_empty());
    assert!(w.agents.crew.links().contains_key(&helper));
}

#[test]
fn long_reports_are_truncated() {
    let long = "a".repeat(AgentCrew::MAX_REPORT_LENGTH + 10);
    let trimmed = AgentCrew::trimmed(&long);
    assert!(trimmed.starts_with(&"a".repeat(AgentCrew::MAX_REPORT_LENGTH)));
    assert!(trimmed.ends_with("read_pane shows the rest)"));
    assert_eq!(AgentCrew::trimmed("  short \n"), "short");
}

#[test]
fn names_drop_status_glyphs() {
    assert_eq!(AgentCrew::display_name("✳ Boo hi4 handle"), "Boo hi4 handle");
    assert_eq!(AgentCrew::display_name("⠋ 2nd pass"), "2nd pass");
    assert_eq!(AgentCrew::display_name("docs"), "docs");
}

#[test]
fn a_launch_command_line_is_no_name() {
    assert!(AgentCrew::is_launch_line("claude --resume 7336e729-b244", "claude"));
    assert!(AgentCrew::is_launch_line("/opt/bin/codex \"fix it\"", "codex"));
    assert!(AgentCrew::is_launch_line("claude", "claude"));
    assert!(!AgentCrew::is_launch_line("Claude improvements", "claude"));
    assert!(!AgentCrew::is_launch_line("fix the notification title", "claude"));
}

#[test]
fn a_wait_collected_report_is_not_typed_again() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.link(child, parent, "poem");
    w.event("prompt", parent); // the parent runs `boo wait`
    w.event("working", child);
    w.apply(child, Event::new("stop").reply("Owls."));
    w.send(parent, Some(child), "also: a note");
    assert_eq!(w.agents.crew.outbox().get(&parent).map(Vec::len), Some(2));
    let reply = w.command("agent_collected", json!({ "tab_id": child.to_string() }), Some(parent)).unwrap();
    assert_eq!(reply["dropped"], json!(1));
    assert!(!w.agents.inbox.items[&child].needs_attention(), "collected answers don't wait for the user");
    w.event("stop", parent);
    assert_eq!(
        w.typed_text(),
        vec!["<boo from=\"t2 poem\">\nalso: a note\n</boo>"],
        "only the message sent on purpose"
    );
}

#[test]
fn helper_names_are_the_first_sentence_cut_at_a_word() {
    let short = |prompt: &str| AgentCrew::short_name(prompt, AgentCrew::SHORT_NAME_LIMIT);
    assert_eq!(
        short("Write a two-line poem about owls. Reply with only the poem."),
        "Write a two-line poem about owls"
    );
    assert_eq!(short("Fix the bug in add() in calc.py. Commit it."), "Fix the bug in add() in calc.py");
    assert_eq!(
        short("Write a long letter to every owl in the forest about the night"),
        "Write a long letter to every owl in the…"
    );
    assert_eq!(short("Review AgentCrew.swift\nthen the tests"), "Review AgentCrew.swift");
    assert_eq!(short(&"x".repeat(50)), "x".repeat(40) + "…");
}

/// A plain shell that sends a message reads "shell", not its last command.
#[test]
fn names_follow_the_link_and_shells_read_shell() {
    let mut w = World::new();
    let parent = w.tab();
    let shell = w.tab();
    let agent = w.tab();
    w.event("working", agent);
    assert_eq!(w.name(shell), "shell");
    assert_eq!(w.name(agent), "tab");
    assert_eq!(w.name(Id::new()), "", "a tab in no window has no name");
    w.link(agent, parent, "reviewer");
    assert_eq!(w.name(agent), "reviewer");
    let label = w.label(shell);
    assert_eq!(label, format!("t{} shell", w.agents.crew.handles()[&shell]));
}

#[test]
fn agent_inbox_rows_carry_crew_fields() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.link(child, parent, "docs");
    w.event("working", parent);
    w.event("working", child);
    w.send(child, None, "later");
    let reply = w.command("agent_inbox", json!({}), None).unwrap();
    let rows = reply["items"].as_array().unwrap();
    let row = |tab: Id| rows.iter().find(|row| row["tab_id"] == json!(tab.to_string())).unwrap().clone();
    assert_eq!(row(parent)["handle"], json!("t1"));
    assert_eq!(row(parent)["children"], json!(["t2"]));
    assert_eq!(row(child)["parent"], json!("t1"));
    assert_eq!(row(child)["name"], json!("docs"));
    assert_eq!(row(child)["queued"], json!(1));
}

#[test]
fn a_quiet_turn_end_waits_for_its_reply() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    w.event("stop", parent);
    w.link(child, parent, "docs");
    w.event("working", child);
    // Claude Code: OSC 7501 done without text, then the hook with the reply.
    w.event("done", child);
    assert!(w.host.typed.is_empty());
    w.apply(child, Event::new("stop").reply("Spec written."));
    let typed = w.typed_text();
    assert_eq!(typed.len(), 1);
    assert!(typed[0].contains("Spec written."));
    // Nothing more once the grace passes.
    w.host.clock.set(w.host.clock.get() + AgentCrew::QUIET_DONE_GRACE + 1.0);
    w.agents.sweep(&mut w.host);
    assert_eq!(w.host.typed.len(), 1);
}

#[test]
fn a_quiet_turn_end_reports_after_the_grace_unless_work_resumed() {
    let mut w = World::new();
    let parent = w.tab();
    let child = w.tab();
    let other = w.tab();
    w.event("stop", parent);
    w.link(child, parent, "docs");
    w.link(other, parent, "tests");
    for tab in [child, other] {
        w.event("working", tab);
        w.event("done", tab);
    }
    w.event("working", other);
    w.agents.sweep(&mut w.host);
    assert!(w.host.typed.is_empty(), "within the grace");
    w.host.clock.set(w.host.clock.get() + AgentCrew::QUIET_DONE_GRACE + 1.0);
    w.agents.sweep(&mut w.host);
    let typed = w.typed_text();
    assert_eq!(typed.len(), 1, "only the agent still done: {typed:?}");
    assert!(typed[0].contains("Finished its turn.") && typed[0].contains("docs"));
}

/// A member's `card` command works on its lead's board, and the inbox reply
/// carries the board for the UI; closing the lead drops it.
#[test]
fn a_member_uses_its_leads_board() {
    let mut w = World::new();
    let (lead, member) = (w.tab(), w.tab());
    w.link(member, lead, "api");
    let added = w.command("card", json!({ "op": "add", "title": "api" }), Some(lead)).unwrap();
    assert_eq!(added["id"], json!(1));
    let done = w.command("card", json!({ "op": "done", "id": "#1" }), Some(member)).unwrap();
    assert_eq!(done["state"], json!("done"));
    assert_eq!(done["complete"], json!(true));
    let inbox = w.command("agent_inbox", json!({}), Some(lead)).unwrap();
    let board = &inbox["boards"][0];
    assert_eq!(board["lead"], json!(lead.to_string()));
    assert_eq!(board["cards"][0]["member"], json!(member));
    assert!(w.command("card", json!({ "op": "list" }), None).unwrap()["ok"] == json!(false));
    w.agents.tab_closed(lead, &mut w.host);
    assert!(w.agents.boards.is_empty());
}

/// A lead with a board of `titles` and one member, `t2 api`, that holds
/// card 1.
fn crew_with_board(titles: &[&str]) -> (World, Id, Id) {
    let mut w = World::new();
    let (lead, member) = (w.tab(), w.tab());
    w.event("stop", lead);
    w.link(member, lead, "api");
    for title in titles {
        w.command("card", json!({ "op": "add", "title": title }), Some(lead)).unwrap();
    }
    let taken = w.command("card", json!({ "op": "take", "id": 1 }), Some(member)).unwrap();
    assert_eq!(taken["state"], json!("doing"));
    w.event("working", member);
    (w, lead, member)
}

fn card(w: &World, lead: Id, id: u32) -> Card {
    w.agents.boards.get(lead).and_then(|board| board.card(id)).cloned().expect("the card")
}

/// `DONE #n` closes the card and wakes nobody; the last card wakes the
/// lead once, from the board.
#[test]
fn a_done_line_closes_the_card_and_the_last_one_wakes_the_lead() {
    let (mut w, lead, member) = crew_with_board(&["api", "docs"]);
    w.apply(member, Event::new("stop").reply("Built the API.\n\n**DONE #1**"));
    assert!(w.host.typed.is_empty(), "nobody is woken: {:?}", w.typed_text());
    assert!(w.agents.crew.outbox().get(&lead).is_none_or(Vec::is_empty));
    let api = card(&w, lead, 1);
    assert_eq!(api.state, CardState::Done);
    assert!(api.note.as_deref().unwrap().starts_with("Built the API."), "the report is kept on the card");

    w.command("card", json!({ "op": "take", "id": 2 }), Some(member)).unwrap();
    w.event("working", member);
    w.apply(member, Event::new("stop").reply("DONE #2"));
    assert_eq!(
        w.typed_text(),
        vec![
            "<boo from=\"board\" state=\"done\">\nEvery card on the board is done:\n#1 api\n#2 docs\n\
             boo card show <n> prints a card's report.\n</boo>"
        ]
    );
}

#[test]
fn blocked_and_question_lines_wake_the_lead() {
    let (mut w, lead, member) = crew_with_board(&["api", "docs"]);
    w.apply(member, Event::new("stop").reply("Tried.\nBLOCKED #1: the API key is missing"));
    assert_eq!(
        w.typed_text(),
        vec!["<boo from=\"t2 api\" state=\"done\">\nTried.\nBLOCKED #1: the API key is missing\n</boo>"]
    );
    let api = card(&w, lead, 1);
    assert_eq!(api.state, CardState::Blocked);
    assert_eq!(api.note.as_deref(), Some("the API key is missing"));

    w.event("stop", lead);
    w.command("card", json!({ "op": "take", "id": 2 }), Some(member)).unwrap();
    w.event("working", member);
    w.apply(member, Event::new("stop").reply("QUESTION #2 which port?"));
    assert_eq!(w.host.typed.len(), 2);
    let docs = card(&w, lead, 2);
    assert_eq!(docs.state, CardState::Question);
    assert_eq!(docs.note.as_deref(), Some("which port?"));
}

#[test]
fn an_accept_card_goes_to_review_and_wakes_the_lead() {
    let mut w = World::new();
    let (lead, member) = (w.tab(), w.tab());
    w.event("stop", lead);
    w.link(member, lead, "api");
    w.command("card", json!({ "op": "add", "title": "api", "accept": true }), Some(lead)).unwrap();
    w.command("card", json!({ "op": "take", "id": "#1" }), Some(member)).unwrap();
    w.event("working", member);
    w.apply(member, Event::new("stop").reply("DONE #1"));
    assert_eq!(card(&w, lead, 1).state, CardState::Review);
    assert_eq!(w.host.typed.len(), 1, "the lead checks it");
}

/// Without a card line, or with one about a card the member does not hold,
/// the report goes to the lead as before and the board stays.
#[test]
fn a_report_without_a_card_line_passes_unchanged() {
    let (mut w, lead, member) = crew_with_board(&["api", "docs"]);
    w.apply(member, Event::new("stop").reply("DONE #2"));
    assert_eq!(w.typed_text(), vec!["<boo from=\"t2 api\" state=\"done\">\nDONE #2\n</boo>"]);
    assert_eq!(card(&w, lead, 1).state, CardState::Doing);
    assert_eq!(card(&w, lead, 2).state, CardState::Todo);

    w.event("stop", lead);
    w.event("working", member);
    w.apply(member, Event::new("stop").reply("I will write DONE #1 when the tests pass."));
    assert_eq!(w.host.typed.len(), 2, "the line starts with the word");
    w.event("stop", lead);
    w.event("working", member);
    w.apply(member, Event::new("stop").reply("Halfway there."));
    assert_eq!(w.host.typed.len(), 3);
    assert_eq!(card(&w, lead, 1).state, CardState::Doing);
}

/// A member that exits with a card in progress blocks it, and the lead
/// hears it; closing its tab keeps the card blocked.
#[test]
fn an_exit_blocks_the_members_card() {
    let (mut w, lead, member) = crew_with_board(&["api"]);
    w.event("end", member);
    assert_eq!(w.typed_text(), vec!["<boo from=\"t2 api\" state=\"exited\">\nThe agent exited.\n</boo>"]);
    let api = card(&w, lead, 1);
    assert_eq!(api.state, CardState::Blocked);
    assert_eq!(api.note.as_deref(), Some("The agent exited."));
    w.agents.tab_closed(member, &mut w.host);
    let api = card(&w, lead, 1);
    assert_eq!((api.state, api.member), (CardState::Blocked, None));
}

#[test]
fn an_error_blocks_the_members_card() {
    let (mut w, lead, member) = crew_with_board(&["api"]);
    w.apply(member, Event::new("error").message("rate limited"));
    assert_eq!(card(&w, lead, 1).state, CardState::Blocked);
    assert_eq!(card(&w, lead, 1).note.as_deref(), Some("Stopped: rate limited"));
    assert_eq!(w.host.typed.len(), 1);
}

fn lead_with_cards(cards: &[Value]) -> (World, Id) {
    let mut w = World::new();
    let lead = w.tab();
    w.event("stop", lead);
    for card in cards {
        let mut card = card.clone();
        card["op"] = json!("add");
        w.command("card", card, Some(lead)).unwrap();
    }
    (w, lead)
}

fn board_work(w: &mut World) -> Vec<CardStart> {
    w.agents.board_work(&mut w.host)
}

/// What the app does with a start: a tab linked to the lead, the card taken.
fn start_member(w: &mut World, start: &CardStart) -> Id {
    let member = w.tab();
    w.link(member, start.lead, &start.owner);
    w.agents.card_started(start.lead, start.card, Ok(member));
    member
}

/// Ready cards start one member per owner; a card waits for the cards
/// before it, and a second card of a busy owner waits for its report.
#[test]
fn ready_cards_start_their_members_and_wait_for_the_cards_before() {
    let (mut w, lead) = lead_with_cards(&[
        json!({ "title": "api", "owner": "backend", "criteria": "tests pass" }),
        json!({ "title": "docs", "owner": "writer", "after": [1] }),
        json!({ "title": "client", "owner": "backend" }),
    ]);
    let starts = board_work(&mut w);
    assert_eq!(starts.len(), 1, "one member per owner: {:?}", starts.iter().map(|s| s.card).collect::<Vec<_>>());
    assert_eq!((starts[0].card, starts[0].owner.as_str()), (1, "backend"));
    assert!(starts[0].prompt.starts_with("Card #1 of your crew's board: api\nDone when: tests pass"));
    assert!(starts[0].prompt.ends_with("DONE #1, BLOCKED #1 <reason> or QUESTION #1 <question>."));
    let backend = start_member(&mut w, &starts[0]);
    assert_eq!(card(&w, lead, 1).state, CardState::Doing);
    assert!(board_work(&mut w).is_empty(), "a starting member is busy, not started twice");

    w.event("working", backend);
    w.apply(backend, Event::new("stop").reply("Built it.\nDONE #1"));
    let starts = board_work(&mut w);
    assert_eq!(starts.iter().map(|start| start.card).collect::<Vec<_>>(), vec![2]);
    assert!(starts[0].prompt.contains("The cards before it reported:\n#1 api: Built it."), "{}", starts[0].prompt);
    let client = card(&w, lead, 3);
    assert_eq!((client.state, client.member), (CardState::Doing, Some(backend)), "the idle member gets its next card");
    assert!(
        w.typed_text().iter().any(|text| text.contains("Card #3 of your crew's board: client")),
        "{:?}",
        w.typed_text()
    );
}

/// A board starts no more members than its limit.
#[test]
fn a_board_starts_no_more_members_than_its_limit() {
    let (mut w, lead) =
        lead_with_cards(&[json!({ "title": "a", "owner": "one" }), json!({ "title": "b", "owner": "two" })]);
    w.command("card", json!({ "op": "limit", "max_members": 1 }), Some(lead)).unwrap();
    let starts = board_work(&mut w);
    assert_eq!(starts.iter().map(|start| start.card).collect::<Vec<_>>(), vec![1]);
    start_member(&mut w, &starts[0]);
    assert!(board_work(&mut w).is_empty());
}

/// An owner that is a handle names a running agent: it gets the card, no
/// new member starts.
#[test]
fn an_owner_handle_hands_the_card_to_that_agent() {
    let (mut w, lead) = lead_with_cards(&[]);
    let helper = w.tab();
    w.link(helper, lead, "helper");
    w.event("stop", helper);
    let handle = w.agents.crew.handle(helper);
    w.command("card", json!({ "op": "add", "title": "review", "owner": handle }), Some(lead)).unwrap();
    assert!(board_work(&mut w).is_empty());
    assert_eq!(card(&w, lead, 1).member, Some(helper));
    assert!(w.typed_text().iter().any(|text| text.contains("Card #1")), "{:?}", w.typed_text());
}

/// A member Boo could not open blocks its card with the reason.
#[test]
fn a_member_that_cannot_start_blocks_its_card() {
    let (mut w, lead) = lead_with_cards(&[json!({ "title": "api", "owner": "backend" })]);
    let starts = board_work(&mut w);
    w.agents.card_started(lead, starts[0].card, Err("no window".into()));
    let api = card(&w, lead, 1);
    assert_eq!(api.state, CardState::Blocked);
    assert_eq!(api.note.as_deref(), Some("Boo could not start its member: no window"));
    assert!(board_work(&mut w).is_empty(), "a blocked card waits for the lead");
}

/// Once every card is done, the board closes its members.
#[test]
fn a_finished_board_closes_its_members() {
    let (mut w, lead) = lead_with_cards(&[json!({ "title": "api", "owner": "backend" })]);
    let starts = board_work(&mut w);
    let backend = start_member(&mut w, &starts[0]);
    w.event("working", backend);
    w.apply(backend, Event::new("stop").reply("DONE #1"));
    assert!(board_work(&mut w).is_empty());
    assert!(w.host.closed.contains(&backend));
    assert_eq!(card(&w, lead, 1).member, None);
    assert!(w.typed_text().iter().any(|text| text.contains("Every card on the board is done")));
}
