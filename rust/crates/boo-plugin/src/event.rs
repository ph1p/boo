//! Events the host sends to every enabled plugin (Swift's `PluginEvent`).

use boo_core::id::Id;
use boo_core::remote::RemoteSessionType;

#[derive(Clone, Debug, PartialEq)]
pub enum PluginEvent {
    /// The focused terminal's working directory changed.
    CwdChanged {
        tab: Id,
        cwd: String,
    },
    /// The focused terminal entered or left a remote session.
    RemoteSessionChanged {
        tab: Id,
        session: Option<RemoteSessionType>,
    },
    /// The focused terminal's foreground process changed (`""`: the shell).
    ProcessChanged {
        tab: Id,
        process: String,
    },
    TerminalCreated {
        tab: Id,
    },
    TerminalClosed {
        tab: Id,
    },
    /// Another tab took focus.
    FocusChanged {
        tab: Id,
    },
    /// The shell integration reported a command start.
    CommandStarted {
        tab: Id,
        command: String,
    },
    /// The shell integration reported a command end.
    CommandEnded {
        tab: Id,
        command: String,
        exit_code: Option<i32>,
        seconds: f64,
        /// The tab's working directory when it ended (`""` if unknown).
        cwd: String,
    },
    /// The active workspace changed.
    WorkspaceChanged {
        folder: String,
    },
    /// A setting changed: `plugin` is `None` for an app setting.
    SettingChanged {
        plugin: Option<String>,
        key: String,
    },
    /// The theme changed.
    ThemeChanged,
}

impl PluginEvent {
    /// The tab the event is about, if any.
    pub fn tab(&self) -> Option<Id> {
        match self {
            Self::CwdChanged { tab, .. }
            | Self::RemoteSessionChanged { tab, .. }
            | Self::ProcessChanged { tab, .. }
            | Self::TerminalCreated { tab }
            | Self::TerminalClosed { tab }
            | Self::FocusChanged { tab }
            | Self::CommandStarted { tab, .. }
            | Self::CommandEnded { tab, .. } => Some(*tab),
            Self::WorkspaceChanged { .. } | Self::SettingChanged { .. } | Self::ThemeChanged => None,
        }
    }
}
