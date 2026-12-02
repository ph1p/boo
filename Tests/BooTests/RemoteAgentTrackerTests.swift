import XCTest

@testable import Boo

@MainActor
final class RemoteAgentTrackerTests: XCTestCase {
    private func makeTracker(remote: Bool = true) -> (RemoteAgentTracker, AgentInbox) {
        let inbox = AgentInbox()
        inbox.locate = { _ in nil }
        let tracker = RemoteAgentTracker(inbox: inbox, isRemoteShell: { _ in remote })
        return (tracker, inbox)
    }

    func testParseTitleStates() {
        XCTAssertEqual(RemoteAgentTracker.parse(title: "✳ Claude Code")?.state, .idle)
        XCTAssertEqual(RemoteAgentTracker.parse(title: "⠂ Fix the login bug")?.state, .working)
        XCTAssertEqual(RemoteAgentTracker.parse(title: "◐ Refactor")?.agent, "claude")
        XCTAssertNil(RemoteAgentTracker.parse(title: "user@host: ~/dev"))
        XCTAssertNil(RemoteAgentTracker.parse(title: "~/.claude"))
    }

    func testRemoteAgentLifecycle() {
        let (tracker, inbox) = makeTracker()
        let tab = UUID()

        tracker.titleChanged(tabID: tab, title: "⠂ Fix the login bug", shellPID: 1)
        XCTAssertEqual(inbox.items[tab]?.state, .working)

        tracker.titleChanged(tabID: tab, title: "✳ Fix the login bug", shellPID: 1)
        XCTAssertEqual(inbox.items[tab]?.state, .done)

        tracker.attentionRequested(tabID: tab, message: "Claude needs your permission")
        XCTAssertEqual(inbox.items[tab]?.state, .needsInput)
        XCTAssertEqual(inbox.items[tab]?.message, "Claude needs your permission")
        XCTAssertEqual(inbox.items[tab]?.asksQuestion, true, "a bell could be a question: no Allow / Deny")

        tracker.titleChanged(tabID: tab, title: "⠐ Fix the login bug", shellPID: 1)
        XCTAssertEqual(inbox.items[tab]?.state, .working)

        tracker.titleChanged(tabID: tab, title: "user@box: ~/app", shellPID: 1)
        XCTAssertNil(inbox.items[tab], "a shell title ends the agent")
        XCTAssertNil(tracker.tracked[tab])
    }

    func testIdleTitleKeepsNeedsInput() {
        let (tracker, inbox) = makeTracker()
        let tab = UUID()
        tracker.titleChanged(tabID: tab, title: "⠂ Task", shellPID: 1)
        tracker.attentionRequested(tabID: tab)
        tracker.titleChanged(tabID: tab, title: "✳ Task", shellPID: 1)
        XCTAssertEqual(inbox.items[tab]?.state, .needsInput)
    }

    func testIgnoresLocalAndHookFedTabs() {
        let (local, localInbox) = makeTracker(remote: false)
        let tab = UUID()
        local.titleChanged(tabID: tab, title: "⠂ Task", shellPID: 1)
        XCTAssertNil(localInbox.items[tab], "a local agent is reported by its hooks")
        local.attentionRequested(tabID: tab)
        XCTAssertNil(localInbox.items[tab], "a bell in an untracked tab is not an agent prompt")

        let (tracker, inbox) = makeTracker()
        inbox.apply(event: "permission", tabID: tab)
        tracker.titleChanged(tabID: tab, title: "⠂ Task", shellPID: 1)
        XCTAssertEqual(inbox.items[tab]?.state, .needsInput, "hook-fed items are left alone")
    }

    private func makeHookTracker(now: Date = Date()) -> (RemoteAgentTracker, AgentInbox, () -> Void) {
        let inbox = AgentInbox()
        inbox.locate = { _ in nil }
        var pending: [@MainActor () -> Void] = []
        let tracker = RemoteAgentTracker(
            inbox: inbox, isRemoteShell: { _ in false }, schedule: { _, work in pending.append(work) },
            now: { now })
        return (
            tracker, inbox,
            {
                for work in pending { work() }
                pending.removeAll()
            }
        )
    }

    func testInterruptSettlesHookFedWorkingItem() {
        let (tracker, inbox, fire) = makeHookTracker()
        let tab = UUID()
        inbox.apply(event: "prompt", tabID: tab)
        tracker.titleChanged(tabID: tab, title: "⠂ Task", shellPID: 1)
        tracker.titleChanged(tabID: tab, title: "✳ Task", shellPID: 1)
        XCTAssertEqual(inbox.items[tab]?.state, .working, "waits out the grace for a Stop hook")
        fire()
        XCTAssertEqual(inbox.items[tab]?.state, .done)
        XCTAssertEqual(inbox.items[tab]?.seen, true, "an interrupt the user made needs no attention")
    }

    /// A Stop held for background work shows the idle title on purpose: no interrupt.
    func testIdleTitleLeavesAHeldAgentHeld() {
        let (tracker, inbox, fire) = makeHookTracker()
        inbox.backgroundShells = { _ in [7] }
        defer { inbox.stopBackgroundWatch() }
        let tab = UUID()
        inbox.apply(event: "prompt", tabID: tab, pid: 42)
        tracker.titleChanged(tabID: tab, title: "⠂ Task", shellPID: 1)
        inbox.apply(event: "stop", tabID: tab, pid: 42)
        tracker.titleChanged(tabID: tab, title: "✳ Task", shellPID: 1)
        fire()
        XCTAssertEqual(inbox.items[tab]?.holdsForBackground, true)
    }

    func testStopHookWinsOverIdleTitle() {
        let (tracker, inbox, fire) = makeHookTracker()
        let tab = UUID()
        inbox.apply(event: "prompt", tabID: tab, now: Date(timeIntervalSince1970: 1))
        tracker.titleChanged(tabID: tab, title: "⠂ Task", shellPID: 1)
        tracker.titleChanged(tabID: tab, title: "✳ Task", shellPID: 1)
        inbox.apply(event: "stop", tabID: tab, reply: "Done.", now: Date(timeIntervalSince1970: 2))
        fire()
        XCTAssertEqual(inbox.items[tab]?.reply, "Done.")
        XCTAssertEqual(inbox.items[tab]?.seen, false, "a real finish keeps its attention dot")
    }

    /// The PostToolUse hook only reports once an approved tool finishes; the
    /// spinner shows the agent works again as soon as the prompt is answered.
    func testSpinnerAfterAnsweredPromptMarksHookItemWorking() {
        let (tracker, inbox, _) = makeHookTracker()
        let tab = UUID()
        inbox.apply(event: "prompt", tabID: tab)
        tracker.titleChanged(tabID: tab, title: "⠂ Task", shellPID: 1)
        inbox.apply(event: "permission", tabID: tab, message: "Bash?")
        tracker.titleChanged(tabID: tab, title: "⠄ Task", shellPID: 1)
        XCTAssertEqual(inbox.items[tab]?.state, .needsInput, "a spinning title alone answers nothing")
        tracker.titleChanged(tabID: tab, title: "✳ Task", shellPID: 1)
        XCTAssertEqual(inbox.items[tab]?.state, .needsInput)
        tracker.titleChanged(tabID: tab, title: "⠂ Task", shellPID: 1)
        XCTAssertEqual(inbox.items[tab]?.state, .working)
    }

    func testIdleTitleWithoutSpinnerLeavesHookItem() {
        let (tracker, inbox, fire) = makeHookTracker()
        let tab = UUID()
        inbox.apply(event: "prompt", tabID: tab)
        tracker.titleChanged(tabID: tab, title: "✳ Task", shellPID: 1)
        fire()
        XCTAssertEqual(inbox.items[tab]?.state, .working, "only a spinner-to-idle flip is an interrupt")
    }

    /// ctrl+c: the interrupted tool and dying subagents still report during
    /// the grace, and their hooks can land after it. Neither keeps the agent
    /// listed as working.
    func testInterruptSurvivesHooksThatLandLate() {
        let stop = Date(timeIntervalSince1970: 100)
        let (tracker, inbox, fire) = makeHookTracker(now: stop)
        let tab = UUID()
        inbox.apply(event: "prompt", tabID: tab, reportedAt: Date(timeIntervalSince1970: 90))
        tracker.titleChanged(tabID: tab, title: "⠂ Task", shellPID: 1)
        tracker.titleChanged(tabID: tab, title: "✳ Task", shellPID: 1)
        inbox.apply(event: "tool", tabID: tab, tool: "Bash", reportedAt: Date(timeIntervalSince1970: 99))
        inbox.apply(event: "tool", tabID: tab, tool: "Read", subagentID: "fg")
        fire()
        XCTAssertEqual(inbox.items[tab]?.state, .done, "hooks in the grace do not cancel the interrupt")
        inbox.apply(event: "tool", tabID: tab, tool: "Bash", reportedAt: Date(timeIntervalSince1970: 99.5))
        XCTAssertEqual(inbox.items[tab]?.state, .done, "a hook from before the interrupt is stale")
        inbox.apply(
            event: "tool", tabID: tab, tool: "Grep", reportedAt: Date(timeIntervalSince1970: 101), subagentID: "bg")
        XCTAssertEqual(inbox.items[tab]?.state, .done, "a subagent left running does not revive the agent")
        inbox.apply(event: "prompt", tabID: tab, reportedAt: Date(timeIntervalSince1970: 102))
        XCTAssertEqual(inbox.items[tab]?.state, .working, "the next prompt starts a turn")
    }
}
