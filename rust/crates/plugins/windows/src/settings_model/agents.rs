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
    Group {
        title: "Costs",
        fields: &[b("agentCostTracking", "Track agent costs", false)
            .help("Reads Claude Code transcripts to estimate what agents cost. Off: no transcript is read for costs.")],
    },
    Group {
        title: "Budgets",
        fields: &[
            size("agentBudgetPerTask", "Budget per task", 0.0, 0.0, 10_000.0)
                .unit("USD")
                .help("For one agent session. 0 is off. Budgets only warn."),
            size("agentBudgetPerDay", "Budget per day", 0.0, 0.0, 10_000.0)
                .unit("USD")
                .help("Across all Claude Code sessions today. 0 is off."),
        ],
    },
];
