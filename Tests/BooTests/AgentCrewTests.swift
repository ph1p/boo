import XCTest

@testable import Boo

@MainActor
final class AgentCrewTests: XCTestCase {
    private var inbox: AgentInbox!
    private var crew: AgentCrew!
    private var typed: [(UUID, String)] = []
    private var events: [(String, [String: Any])] = []
    private var open: Set<UUID> = []
    private var scripts: Set<UUID> = []
    private var tasks: [UUID: String] = [:]
    private var orchestrator: UUID?
    private var closed: [UUID] = []

    override func setUp() async throws {
        try await super.setUp()
        inbox = AgentInbox()
        inbox.locate = { _ in nil }
        crew = AgentCrew()
        typed = []
        events = []
        open = []
        scripts = []
        tasks = [:]
        orchestrator = nil
        closed = []
        crew.closeTab = { [unowned self] in
            closed.append($0)
            open.remove($0)
        }
        crew.state = { [unowned self] in inbox.items[$0]?.state }
        crew.title = { [unowned self] in open.contains($0) ? "tab" : nil }
        crew.taskName = { [unowned self] in tasks[$0] }
        crew.isOrchestrator = { [unowned self] in $0 == orchestrator }
        crew.acceptsTyping = { [unowned self] in inbox.items[$0] != nil && !scripts.contains($0) }
        crew.deliver = { [unowned self] tab, text in
            guard open.contains(tab) else { return false }
            typed.append((tab, text))
            return true
        }
        crew.didDeliver = { [unowned self] tab in inbox.apply(event: "working", tabID: tab) }
        crew.postEvent = { [unowned self] name, payload in events.append((name, payload)) }
        crew.schedule = { work in work() }
        crew.markSeen = { [unowned self] in inbox.markSeen(tabID: $0) }
        crew.presence = { [unowned self] in inbox.presence(of: $0) }
        crew.agentGone = { [unowned self] in
            inbox.remove(tabID: $0)
            crew.inboxChanged(inbox.items)
        }
    }

    private func tab() -> UUID {
        let id = UUID()
        open.insert(id)
        return id
    }

    /// Applies a hook event and lets the crew see the new inbox.
    private func event(_ name: String, _ tab: UUID, message: String? = nil, reply: String? = nil) {
        inbox.apply(event: name, tabID: tab, message: message, reply: reply)
        crew.inboxChanged(inbox.items)
    }

    func testHandlesResolveByNumberHandleParentAndUUID() {
        let parent = tab()
        let child = tab()
        crew.link(child: child, parent: parent, name: "fix-tests")
        XCTAssertEqual(crew.handle(for: parent), "t1")
        XCTAssertEqual(crew.handle(for: child), "t2")
        XCTAssertEqual(crew.resolve("t2", caller: nil), child)
        XCTAssertEqual(crew.resolve("T2", caller: nil), child)
        XCTAssertEqual(crew.resolve("2", caller: nil), child)
        XCTAssertEqual(crew.resolve("parent", caller: child), parent)
        XCTAssertNil(crew.resolve("parent", caller: parent))
        XCTAssertEqual(crew.resolve(parent.uuidString, caller: nil), parent)
        XCTAssertNil(crew.resolve("t9", caller: nil))
        XCTAssertEqual(crew.label(for: child), "t2 fix-tests")
        XCTAssertEqual(crew.children(of: parent), [child])
    }

    func testEnvelope() {
        let text = AgentCrew.envelope([
            .init(from: "t3 docs", state: "done", text: "All good."),
            .init(from: "user", state: nil, text: "hi")
        ])
        XCTAssertEqual(
            text, "<boo from=\"t3 docs\" state=\"done\">\nAll good.\n</boo>\n\n<boo from=\"user\">\nhi\n</boo>")
    }

    func testQueuesWhileWorkingAndDeliversWhenTurnEnds() {
        let target = tab()
        event("working", target)
        XCTAssertEqual(crew.send(to: target, from: nil, text: "also lint"), .queued)
        XCTAssertTrue(typed.isEmpty, "never types into a working agent")
        XCTAssertEqual(crew.outbox[target]?.count, 1)

        event("permission", target, message: "Bash?")
        XCTAssertTrue(typed.isEmpty, "never types into a permission prompt")

        event("stop", target)
        XCTAssertEqual(typed.count, 1)
        XCTAssertEqual(typed.first?.1, "<boo from=\"user\">\nalso lint\n</boo>")
        XCTAssertNil(crew.outbox[target])
        XCTAssertEqual(inbox.items[target]?.state, .working, "shows as working after delivery")
    }

    func testDeliversRightAwayToIdleAgent() {
        let target = tab()
        event("stop", target)
        XCTAssertEqual(crew.send(to: target, from: nil, text: "next"), .delivered)
        XCTAssertEqual(typed.count, 1)
    }

    func testChildReportsDoneWithItsReplyToParent() {
        let parent = tab()
        let child = tab()
        event("stop", parent)
        crew.link(child: child, parent: parent, name: "docs")
        event("working", child)
        XCTAssertTrue(typed.isEmpty, "working is not reported")
        event("stop", child, reply: "Docs updated.")
        XCTAssertEqual(typed.count, 1)
        XCTAssertEqual(typed.first?.0, parent)
        XCTAssertEqual(typed.first?.1, "<boo from=\"t2 docs\" state=\"done\">\nDocs updated.\n</boo>")
        XCTAssertFalse(inbox.items[child]?.needsAttention ?? true, "the parent read it; the user doesn't have to")
    }

    /// A session start lists the idle agent with a handle but reports nothing:
    /// it has not finished a turn.
    func testAStartingHelperIsListedButNotReported() {
        let parent = tab()
        let child = tab()
        event("stop", parent)
        crew.link(child: child, parent: parent, name: "docs")
        event("start", child)
        XCTAssertEqual(inbox.items[child]?.state, .done)
        XCTAssertEqual(crew.fields(for: child)["handle"] as? String, "t2")
        XCTAssertTrue(typed.isEmpty)
        event("working", child)
        event("stop", child, reply: "Docs updated.")
        XCTAssertEqual(typed.count, 1, "its first real turn still reports")
    }

    func testChildQuestionIsReportedWithHowToAnswer() {
        let parent = tab()
        let child = tab()
        event("stop", parent)
        crew.link(child: child, parent: parent, name: "docs")
        event("question", child, message: "Which branch?")
        XCTAssertEqual(typed.count, 1)
        XCTAssertTrue(typed[0].1.contains("state=\"needs-input\""))
        XCTAssertTrue(typed[0].1.contains("Which branch?\nAnswer with send_message to t2"))
    }

    func testReportWaitsWhileParentWorks() {
        let parent = tab()
        let child = tab()
        event("working", parent)
        crew.link(child: child, parent: parent, name: "docs")
        event("stop", child, reply: "Done.")
        XCTAssertTrue(typed.isEmpty)
        event("stop", parent)
        XCTAssertEqual(typed.map(\.0), [parent])
    }

    /// An agent that quit without a SessionEnd leaves its shell in the
    /// foreground: a message for it is not typed into the shell, and its
    /// parent learns it exited.
    func testAMessageForAnAgentThatQuitIsNotTypedIntoItsShell() {
        let parent = tab()
        let child = tab()
        var foreground: [UUID: pid_t] = [child: 100]
        inbox.foregroundPID = { foreground[$0] }
        inbox.isAlive = { $0 != 100 }
        event("stop", parent)
        crew.link(child: child, parent: parent, name: "docs")
        inbox.apply(event: "stop", tabID: child, reply: "Done.", pid: 100)
        crew.inboxChanged(inbox.items)
        event("stop", parent)  // took the report, idle again
        typed = []

        foreground[child] = 99
        XCTAssertNotEqual(crew.send(to: child, from: parent, text: "next"), .delivered)
        XCTAssertFalse(typed.contains { $0.0 == child }, "nothing typed into the shell")
        XCTAssertNil(inbox.items[child])
        XCTAssertEqual(typed.last?.1, "<boo from=\"t2 docs\" state=\"exited\">\nThe agent exited.\n</boo>")
    }

    /// A suspended agent (or a program it runs in the foreground) is alive
    /// but does not read the prompt: messages wait.
    func testMessagesWaitWhileTheAgentIsNotInTheForeground() {
        let target = tab()
        var foreground: pid_t = 100
        inbox.foregroundPID = { _ in foreground }
        inbox.isAlive = { _ in true }
        inbox.apply(event: "stop", tabID: target, pid: 100)
        crew.inboxChanged(inbox.items)

        foreground = 99
        XCTAssertEqual(crew.send(to: target, from: nil, text: "next"), .queued)
        XCTAssertTrue(typed.isEmpty)
        XCTAssertNotNil(inbox.items[target], "still listed")
    }

    func testChildExitIsReported() {
        let parent = tab()
        let child = tab()
        event("stop", parent)
        crew.link(child: child, parent: parent, name: "docs")
        event("working", child)
        event("end", child)
        XCTAssertEqual(typed.last?.1, "<boo from=\"t2 docs\" state=\"exited\">\nThe agent exited.\n</boo>")
    }

    func testAHelperThatExitsBeforeReportingIsReportedOnceItsShellIsBack() {
        let parent = tab()
        let child = tab()
        var shell = false
        crew.atShell = { _ in shell }
        crew.screenTail = { _ in "zsh: command not found: claude\n" }
        event("stop", parent)
        crew.link(child: child, parent: parent, name: "docs")

        crew.checkStarts()
        shell = true
        crew.checkStarts()
        crew.checkStarts()
        XCTAssertTrue(typed.isEmpty, "two checks at the shell are not enough")
        shell = false
        crew.checkStarts()
        shell = true
        crew.checkStarts()
        crew.checkStarts()
        XCTAssertTrue(typed.isEmpty, "a running program starts the count over")
        crew.checkStarts()
        XCTAssertEqual(
            typed.last?.1,
            "<boo from=\"t2 docs\" state=\"exited\">\nThe agent exited before it reported to Boo; it may not have started.\n"
                + "Last lines of its terminal:\nzsh: command not found: claude\n</boo>")
        XCTAssertEqual(crew.links[child]?.parent, parent, "a later start still reports")

        crew.checkStarts()
        XCTAssertEqual(typed.count, 1, "reported once")
    }

    func testAHelperThatReportsIsNotCheckedAgain() {
        let parent = tab()
        let child = tab()
        crew.atShell = { _ in true }
        event("stop", parent)
        crew.link(child: child, parent: parent, name: "docs")
        event("start", child)
        event("end", child)
        typed = []
        for _ in 0..<AgentCrew.startChecks { crew.checkStarts() }
        XCTAssertTrue(typed.isEmpty, "its exit was already reported by the inbox")
    }

    func testAClosedHelperIsNotReportedAsUnstarted() {
        let parent = tab()
        let child = tab()
        crew.atShell = { _ in true }
        event("stop", parent)
        crew.link(child: child, parent: parent, name: "docs")
        crew.tabClosed(child)
        for _ in 0..<AgentCrew.startChecks { crew.checkStarts() }
        XCTAssertTrue(typed.isEmpty)
        XCTAssertNil(crew.links[child])
    }

    func testOrchestratorGetsAnEventInsteadOfTyping() {
        let parent = tab()
        orchestrator = parent
        let child = tab()
        crew.link(child: child, parent: parent, name: "docs")
        event("stop", child, reply: "Done.")
        XCTAssertTrue(typed.isEmpty)
        XCTAssertEqual(events.first?.0, "agent_message")
        XCTAssertEqual(events.first?.1["from"] as? String, "t2 docs")
        XCTAssertEqual(events.first?.1["state"] as? String, "done")
    }

    func testScriptsAreNeverTypedIntoAndReadTheirInbox() {
        let script = tab()
        scripts.insert(script)
        event("stop", script)
        XCTAssertEqual(crew.send(to: script, from: nil, text: "hello"), .queued)
        XCTAssertTrue(typed.isEmpty)
        let reply = crew.handleSocketCommand(cmd: "agent_messages", json: [:], caller: script)
        let messages = reply?["messages"] as? [[String: Any]]
        XCTAssertEqual(messages?.first?["text"] as? String, "hello")
        XCTAssertNil(crew.outbox[script], "reading clears the inbox")
    }

    func testShellTabsWithoutAgentAreNeverTypedInto() {
        let shell = tab()
        XCTAssertEqual(crew.send(to: shell, from: nil, text: "rm -rf /"), .queued)
        XCTAssertTrue(typed.isEmpty)
    }

    func testAgentSendRefusals() {
        let caller = tab()
        let other = tab()
        func send(_ json: [String: Any]) -> String? {
            crew.handleSocketCommand(cmd: "agent_send", json: json, caller: caller)?["error"] as? String
        }
        XCTAssertEqual(send(["tab_id": caller.uuidString, "text": "x"]), "that is your own tab")
        XCTAssertEqual(send(["tab_id": other.uuidString, "text": "  "]), "text is empty")
        XCTAssertNotNil(send(["tab_id": UUID().uuidString, "text": "x"]), "closed tab")
        XCTAssertNotNil(send(["text": "x"]), "missing target")
        let ok = crew.handleSocketCommand(
            cmd: "agent_send", json: ["tab_id": other.uuidString, "text": "x"], caller: caller)
        XCTAssertEqual(ok?["ok"] as? Bool, true)
        XCTAssertEqual(ok?["status"] as? String, "queued")
        XCTAssertNil(crew.handleSocketCommand(cmd: "agent_inbox", json: [:], caller: caller))
    }

    func testMessagesBetweenTwoAgentsAreCapped() {
        let a = tab()
        let b = tab()
        var clock = Date(timeIntervalSince1970: 0)
        crew.now = { clock }
        func send(_ from: UUID, _ to: UUID) -> Bool {
            crew.handleSocketCommand(cmd: "agent_send", json: ["tab_id": to.uuidString, "text": "x"], caller: from)?[
                "ok"]
                as? Bool == true
        }
        for i in 0..<AgentCrew.maxMessages {
            XCTAssertTrue(send(i.isMultiple(of: 2) ? a : b, i.isMultiple(of: 2) ? b : a))
        }
        XCTAssertFalse(send(a, b), "both directions count toward one limit")
        XCTAssertTrue(send(a, tab()), "other pairs are not affected")
        XCTAssertEqual(crew.send(to: b, from: nil, text: "from the user"), .queued, "the user is never capped")
        clock = clock.addingTimeInterval(AgentCrew.messageWindow + 1)
        XCTAssertTrue(send(a, b), "the limit resets after the window")
    }

    func testHelpersCloseWithTheTabThatStartedThem() {
        let parent = tab()
        let helper = tab()
        let other = tab()
        crew.link(child: helper, parent: parent, name: "docs")
        event("working", parent)
        event("working", helper)
        open.remove(parent)
        crew.tabClosed(parent)
        XCTAssertEqual(closed, [helper])
        XCTAssertFalse(closed.contains(other))
        XCTAssertNil(crew.links[helper])
        event("end", helper)
        XCTAssertTrue(typed.isEmpty, "no exit report to a closed parent")
    }

    func testAgentCloseLeavesItsOwnTabAndWorktreeTasks() {
        let parent = tab()
        let helper = tab()
        let task = tab()
        crew.link(child: helper, parent: parent, name: "docs")
        crew.link(child: task, parent: parent, name: "fix")
        tasks[task] = "fix"
        func close(_ tab: UUID) -> [String: Any]? {
            crew.handleSocketCommand(cmd: "agent_close", json: ["tab_id": tab.uuidString], caller: parent)
        }

        XCTAssertEqual(close(parent)?["ok"] as? Bool, false, "not its own tab")
        XCTAssertEqual(close(task)?["ok"] as? Bool, false, "worktree tasks go through merge or discard")
        XCTAssertTrue(closed.isEmpty)

        XCTAssertEqual(close(helper)?["ok"] as? Bool, true)
        XCTAssertEqual(closed, [helper])
        XCTAssertEqual(close(helper)?["ok"] as? Bool, false, "already closed")
        XCTAssertEqual(
            crew.handleSocketCommand(cmd: "agent_close", json: ["tab_id": helper.uuidString], caller: nil)?["ok"]
                as? Bool, false)
    }

    func testHelpersCloseWhenTheParentAgentLeavesTheInbox() {
        let parent = tab()
        let helper = tab()
        crew.link(child: helper, parent: parent, name: "docs")
        event("working", parent)
        open.remove(parent)
        event("end", parent)
        XCTAssertEqual(closed, [helper])
    }

    func testHelpersStayWhenTheParentAgentExitsButItsTabStays() {
        let parent = tab()
        let helper = tab()
        crew.link(child: helper, parent: parent, name: "docs")
        event("working", parent)
        event("end", parent)
        XCTAssertTrue(closed.isEmpty)
        XCTAssertNotNil(crew.links[helper])
    }

    func testLongReportsAreTruncated() {
        let long = String(repeating: "a", count: AgentCrew.maxReportLength + 10)
        let trimmed = AgentCrew.trimmed(long)
        XCTAssertTrue(trimmed.hasPrefix(String(repeating: "a", count: AgentCrew.maxReportLength)))
        XCTAssertTrue(trimmed.hasSuffix("read_pane shows the rest)"))
    }

    func testNamesDropStatusGlyphs() {
        XCTAssertEqual(AgentCrew.displayName("✳ Boo hi4 handle"), "Boo hi4 handle")
        XCTAssertEqual(AgentCrew.displayName("⠋ 2nd pass"), "2nd pass")
        XCTAssertEqual(AgentCrew.displayName("docs"), "docs")
    }

    func testWaitCollectedReportIsNotTypedAgain() {
        let parent = tab()
        let child = tab()
        crew.link(child: child, parent: parent, name: "poem")
        event("prompt", parent)  // the parent runs `boo wait`
        event("working", child)
        event("stop", child, reply: "Owls.")
        crew.send(to: parent, from: child, text: "also: a note")
        XCTAssertEqual(crew.outbox[parent]?.count, 2)
        let reply = crew.handleSocketCommand(
            cmd: "agent_collected", json: ["tab_id": child.uuidString], caller: parent)
        XCTAssertEqual(reply?["dropped"] as? Int, 1)
        XCTAssertFalse(inbox.items[child]?.needsAttention ?? true, "collected answers don't wait for the user")
        event("stop", parent)
        XCTAssertEqual(
            typed.map(\.1), ["<boo from=\"t2 poem\">\nalso: a note\n</boo>"], "only the message sent on purpose")
    }

    func testHelperNamesAreTheFirstSentenceCutAtAWord() {
        XCTAssertEqual(
            AgentCrew.shortName("Write a two-line poem about owls. Reply with only the poem."),
            "Write a two-line poem about owls")
        XCTAssertEqual(
            AgentCrew.shortName("Fix the bug in add() in calc.py. Commit it."), "Fix the bug in add() in calc.py")
        XCTAssertEqual(AgentWorktree.slug("Fix the bug in add() in calc.py"), "fix-the-bug-in-add-in-calc-py")
        XCTAssertEqual(
            AgentCrew.shortName("Write a long letter to every owl in the forest about the night"),
            "Write a long letter to every owl in the…")
        XCTAssertEqual(AgentCrew.shortName("Review AgentCrew.swift\nthen the tests"), "Review AgentCrew.swift")
        XCTAssertEqual(AgentCrew.shortName(String(repeating: "x", count: 50)), String(repeating: "x", count: 40) + "…")
    }

    /// A task started from the New Task dialog has no parent link; the crew
    /// still calls it what its workspace is called, not what Claude titles its tab.
    /// A plain shell that sends a message reads "shell", not its last command.
    func testNamesFollowTheTaskWorkspaceAndShellsReadShell() {
        let task = UUID()
        let shell = UUID()
        let agent = UUID()
        open = [task, shell, agent]
        inbox.apply(event: "working", tabID: task)
        inbox.apply(event: "working", tabID: agent)
        tasks[task] = "Add a.txt"
        XCTAssertEqual(crew.name(for: task), "Add a.txt")
        XCTAssertEqual(crew.name(for: shell), "shell")
        XCTAssertEqual(crew.name(for: agent), "tab")
        crew.link(child: agent, parent: task, name: "reviewer")
        XCTAssertEqual(crew.name(for: agent), "reviewer")
        XCTAssertEqual(crew.label(for: shell), "t\(crew.handles[shell]!) shell")
    }

    /// After a restart the task workspace is back but its agent is not: it is
    /// listed as stopped, under its workspace name, until reviewed or removed.
    func testTaskWorkspacesWithoutALiveAgentListAsStopped() {
        let task = Workspace(folderPath: "/w/add-a")
        task.customName = "Add a.txt"
        let running = Workspace(folderPath: "/w/add-b")
        let plain = Workspace(folderPath: "/src/app")
        let liveTab = running.panes.values.first!.tabs[0].id
        let rows = AgentsPlugin.stoppedTaskRows(
            workspaces: [task, running, plain], live: [liveTab], isTask: { $0.hasPrefix("/w/") })
        XCTAssertEqual(rows.map(\.name), ["Add a.txt"])
        XCTAssertEqual(rows.first?.id, task.panes.values.first!.tabs[0].id)
        XCTAssertEqual(rows.first?.isStopped, true)
        XCTAssertEqual(rows.first?.isTask, true)
    }

    /// A browser tab an agent opened is listed under that agent, not as an agent.
    func testSidebarRowsListTheBrowserTabsAnAgentOpened() {
        let agent = tab()
        let other = tab()
        event("working", agent)
        event("working", other)
        let page = AgentCrewRow.BrowserLink(id: UUID(), title: "Example Domain")
        let rows = AgentsPlugin.crewRows(
            items: Array(inbox.items.values), crew: crew, isTask: { _ in false }, isReachable: { _ in true },
            browsers: { $0 == agent ? [page] : [] })
        XCTAssertEqual(rows.count, 2)
        XCTAssertEqual(rows.first { $0.id == agent }?.browsers, [page])
        XCTAssertEqual(rows.first { $0.id == other }?.browsers, [])
    }

    func testSidebarRowsListHelpersUnderTheirParentWithAPlainDetail() {
        let parent = tab()
        let child = tab()
        crew.link(child: child, parent: parent, name: "fix")
        event("working", parent)
        event("working", child)
        event("stop", child, reply: "Fixed. `add` in `calc.py`.\nDetails follow.")
        let rows = AgentsPlugin.crewRows(
            items: Array(inbox.items.values), crew: crew, isTask: { _ in false }, isReachable: { _ in true })
        XCTAssertEqual(rows.map(\.handle), ["t1", "t2"])
        XCTAssertEqual(rows.last?.parent, "t1")
        XCTAssertEqual(rows.last?.detail, "Fixed. add in calc.py.")
        // A tab in no Boo window has no title: its folder tells it apart.
        let outside = UUID()
        inbox.apply(event: "working", tabID: outside, cwd: "/src/api")
        let outsideRow = AgentsPlugin.crewRows(
            items: Array(inbox.items.values), crew: crew, isTask: { _ in false }, isReachable: { _ in false }
        ).first { $0.id == outside }
        XCTAssertEqual(outsideRow?.name, "claude in api")
    }

    func testCrewListArrowKeysStopAtTheEnds() {
        let ids = [UUID(), UUID(), UUID()]
        XCTAssertEqual(
            AgentCrewUIState.adjacent(to: nil, offset: 1, in: ids), ids[0], "↓ with nothing selected picks the first")
        XCTAssertEqual(AgentCrewUIState.adjacent(to: nil, offset: -1, in: ids), ids[2], "↑ picks the last")
        XCTAssertEqual(AgentCrewUIState.adjacent(to: ids[0], offset: 1, in: ids), ids[1])
        XCTAssertEqual(AgentCrewUIState.adjacent(to: ids[2], offset: 1, in: ids), ids[2])
        XCTAssertEqual(AgentCrewUIState.adjacent(to: ids[0], offset: -1, in: ids), ids[0])
        XCTAssertEqual(AgentCrewUIState.adjacent(to: UUID(), offset: 1, in: ids), ids[0], "a row that left starts over")
        XCTAssertNil(AgentCrewUIState.adjacent(to: nil, offset: 1, in: []))
    }

    @MainActor
    func testInlineFieldOpensOnItsRowAndClosesClean() {
        let ui = AgentCrewUIState()
        let id = UUID()
        ui.open(.message(id))
        XCTAssertEqual(ui.selection, id, "messaging an agent selects its row")
        ui.text = "hi"
        ui.note = "error"
        ui.open(.newTask)
        XCTAssertEqual(ui.text, "", "a new field starts empty")
        XCTAssertNil(ui.note)
        ui.isBusy = true
        ui.close()
        XCTAssertNil(ui.composer)
        XCTAssertFalse(ui.isBusy)
        XCTAssertEqual(ui.selection, id, "closing keeps the selection")
    }

    func testTreeNestsHelpersUnderParent() {
        func row(_ handle: String, parent: String? = nil) -> AgentCrewRow {
            AgentCrewRow(
                id: UUID(), handle: handle, name: handle, agent: "claude", state: .working, detail: nil,
                parent: parent, queued: 0, needsAttention: false, isTask: parent != nil)
        }
        let rows = [row("t5", parent: "t9"), row("t3", parent: "t1"), row("t1"), row("t2", parent: "t1")]
        let tree = AgentCrewView.tree(rows)
        XCTAssertEqual(tree.map(\.row.handle), ["t1", "t2", "t3", "t5"])
        XCTAssertEqual(tree.map(\.depth), [0, 1, 1, 0], "an unknown parent makes a root")

        let loop = AgentCrewView.tree([row("t1", parent: "t2"), row("t2", parent: "t1")])
        XCTAssertEqual(Set(loop.map(\.row.handle)), ["t1", "t2"], "a parent loop still lists every row once")
        XCTAssertEqual(loop.count, 2)
    }

    /// Rows without a handle keep their place whatever order they arrive in.
    func testTreeOrderIgnoresInputOrder() {
        func row(_ handle: String, _ name: String) -> AgentCrewRow {
            AgentCrewRow(
                id: UUID(), handle: handle, name: name, agent: "claude", state: .working, detail: nil,
                parent: nil, queued: 0, needsAttention: false, isTask: false)
        }
        let rows = [row("", "zeta"), row("t2", "b"), row("", "alpha"), row("t1", "a")]
        let expected = ["a", "b", "alpha", "zeta"]
        XCTAssertEqual(AgentCrewView.tree(rows).map(\.row.name), expected)
        XCTAssertEqual(AgentCrewView.tree(rows.reversed()).map(\.row.name), expected)
    }

    func testGroupsKeepBarOrderAndOutsideLast() {
        let active = CrewWorkspace(id: UUID(), name: "boo", order: 2)
        let first = CrewWorkspace(id: UUID(), name: "api", order: 0)
        let second = CrewWorkspace(id: UUID(), name: "site", order: 1)
        func row(
            _ handle: String, _ workspace: CrewWorkspace?, parent: String? = nil, stopped: Bool = false
        )
            -> AgentCrewRow
        {
            var row = AgentCrewRow(
                id: UUID(), handle: handle, name: handle, agent: "claude", state: .working, detail: nil,
                parent: parent, queued: 0, needsAttention: false, isTask: false)
            row.workspace = workspace
            row.isStopped = stopped
            return row
        }
        let rows = [
            row("t9", nil), row("t4", second), row("t3", active, stopped: true), row("t2", active, parent: "t1"),
            row("t5", first), row("t1", active)
        ]
        let groups = AgentCrewView.groups(rows, activeWorkspaceID: active.id)
        XCTAssertEqual(
            groups.map(\.title), ["api", "site", "boo", "Outside Boo"], "the active workspace keeps its place")
        XCTAssertEqual(groups.map(\.isActive), [false, false, true, false])
        XCTAssertEqual(groups[2].rows.map(\.handle), ["t1", "t2", "t3"], "a tree of live agents, stopped ones last")
        XCTAssertEqual(groups[2].entries.map(\.depth), [0, 1, 0])

        let none = AgentCrewView.groups(rows, activeWorkspaceID: nil)
        XCTAssertEqual(none.map(\.title), groups.map(\.title), "the active workspace never changes the order")
        XCTAssertFalse(none.contains(where: \.isActive), "no active workspace: none marked")

        XCTAssertEqual(
            AgentCrewView.navigationOrder(groups, collapsed: [first.id.uuidString, CrewGroup.outsideID]),
            groups[1].rows.map(\.id) + groups[2].rows.map(\.id), "the arrow keys skip folded groups")
    }

    @MainActor
    func testNewTaskOutsideSharedStateOpensNoPopover() {
        let saved = AgentCrewUIState.presentNewTask
        defer { AgentCrewUIState.presentNewTask = saved }
        var presented = 0
        AgentCrewUIState.presentNewTask = {
            presented += 1
            return true
        }
        AgentCrewUIState().open(.newTask)
        XCTAssertEqual(presented, 0, "only the app-wide state shows the header popover")
        let shared = AgentCrewUIState.shared
        shared.open(.newTask)
        defer { shared.close() }
        XCTAssertEqual(presented, 1, "perform(.newTask) opens the header's popover")
    }
}
