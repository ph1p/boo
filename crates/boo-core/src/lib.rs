//! Boo's platform-independent models: ids, the split tree of panes, and the
//! session snapshot (`~/.boo/session.json`).

pub mod agents;
pub mod broadcast;
pub mod closed;
pub mod content;
pub mod focus_history;
pub mod git_branches;
pub mod git_head;
pub mod id;
pub mod log;
pub mod orchestrator_events;
pub mod pane;
pub mod path;
pub mod process;
pub mod profile;
pub mod program_resume;
pub mod recent;
pub mod recipe;
pub mod redact;
pub mod remote;
pub mod review;
pub mod rule_engine;
pub mod rules;
pub mod session;
pub mod session_convert;
pub mod settings;
pub mod sidebar_layout;
pub mod split_tree;
pub mod status_layout;
pub mod sync;
pub mod tab_drop;
pub mod tmux;
pub mod workspace;
pub mod worktree;

pub use id::Id;
pub use split_tree::{PaneDirection, Rect, Size, Slot, SplitDirection, SplitTree};
