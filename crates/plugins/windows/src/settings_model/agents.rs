use super::*;

pub(super) const AGENTS: &[Group] = &[
    Group {
        title: "Quick Access",
        fields: &[hotkey("agentJumpHotkey", "Jump to waiting agent", "", "off")
            .help("From any app, brings Boo forward on the next agent that needs you. Like ctrl+opt+j; empty is off.")],
    },
    Group {
        title: "Recovery",
        fields: &[
            str_choice(
                "agentRecovery",
                "After a crash or force quit, agents",
                "resume",
                &[("resume", "Resume"), ("ask", "Ask"), ("off", "Stay closed")],
            ),
            b("resumeAgentsAfterQuit", "Also after a normal quit", false),
            b("resumeAgentsImmediately", "Start agents right away", true),
            b("continueInterruptedAgents", "Continue interrupted work", false),
        ],
    },
];
