// Boo agent plugin for OpenCode. Boo copies it to OpenCode's global plugin
// folder on launch, so edits there are overwritten.
//
// Reports what OpenCode does to Boo's agent inbox (as `boo hook` does for
// Claude Code) and tells the agent about the `boo` CLI. Does nothing outside a
// Boo terminal or while agents are off in Boo's settings (~/.boo/agents-disabled).
import { existsSync } from "node:fs"
import { createConnection } from "node:net"
import { homedir } from "node:os"
import { join } from "node:path"

const DISABLED_FLAG = join(homedir(), ".boo", "agents-disabled")

// Keep in sync with CREW_CONTEXT in boo-cli (hook.rs).
const CREW_CONTEXT = `You run in a tab of Boo, a terminal app for coding agents. For a helper agent (parallel work, a review, a second opinion), start a real one with the boo CLI instead of an in-process subagent, so the user can watch it and talk to it:
- boo run '<prompt>': a helper in a tab next to yours, in your folder. Boo makes no branch or worktree; git stays with the user.
- boo agents: every agent with its handle (t1, t2, ...) and state; (you) marks your tab.
- boo wait <handle>: blocks until it finishes its turn and prints its answer. Exit 3: it asks a question. Exit 124: still working after 9 minutes, run it again.
- boo send <handle> <text>: message it (or parent); delivered when it finishes its turn.
- boo close <handle>: close a helper once you have its answer.
- boo card add <title> --owner <name> [--after 1,2]: plan work for several helpers as cards; Boo starts them and wakes you only to decide.
- boo run --crew <name> <goal>: start a saved crew from .boo/crews; its lead plans the goal as cards. boo run --crew lists them.
Helpers report back on their own as <boo from=... state=...> messages and close when your tab closes. boo help lists the rest.`

function active() {
  return Boolean(process.env.BOO_SOCK && process.env.BOO_PANE_ID) && !existsSync(DISABLED_FLAG)
}

/** Sends one agent_event to Boo's socket. Never throws, gives up after 2s. */
function report(event, fields = {}) {
  if (!active()) return Promise.resolve()
  const msg = { cmd: "agent_event", pane_id: process.env.BOO_PANE_ID, event, agent: "opencode" }
  if (process.env.BOO_TAB_ID) msg.tab_id = process.env.BOO_TAB_ID
  for (const [key, value] of Object.entries(fields)) if (value) msg[key] = value
  return new Promise((resolve) => {
    try {
      const socket = createConnection(process.env.BOO_SOCK)
      const done = () => {
        socket.destroy()
        resolve()
      }
      socket.setTimeout(2000, done)
      socket.on("error", done)
      socket.on("data", done)
      socket.on("connect", () => socket.write(JSON.stringify(msg) + "\n"))
    } catch {
      resolve()
    }
  })
}

export const BooPlugin = async ({ client, directory }) => {
  // The agent's last answer: reported to the agent that started it.
  const lastReply = async (sessionID) => {
    try {
      const res = await client.session.messages({ path: { id: sessionID } })
      const list = Array.isArray(res) ? res : (res?.data ?? [])
      for (let i = list.length - 1; i >= 0; i--) {
        if (list[i]?.info?.role !== "assistant") continue
        const text = (list[i].parts ?? [])
          .filter((part) => part?.type === "text")
          .map((part) => part.text)
          .join("\n")
          .trim()
        if (text) return text.length <= 4000 ? text : text.slice(0, 4000) + "\n..."
      }
    } catch {}
    return undefined
  }

  return {
    event: async ({ event }) => {
      const props = event?.properties ?? {}
      switch (event?.type) {
        case "session.created":
          return report("start", { session_id: props.info?.id, cwd: directory })
        case "session.idle":
          if (!active()) return
          return report("stop", {
            session_id: props.sessionID,
            reply: await lastReply(props.sessionID),
            cwd: directory,
          })
        case "permission.updated":
        case "permission.asked":
          return report("permission", {
            message: props.title || "needs your permission",
            session_id: props.sessionID,
          })
        case "permission.replied":
          return report("working", { session_id: props.sessionID })
        case "session.error": {
          const error = props.error
          // An abort (Escape) is the user's own stop, not a failure.
          if (!error || error.name === "MessageAbortedError") return
          return report("error", {
            message: error.data?.message || error.name,
            session_id: props.sessionID,
          })
        }
      }
    },
    "chat.message": async (input) => report("prompt", { session_id: input?.sessionID, cwd: directory }),
    "tool.execute.before": async (input, output) => {
      if (input?.tool === "question") {
        const question = output?.args?.questions?.[0]?.question
        return report("question", {
          message: question || "has a question",
          tool: "question",
          session_id: input.sessionID,
        })
      }
      return report("tool", { tool: input?.tool, session_id: input?.sessionID })
    },
    "experimental.chat.system.transform": async (_input, output) => {
      if (active() && Array.isArray(output?.system) && !output.system.includes(CREW_CONTEXT)) {
        output.system.push(CREW_CONTEXT)
      }
    },
  }
}
