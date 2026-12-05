//! The agent jump hotkey (`agentJumpHotkey`): a system-wide shortcut that
//! focuses the next agent waiting for the user, or beeps when none waits.
//! Like Swift's `AgentJumpHotKey`, it is registered only while agents are on.

use eframe::egui;
use serde_json::{json, Value};

use super::quick_terminal::hotkey::GlobalHotkey;
use super::WindowsAction;
use crate::core::GuiCore;

/// The registered hotkey, and why it is not when it should be.
#[derive(Default)]
pub struct AgentJump {
    hotkey: Option<GlobalHotkey>,
    /// The spec last registered (or tried), to notice a change.
    registered: Option<String>,
    /// Why the hotkey is not registered, like Swift's `problem`.
    pub problem: Option<String>,
}

/// Swift names the other likely holder of the keys.
fn taken_note(problem: String) -> String {
    if problem.ends_with("is taken by another app") {
        format!("{problem} or Boo's Quick Terminal")
    } else {
        problem
    }
}

/// The spec to register: none when it is empty or agents are off.
fn wanted(spec: &str, agents_enabled: bool) -> Option<String> {
    let spec = spec.trim();
    (agents_enabled && !spec.is_empty()).then(|| spec.to_string())
}

impl AgentJump {
    /// Registers the hotkey when the settings change; a press jumps.
    pub fn poll(&mut self, ctx: &egui::Context, core: &GuiCore) -> Option<WindowsAction> {
        let wanted = core.read_settings(|s| wanted(&s.agent_jump_hotkey(), s.agents_enabled()));
        if self.registered != wanted {
            self.hotkey = None;
            self.problem = None;
            if let Some(spec) = &wanted {
                match GlobalHotkey::register(spec, ctx) {
                    Ok(hotkey) => self.hotkey = Some(hotkey),
                    Err(problem) => self.problem = Some(taken_note(problem)),
                }
            }
            self.registered = wanted;
        }
        if !self.hotkey.as_ref().is_some_and(GlobalHotkey::take_pressed) {
            return None;
        }
        let reply = core.control("agent_jump", json!({}));
        if reply.get("ok").and_then(Value::as_bool) != Some(true) {
            crate::native::beep::beep();
            return None;
        }
        // The jump made the agent's window the key window: the app brings
        // that window forward, whichever it is.
        Some(WindowsAction::FocusKeyWindow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hotkey_is_wanted_only_with_agents_on_and_a_spec() {
        assert_eq!(wanted("cmd+shift+j", true), Some("cmd+shift+j".into()));
        assert_eq!(wanted(" opt+j ", true), Some("opt+j".into()));
        assert_eq!(wanted("cmd+shift+j", false), None);
        assert_eq!(wanted("", true), None);
        assert_eq!(wanted("  ", true), None);
    }

    #[test]
    fn a_taken_hotkey_names_the_quick_terminal() {
        assert_eq!(
            taken_note("opt+j is taken by another app".into()),
            "opt+j is taken by another app or Boo's Quick Terminal"
        );
        assert_eq!(taken_note("\"x\" is not a valid shortcut".into()), "\"x\" is not a valid shortcut");
    }
}
