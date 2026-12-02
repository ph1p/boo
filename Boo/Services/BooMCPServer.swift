import Foundation

/// MCP server over stdio (`Boo --mcp`, or `~/.boo/shell-integration/boo-mcp`):
/// lets a coding agent running in a Boo terminal open panes beside itself, run
/// commands in them, read other panes and hand work to other agents.
///
/// Speaks newline-delimited JSON-RPC 2.0 and forwards each tool call to the Boo
/// socket. Pane arguments default to the agent's own pane: `BOO_PANE_ID` is set
/// in every Boo terminal and the agent passes its environment on to this process.
struct BooMCPServer {
    typealias Send = ([String: Any]) throws -> [String: Any]

    /// Sends one socket command and returns Boo's reply. Variable so each
    /// tool call can bind its own cancellation (see `runStdio`).
    var send: Send
    /// The pane the agent runs in, if it runs in Boo.
    let ownPaneID: String?
    /// The agent's working directory: default cwd for new panes and the repo for new tasks.
    let cwd: String
    /// `BOO_TOKEN` of the agent's terminal, sent with every command so Boo
    /// knows who asks (some commands are refused without it).
    var token: String? = nil
    /// False when the agent runs outside Boo (another terminal or IDE): the
    /// server then lists no tools and its instructions say so, so the agent
    /// does not drive Boo windows the user is not looking at.
    var insideBoo = true
    /// Whether the browser_* tools are offered. Opt-in (Settings › Browser ›
    /// "Browser tools over MCP"), asked from Boo on `initialize` and `tools/list`.
    var browserEnabled: () -> Bool = { false }

    static let protocolVersion = "2025-06-18"

    struct Failure: Error {
        let message: String
    }

    /// Seconds to wait for Boo's reply: `wait_for_events` is held by Boo for up
    /// to its own `timeout`, everything else answers at once.
    static func clientTimeout(for message: [String: Any]) -> Int {
        let cmd = message["cmd"] as? String ?? ""
        // A browser command can wait for a page twice (load, then settle).
        if OrchestratorGate.browserCommands.contains(cmd) { return Int(AgentBrowser.loadTimeout) * 2 + 10 }
        guard cmd == "wait_for_events" else { return 10 }
        let held = (message["timeout"] as? Double) ?? (message["timeout"] as? Int).map(Double.init)
        return Int(min(max(held ?? OrchestratorEvents.defaultTimeout, 0), OrchestratorEvents.maxTimeout)) + 15
    }

    // MARK: - Stdio loop

    static func runStdio() -> Never {
        let env = ProcessInfo.processInfo.environment
        let socketPath =
            env["BOO_SOCK"].flatMap { $0.isEmpty ? nil : $0 }
            ?? (NSHomeDirectory() as NSString).appendingPathComponent(".boo/boo.sock")
        let send: ([String: Any]) throws -> [String: Any] = {
            try BooSocketClient.request($0, socketPath: socketPath, timeout: clientTimeout(for: $0))
        }
        let insideBoo = env["BOO_PANE_ID"].map { !$0.isEmpty } == true || ProcessTree.hasBooAncestor(getpid())
        // Read once: the setting takes effect when the agent restarts (Boo
        // refuses browser calls from a server started before it went off).
        let browserOn =
            insideBoo
            && ((try? send(["cmd": "get_settings"]))?["settings"] as? [String: Any])?["agent_browser_mcp"] as? Bool
                == true
        let server = BooMCPServer(
            send: send,
            ownPaneID: env["BOO_PANE_ID"].flatMap { $0.isEmpty ? nil : $0 },
            cwd: FileManager.default.currentDirectoryPath,
            token: env["BOO_TOKEN"].flatMap { $0.isEmpty ? nil : $0 },
            insideBoo: insideBoo,
            browserEnabled: { browserOn })
        let dispatcher = BooMCPDispatcher(
            handle: { message, cancel in
                var server = server
                server.send = {
                    try BooSocketClient.request(
                        $0, socketPath: socketPath, timeout: clientTimeout(for: $0), cancel: cancel)
                }
                return server.handle(message)
            },
            write: { FileHandle.standardOutput.write($0) })
        while let line = readLine(strippingNewline: true) {
            dispatcher.receive(line)
        }
        // Stdin closed: let running calls answer (a piped script may still read).
        dispatcher.waitForCalls()
        exit(0)
    }

    // MARK: - JSON-RPC

    /// The response to one message; nil for notifications and client responses.
    func handle(_ message: [String: Any]) -> [String: Any]? {
        guard let method = message["method"] as? String, let id = message["id"], !(id is NSNull) else { return nil }
        let params = message["params"] as? [String: Any] ?? [:]
        switch method {
        case "initialize":
            let requested = params["protocolVersion"] as? String
            return Self.result(
                id: id,
                [
                    "protocolVersion": requested ?? Self.protocolVersion,
                    "capabilities": ["tools": [:]],
                    "serverInfo": ["name": "boo", "version": Self.version],
                    "instructions": insideBoo
                        ? Self.instructions + (browserEnabled() ? " " + Self.browserInstructions : "")
                        : Self.outsideInstructions
                ])
        case "ping":
            return Self.result(id: id, [:])
        case "tools/list":
            return Self.result(id: id, ["tools": insideBoo ? Self.tools(browser: browserEnabled()) : []])
        case "tools/call":
            guard insideBoo else {
                return Self.result(
                    id: id, ["content": [["type": "text", "text": Self.outsideInstructions]], "isError": true])
            }
            guard let name = params["name"] as? String,
                Self.tools(browser: true).contains(where: { $0["name"] as? String == name })
            else {
                return Self.errorResponse(id: id, code: -32602, message: "unknown tool: \(params["name"] ?? "")")
            }
            // Boo refuses these too (`via: mcp`); answering here saves the round trip.
            if OrchestratorGate.browserCommands.contains(name), !browserEnabled() {
                return Self.result(
                    id: id, ["content": [["type": "text", "text": Self.browserOff]], "isError": true])
            }
            let arguments = params["arguments"] as? [String: Any] ?? [:]
            do {
                return Self.result(id: id, ["content": [["type": "text", "text": try call(name, arguments)]]])
            } catch {
                let message = (error as? Failure)?.message ?? error.localizedDescription
                return Self.result(id: id, ["content": [["type": "text", "text": message]], "isError": true])
            }
        default:
            return Self.errorResponse(id: id, code: -32601, message: "method not found: \(method)")
        }
    }

    private static func result(id: Any, _ result: [String: Any]) -> [String: Any] {
        ["jsonrpc": "2.0", "id": id, "result": result]
    }

    static func errorResponse(id: Any, code: Int, message: String) -> [String: Any] {
        ["jsonrpc": "2.0", "id": id, "error": ["code": code, "message": message]]
    }

    private static var version: String {
        Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "dev"
    }

    // MARK: - Tools

    private func call(_ name: String, _ args: [String: Any]) throws -> String {
        switch name {
        case "get_layout":
            var message: [String: Any] = ["cmd": "get_layout"]
            if let scope = args["scope"] as? String { message["scope"] = scope }
            var reply = try boo(message, pane: args["pane_id"] as? String ?? ownPaneID)
            reply["your_pane"] = ownPaneID ?? NSNull()
            return Self.json(reply)
        case "split_pane":
            var message: [String: Any] = [
                "cmd": "split_pane", "direction": args["direction"] as? String ?? "right",
                "focus": args["focus"] as? Bool ?? false, "cwd": args["cwd"] as? String ?? cwd
            ]
            if let command = args["command"] as? String { message["command"] = command }
            let reply = try boo(message, pane: args["pane_id"] as? String ?? ownPaneID)
            var out: [String: Any] = ["pane_id": reply["pane_id"] ?? NSNull()]
            if reply["started"] as? Bool == false {
                out["note"] =
                    "The workspace is in the background; the pane's shell (and command) starts when the user opens it."
            }
            return Self.json(out)
        case "read_pane":
            let lines = (args["lines"] as? Int) ?? 100
            if let tab = args["tab_id"] as? String, !tab.isEmpty {
                return try boo(["cmd": "get_screen", "lines": lines, "tab_id": tab], pane: nil)["text"] as? String ?? ""
            }
            let pane = try requiredPane(args, orTab: true)
            let reply = try boo(["cmd": "get_screen", "lines": lines], pane: pane)
            return reply["text"] as? String ?? ""
        case "send_text":
            let pane = try requiredPane(args, notOwn: "Refusing to type into your own pane.")
            guard let text = args["text"] as? String else { throw Failure(message: "text is required") }
            let reply = try boo(
                ["cmd": "send_text", "text": text, "submit": args["submit"] as? Bool ?? true], pane: pane)
            return Self.pending(reply) ?? "sent"
        case "close_pane":
            let pane = try requiredPane(args, notOwn: "Refusing to close your own pane.")
            let reply = try boo(["cmd": "close_pane"], pane: pane)
            return Self.pending(reply) ?? "closed"
        case "list_agents":
            return Self.json(try boo(["cmd": "agent_inbox"], pane: nil))
        case "new_agent_task":
            let repo = (args["repo"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? cwd
            var message: [String: Any] = ["cmd": "new_agent_task", "repo": repo]
            for key in ["name", "prompt", "agent", "base", "model", "worktree"] { message[key] = args[key] }
            if args["worktree"] as? Bool == false { message["cwd"] = args["cwd"] as? String ?? cwd }
            let reply = try boo(message, pane: nil)
            var out: [String: Any] = [:]
            for key in ["handle", "tab_id", "workspace_id", "path", "branch"] { out[key] = reply[key] ?? NSNull() }
            out["note"] =
                "You hear back automatically: its final answer, questions and exit arrive in your prompt as <boo from=\"\(reply["handle"] as? String ?? "")…\"> messages."
            return Self.json(out)
        case "send_message":
            guard let to = args["to"] as? String, !to.isEmpty else {
                throw Failure(message: "to is required: a handle like t3, parent, or a tab_id")
            }
            guard let text = args["text"] as? String else { throw Failure(message: "text is required") }
            let reply = try boo(["cmd": "agent_send", "to": to, "text": text], pane: ownPaneID)
            if let pending = Self.pending(reply) { return pending }
            let label = reply["to"] as? String ?? to
            return reply["status"] as? String == "queued"
                ? "queued for \(label); it is delivered when that agent finishes its current turn"
                : "delivered to \(label)"
        case "read_messages":
            return Self.json(try boo(["cmd": "agent_messages"], pane: ownPaneID))
        case "run_recipe":
            var message: [String: Any] = ["cmd": "run_recipe"]
            for key in ["name", "path"] { message[key] = args[key] }
            let reply = try boo(message, pane: nil)
            return Self.json(["workspace_id": reply["workspace_id"] ?? NSNull(), "name": reply["name"] ?? NSNull()])
        case "open_review":
            _ = try boo(["cmd": "review_changes"], pane: args["pane_id"] as? String ?? ownPaneID)
            return "opened"
        case "wait_for_events":
            var message: [String: Any] = ["cmd": "wait_for_events"]
            for key in ["since", "timeout"] { message[key] = args[key] }
            return Self.json(try boo(message, pane: nil))
        case "agent_respond":
            var message: [String: Any] = ["cmd": "agent_respond", "tab_id": try requiredTab(args)]
            if let text = args["text"] as? String, args["response"] == nil {
                message["text"] = text
            } else {
                guard let response = args["response"] as? String else {
                    throw Failure(message: "response (approve or deny) or text is required")
                }
                message["response"] = response
                if let shown = args["updated_at"] { message["updated_at"] = shown }
            }
            return Self.pending(try boo(message, pane: nil)) ?? "sent"
        case "focus_pane":
            _ = try boo(["cmd": "agent_jump", "tab_id": try requiredTab(args)], pane: nil)
            return "focused"
        case "task_status":
            return Self.json(try boo(["cmd": "task_status", "tab_id": try requiredTab(args)], pane: nil))
        case "task_diff":
            let message: [String: Any] = [
                "cmd": "task_diff", "tab_id": try requiredTab(args), "stat_only": args["stat_only"] as? Bool ?? false
            ]
            return Self.json(try boo(message, pane: nil))
        case _ where OrchestratorGate.browserCommands.contains(name):
            var message: [String: Any] = ["cmd": name, "via": "mcp"]
            for key in Self.browserKeys where args[key] != nil { message[key] = args[key] }
            let reply = try boo(message, pane: ownPaneID)
            return Self.pending(reply) ?? Self.json(reply)
        case "close_agent":
            let reply = try boo(["cmd": "agent_close", "tab_id": try requiredTab(args)], pane: nil)
            return "closed \(reply["closed"] as? String ?? "")"
        case "merge_task", "discard_task":
            var message: [String: Any] = ["cmd": name, "tab_id": try requiredTab(args)]
            if name == "merge_task" {
                message["cleanup"] = args["cleanup"] as? Bool ?? true
                if let summary = args["summary"] as? String { message["summary"] = summary }
            }
            let reply = try boo(message, pane: nil)
            return Self.pending(reply) ?? Self.json(reply)
        default:
            throw Failure(message: "unknown tool: \(name)")
        }
    }

    /// What to tell the agent when Boo put the command on an approval card.
    private static func pending(_ reply: [String: Any]) -> String? {
        guard reply["status"] as? String == "pending" else { return nil }
        let id = reply["approval_id"] as? String ?? ""
        return
            "Waiting for the user to approve (approval_id \(id)). The outcome arrives as an approval_resolved event from wait_for_events; do not repeat the call."
    }

    /// Sends `message` aimed at `pane` and unwraps Boo's `ok`/`error` reply.
    private func boo(_ message: [String: Any], pane: String?) throws -> [String: Any] {
        var message = message
        if let pane { message["pane_id"] = pane }
        if let token { message["token"] = token }
        var reply = try send(message)
        guard reply["ok"] as? Bool == true else {
            throw Failure(message: reply["error"] as? String ?? "Boo refused \(message["cmd"] ?? "the command")")
        }
        reply.removeValue(forKey: "ok")
        return reply
    }

    private func requiredPane(
        _ args: [String: Any], notOwn refusal: String? = nil, orTab: Bool = false
    ) throws
        -> String
    {
        guard let pane = args["pane_id"] as? String, !pane.isEmpty else {
            throw Failure(message: "\(orTab ? "pane_id or tab_id" : "pane_id") is required (get_layout lists them)")
        }
        if let refusal, pane.caseInsensitiveCompare(ownPaneID ?? "") == .orderedSame {
            throw Failure(message: refusal)
        }
        return pane
    }

    private func requiredTab(_ args: [String: Any]) throws -> String {
        guard let tab = args["tab_id"] as? String, !tab.isEmpty else {
            throw Failure(message: "tab_id is required (get_layout with scope app lists them)")
        }
        return tab
    }

    private static func json(_ value: [String: Any]) -> String {
        guard
            let data = try? JSONSerialization.data(
                withJSONObject: value, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
        else { return "{}" }
        return String(decoding: data, as: UTF8.self)
    }

    static let instructions = """
        Boo is the terminal you are running in. Use these tools to work beside the user: \
        open a pane next to yours for a dev server, test watcher or log tail and read its output \
        later, instead of blocking your own shell. New panes leave focus with the user. \
        get_layout shows every pane, its tabs and running processes; your_pane is yours; \
        scope app covers every window. new_agent_task hands independent work to another agent \
        on its own worktree (or, with worktree false, in a pane beside yours for reviews, tests or \
        questions). Every agent has a short handle like t3; tools that take tab_id accept it. \
        Agents you start report back on their own: when one finishes, gets stuck on a question or \
        exits, Boo types <boo from="t3 name" state="done">its answer</boo> into your prompt, so \
        do not poll them. Messages from other agents and the user arrive the same way. Reply or \
        steer with send_message (to: a handle, or parent for the agent that started you); it waits \
        until the receiver finishes its turn. Only when you coordinate several agents and have nothing \
        else to do, block on wait_for_events (pass the last seq as since) instead of polling; their \
        reports still arrive in your prompt, so do not act on one twice. task_status says whether a task can \
        merge and why not; merge_task and discard_task always wait for the user's approval. \
        run_recipe opens one of the user's saved workspace layouts. \
        Clean up after yourself: once a helper from new_agent_task with worktree false is done and \
        you have its answer, close it with close_agent.
        """

    /// Appended to `instructions` when the browser tools are on.
    static let browserInstructions = """
        browser_open opens a page (your dev server: localhost:3000) in a Boo browser tab behind \
        yours; browser_read, browser_screenshot, browser_console, browser_click, browser_type and \
        browser_eval then act on it, so you can check the web app you build. Pages render at a \
        simulated viewport (default desktop, 1280x800) whatever the size of the pane: pick another \
        with browser_viewport (mobile, tablet, laptop, desktop, or width and height) to test \
        responsive layouts, and screenshot with full_page for the whole page. Tabs you did not open \
        need the user's approval. Close browser tabs you opened with browser_close when you no \
        longer need them.
        """

    static let browserOff =
        "Boo's browser tools are off for MCP. The user can turn them on in Boo › Settings › Browser › Browser tools over MCP."

    /// Instructions when the agent does not run in a Boo terminal.
    static let outsideInstructions = """
        You are not running inside Boo: this terminal is not a Boo pane, so Boo's tools \
        (panes, agents, browser) are unavailable here. Do not try to use the Boo browser or \
        Boo panes; use your own tools instead.
        """

    /// Every parameter the browser tools declare, forwarded as is.
    static let browserKeys: Set<String> = Set(
        browserTools.flatMap { tool in
            ((tool["inputSchema"] as? [String: Any])?["properties"] as? [String: Any])?.keys.map { $0 } ?? []
        })

    private static var browserTools: [[String: Any]] {
        let tab: [String: Any] = [
            "type": "string",
            "description": "Browser tab id or its first characters, from browser_list (default: the tab you used last)"
        ]
        let viewport: [String: Any] = [
            "viewport": [
                "type": "string",
                "description":
                    "A preset (\(BrowserViewport.presetNames.joined(separator: ", "))), WIDTHxHEIGHT like 390x844, or fill for the pane's own size"
            ],
            "width": ["type": "integer", "description": "Viewport width in CSS pixels, instead of viewport"],
            "height": ["type": "integer", "description": "Viewport height in CSS pixels (default: from width)"],
            "mobile": [
                "type": "boolean",
                "description": "Send a mobile Safari user agent (default: true for phone and tablet presets)"
            ]
        ]
        return [
            [
                "name": "browser_open",
                "description":
                    "Opens a page in a new Boo browser tab behind your terminal tab (show: true brings it to the front) and waits for it to load. The page renders at a simulated viewport (default desktop, 1280x800) however small the pane is. Returns tab_id, url, title and viewport. You control tabs you open without asking.",
                "inputSchema": object(
                    ([
                        "url": ["type": "string", "description": "http://localhost:3000, example.com, or a file path"],
                        "show": ["type": "boolean", "description": "Show the tab to the user (default false)"]
                    ] as [String: Any]).merging(viewport) { a, _ in a }, required: ["url"])
            ],
            [
                "name": "browser_viewport",
                "description":
                    "Sets the simulated viewport of a browser tab, like a browser's responsive design mode: the page lays out at that size (scaled down in a smaller pane) until you change it. Use it to test mobile and tablet layouts. Without arguments it returns the current viewport.",
                "inputSchema": object((["tab_id": tab] as [String: Any]).merging(viewport) { a, _ in a })
            ],
            [
                "name": "browser_navigate",
                "description":
                    "Loads a URL in a browser tab, or goes back, forward or reloads, and waits for the page.",
                "inputSchema": object([
                    "tab_id": tab, "url": ["type": "string"],
                    "action": [
                        "type": "string", "enum": ["back", "forward", "reload"], "description": "Instead of url"
                    ]
                ])
            ],
            [
                "name": "browser_read",
                "description":
                    "The visible text of a browser tab's page (or of the element matching selector), or its HTML with format html.",
                "inputSchema": object([
                    "tab_id": tab, "selector": ["type": "string", "description": "CSS selector (default: the body)"],
                    "format": ["type": "string", "enum": ["text", "html"]],
                    "max_chars": ["type": "integer", "description": "Default 20000"]
                ]),
                "annotations": ["readOnlyHint": true]
            ],
            [
                "name": "browser_screenshot",
                "description":
                    "Saves a PNG of the browser tab's viewport (or the whole page with full_page) and returns its path; read the file to see it.",
                "inputSchema": object([
                    "tab_id": tab, "path": ["type": "string", "description": "Where to save (default: a temp file)"],
                    "full_page": [
                        "type": "boolean",
                        "description": "Capture the whole scrollable page, not just the viewport (default false)"
                    ]
                ]),
                "annotations": ["readOnlyHint": true]
            ],
            [
                "name": "browser_console",
                "description":
                    "Console messages and uncaught errors the page logged since it loaded (last 500), oldest first.",
                "inputSchema": object([
                    "tab_id": tab, "clear": ["type": "boolean", "description": "Empty the log after reading"]
                ]),
                "annotations": ["readOnlyHint": true]
            ],
            [
                "name": "browser_click",
                "description":
                    "Clicks the element matching a CSS selector, or the link or button whose text is text, then waits for any navigation.",
                "inputSchema": object([
                    "tab_id": tab, "selector": ["type": "string"],
                    "text": ["type": "string", "description": "Visible text of a link or button, instead of selector"]
                ])
            ],
            [
                "name": "browser_type",
                "description":
                    "Sets the value of the input matching selector (default: the focused one) the way typing does; submit presses Enter.",
                "inputSchema": object(
                    [
                        "tab_id": tab, "selector": ["type": "string"], "text": ["type": "string"],
                        "submit": ["type": "boolean", "description": "Press Enter after (default false)"]
                    ], required: ["text"])
            ],
            [
                "name": "browser_eval",
                "description":
                    "Evaluates JavaScript in the page like the console does and returns the value as text (JSON for objects; promises are awaited).",
                "inputSchema": object(["tab_id": tab, "js": ["type": "string"]], required: ["js"])
            ],
            [
                "name": "browser_list",
                "description": "Every Boo browser tab with tab_id, url, title and whether you opened it (owned).",
                "inputSchema": object([:]),
                "annotations": ["readOnlyHint": true]
            ],
            [
                "name": "browser_close",
                "description": "Closes a browser tab you opened.",
                "inputSchema": object(["tab_id": tab])
            ]
        ]
    }

    private static func object(_ properties: [String: Any], required: [String] = []) -> [String: Any] {
        ["type": "object", "properties": properties, "required": required]
    }

    private static var paneProperty: [String: Any] {
        ["type": "string", "description": "Pane id from get_layout"]
    }

    private static var tabProperty: [String: Any] {
        [
            "type": "string",
            "description": "An agent's handle (t3) or tab id, from list_agents or get_layout (scope app)"
        ]
    }

    /// Every tool, the browser ones only when `browser` is on.
    static func tools(browser: Bool) -> [[String: Any]] {
        coreTools + (browser ? browserTools : [])
    }

    private static var coreTools: [[String: Any]] {
        [
            [
                "name": "get_layout",
                "description":
                    "Panes of the Boo workspace you run in: split tree, and each pane's tabs with title, cwd and running process. your_pane is the pane you are in. With scope app: every window, workspace, pane and tab, each agent's state and whether you started it (owned).",
                "inputSchema": object([
                    "pane_id": paneProperty,
                    "scope": [
                        "type": "string", "enum": ["workspace", "app"],
                        "description": "workspace (default) or the whole app"
                    ]
                ]),
                "annotations": ["readOnlyHint": true]
            ],
            [
                "name": "split_pane",
                "description":
                    "Opens a terminal pane beside yours (or beside pane_id) and optionally runs a command in it, e.g. a dev server, test watcher or `tail -f`. Focus stays where it is unless focus is true. Returns the new pane_id; read its output with read_pane.",
                "inputSchema": object([
                    "direction": [
                        "type": "string", "enum": ["right", "down", "left", "up"],
                        "description": "Side of the existing pane the new one opens on (default right)"
                    ],
                    "command": ["type": "string", "description": "Shell command to run in the new pane"],
                    "cwd": ["type": "string", "description": "Working directory (default: yours)"],
                    "pane_id": paneProperty,
                    "focus": ["type": "boolean", "description": "Move keyboard focus to the new pane (default false)"]
                ])
            ],
            [
                "name": "read_pane",
                "description":
                    "Reads the last lines of a terminal's output, scrollback included: a pane's active tab, or any tab by tab_id in any window.",
                "inputSchema": object([
                    "pane_id": paneProperty,
                    "tab_id": tabProperty,
                    "lines": ["type": "integer", "description": "How many lines (default 100, max 5000)"]
                ]),
                "annotations": ["readOnlyHint": true]
            ],
            [
                "name": "send_text",
                "description":
                    "Types text into another pane. With submit (default true) it is pasted as one input and Return is pressed: runs a shell command, or sends a prompt to an agent in that pane.",
                "inputSchema": object(
                    [
                        "pane_id": paneProperty,
                        "text": ["type": "string"],
                        "submit": ["type": "boolean", "description": "Press Return after the text (default true)"]
                    ], required: ["pane_id", "text"])
            ],
            [
                "name": "close_pane",
                "description": "Closes a pane and whatever runs in it. Not your own pane.",
                "inputSchema": object(["pane_id": paneProperty], required: ["pane_id"]),
                "annotations": ["destructiveHint": true]
            ],
            [
                "name": "close_agent",
                "description":
                    "Closes a helper agent you started with new_agent_task and worktree false, once you are done with it. Only your own helpers; a task on its own worktree goes through merge_task or discard_task.",
                "inputSchema": object(["tab_id": tabProperty], required: ["tab_id"]),
                "annotations": ["destructiveHint": true]
            ],
            [
                "name": "list_agents",
                "description":
                    "Coding agents running in any Boo window: handle (t3), name, state (working, needs input, done), the agent that started it (parent), the ones it started (children) and how many messages wait for it (queued).",
                "inputSchema": object([:]),
                "annotations": ["readOnlyHint": true]
            ],
            [
                "name": "new_agent_task",
                "description":
                    "Starts another coding agent with prompt as its first message and returns its handle (t3). By default it gets its own git worktree and branch (boo/<name>) in a new Boo workspace, for independent work that runs in parallel. With worktree false it opens in a pane beside yours, in your folder, for reviews, test runs or questions that change no code. It reports back to you when it finishes, needs input or exits.",
                "inputSchema": object(
                    [
                        "name": ["type": "string", "description": "Short task name, used for the branch"],
                        "prompt": ["type": "string", "description": "First message for the agent"],
                        "repo": ["type": "string", "description": "Repository path (default: your cwd)"],
                        "base": [
                            "type": "string",
                            "description": "Branch or commit to start from (default: the repo's HEAD)"
                        ],
                        "agent": [
                            "type": "string", "enum": AgentKind.taskKinds.map(\.ipcName),
                            "description": "Which agent (default claude)"
                        ],
                        "model": ["type": "string", "description": "Model for the agent (default: its own)"],
                        "worktree": [
                            "type": "boolean",
                            "description":
                                "Own worktree and workspace (default true); false opens a helper tab in your crew"
                        ],
                        "cwd": [
                            "type": "string",
                            "description": "Folder for a helper (worktree false; default: yours)"
                        ]
                    ], required: ["prompt"])
            ],
            [
                "name": "send_message",
                "description":
                    "Sends a message to another agent: an answer to its question, a follow-up or a correction. It arrives in that agent's prompt as <boo from=\"your handle\">text</boo> once the agent finishes its current turn, so it never interrupts work. to parent reaches the agent that started you.",
                "inputSchema": object(
                    [
                        "to": ["type": "string", "description": "Handle (t3), parent, or tab id"],
                        "text": ["type": "string"]
                    ], required: ["to", "text"])
            ],
            [
                "name": "read_messages",
                "description":
                    "Reads and clears messages waiting for you. Only needed when you are not a coding agent Boo knows (agents get theirs typed into the prompt).",
                "inputSchema": object([:])
            ],
            [
                "name": "run_recipe",
                "description":
                    "Opens a saved workspace recipe from ~/.boo/recipes (a folder plus a layout of panes and the commands they start) as a new Boo workspace. An unknown name fails with the list of recipes.",
                "inputSchema": object(
                    [
                        "name": ["type": "string", "description": "Recipe name: its file name without .json"],
                        "path": ["type": "string", "description": "Path to a recipe file, instead of name"]
                    ])
            ],
            [
                "name": "open_review",
                "description":
                    "Opens Boo's review of a workspace's changes for the user (yours, or pane_id's), who can comment on lines and send the comments back to the agent as one message.",
                "inputSchema": object(["pane_id": paneProperty])
            ],
            [
                "name": "wait_for_events",
                "description":
                    "Blocks until something happens (an agent changes state, a task is spawned or finishes, a pane closes, an approval resolves) or timeout passes, then returns the events and seq. Pass the last seq as since so nothing is lost between calls; missed true means older events were dropped, so re-read get_layout.",
                "inputSchema": object([
                    "since": ["type": "integer", "description": "Return events after this seq (default: now)"],
                    "timeout": ["type": "number", "description": "Seconds to wait (default 300, max 540)"]
                ]),
                "annotations": ["readOnlyHint": true]
            ],
            [
                "name": "agent_respond",
                "description":
                    "Answers an agent: approve or deny the permission prompt it waits on, or send it text as a message (for an agent that is not waiting on a prompt). Needs the user's approval unless you started the agent.",
                "inputSchema": object(
                    [
                        "tab_id": tabProperty,
                        "response": ["type": "string", "enum": ["approve", "deny"]],
                        "text": ["type": "string", "description": "A message instead of approve or deny"],
                        "updated_at": [
                            "type": "number",
                            "description":
                                "The agent's updated_at you looked at, so the answer never lands on a newer prompt"
                        ]
                    ], required: ["tab_id"])
            ],
            [
                "name": "focus_pane",
                "description": "Brings an agent's tab to the front for the user, in whatever window it is.",
                "inputSchema": object(["tab_id": tabProperty], required: ["tab_id"])
            ],
            [
                "name": "task_status",
                "description":
                    "Whether an agent task can merge: branch, target, commits ahead and behind, uncommitted changes in the task or the main checkout, files that would conflict, and blocker with a hint when it cannot.",
                "inputSchema": object(["tab_id": tabProperty], required: ["tab_id"]),
                "annotations": ["readOnlyHint": true]
            ],
            [
                "name": "task_diff",
                "description":
                    "An agent task's changes against its target branch: files with line counts and, unless stat_only, the diff.",
                "inputSchema": object(
                    [
                        "tab_id": tabProperty,
                        "stat_only": ["type": "boolean", "description": "Only the file list (default false)"]
                    ], required: ["tab_id"]),
                "annotations": ["readOnlyHint": true]
            ],
            [
                "name": "merge_task",
                "description":
                    "Merges an agent task's branch into the main checkout's branch, after the user approves. Check task_status first. With cleanup (default true) the workspace, worktree and branch are removed after.",
                "inputSchema": object(
                    [
                        "tab_id": tabProperty,
                        "cleanup": ["type": "boolean", "description": "Remove the task after merging (default true)"],
                        "summary": ["type": "string", "description": "One line for the user's approval card"]
                    ], required: ["tab_id"]),
                "annotations": ["destructiveHint": true]
            ],
            [
                "name": "discard_task",
                "description":
                    "Closes an agent task and deletes its worktree and branch, after the user approves. Unmerged work is lost.",
                "inputSchema": object(["tab_id": tabProperty], required: ["tab_id"]),
                "annotations": ["destructiveHint": true]
            ]
        ]
    }
}

/// Minimal blocking client for the Boo socket: one JSON line out, one back.
enum BooSocketClient {
    static func request(
        _ message: [String: Any], socketPath: String, timeout: Int = 10, cancel: BooMCPCancel? = nil
    ) throws -> [String: Any] {
        guard UnixSocket.address(socketPath) != nil else {
            throw BooMCPServer.Failure(message: "socket path too long: \(socketPath)")
        }
        guard let fd = UnixSocket.connect(path: socketPath) else {
            throw BooMCPServer.Failure(message: "Boo is not running (no socket at \(socketPath)).")
        }
        // Cleared before close, so a late cancel never shuts down a reused fd.
        guard cancel?.attach(fd) ?? true else {
            close(fd)
            throw BooMCPServer.Failure(message: "cancelled")
        }
        defer {
            cancel?.detach()
            close(fd)
        }
        var tv = timeval(tv_sec: timeout, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        var noSigPipe: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))

        var payload = try JSONSerialization.data(withJSONObject: message)
        payload.append(UInt8(ascii: "\n"))
        // A large payload can go out in parts; a signal can interrupt either call.
        var sent = 0
        while sent < payload.count {
            let count = payload.withUnsafeBytes { write(fd, $0.baseAddress! + sent, $0.count - sent) }
            if count < 0 && errno == EINTR { continue }
            guard count > 0 else { throw BooMCPServer.Failure(message: "could not write to Boo") }
            sent += count
        }

        var response = Data()
        var chunk = [UInt8](repeating: 0, count: 65536)
        while response.last != UInt8(ascii: "\n") {
            let count = read(fd, &chunk, chunk.count)
            if count < 0 && errno == EINTR { continue }
            if count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) {
                throw BooMCPServer.Failure(message: "Boo did not answer within \(timeout)s")
            }
            guard count > 0 else { break }
            response.append(chunk, count: count)
        }
        guard let reply = (try? JSONSerialization.jsonObject(with: response)) as? [String: Any] else {
            throw BooMCPServer.Failure(message: "no reply from Boo")
        }
        return reply
    }
}
