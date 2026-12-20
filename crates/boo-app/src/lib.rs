//! Boo's application core without a UI: the windows and their workspaces,
//! the session file, the status registry and the control socket's commands.
//!
//! A platform frontend (AppKit, GTK, …) implements [`Frontend`] to run real
//! terminals; [`HeadlessFrontend`] keeps the model only.

pub mod agents;
pub mod agents_doc;
pub mod control;
pub mod events;
pub mod frontend;
pub mod handler;
pub mod headless;
pub mod hooks;
pub mod integration;
pub mod launch;
pub mod paths;
pub mod program_resume;
pub mod pty;
pub mod recording;
pub mod remote_control;
#[cfg(unix)]
pub mod remote_hosts;
pub mod rules_runtime;
pub mod state;
pub mod status;
pub mod tab_moves;
pub mod tasks;
pub mod themes;
pub mod tmux;
pub mod workspace_order;

pub use agents::AgentRuntime;
pub use events::Events;
pub use frontend::{Frontend, HeadlessFrontend, TerminalEvent};
pub use handler::AppHandler;
pub use paths::BooPaths;
pub use pty::PtyFrontend;
pub use state::{AppState, CommandRecord, LoadOptions, Window};
pub use status::{ProcessStatus, Segment, StatusRegistry};
