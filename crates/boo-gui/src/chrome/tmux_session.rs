//! An attached tmux session in the workspace lists, as Swift's session
//! chip: the windows it shows form a group named after the session, whose
//! header menu lists them and acts on the session (open a window left
//! closed, a new window, switch session, detach, kill). Also the dialogs
//! that ask which windows to open on attach and before a kill.
//!
//! The groups exist only while the session is attached and are never
//! saved; group operations on them do nothing but fold.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use boo_app::tmux::{self, SessionOp, SessionView};
use boo_core::pane::WorkspaceColor;
use boo_core::workspace::WorkspaceGroup;
use boo_core::Id;
use boo_plugin::menu::MenuItem;
use boo_plugin::style::{Icon, Space, Type};
use boo_plugin::ui::{form, Dialog, Outcome};
use eframe::egui;

use super::workspace_menu::{Choice, Menu};
use super::{ChromeAction, Cx, Part, Slot};
use crate::plugin_host::PluginHost;

/// Starts the id of a session's group; the gateway tab's id follows.
const PREFIX: &str = "tmux:";

/// The folded session groups, by group id.
fn folded() -> &'static Mutex<HashSet<String>> {
    static FOLDED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    FOLDED.get_or_init(Default::default)
}

/// Whether `group` is a tmux session's group.
pub fn is_session(group: &str) -> bool {
    group.starts_with(PREFIX)
}

fn gateway(group: &str) -> Option<Id> {
    group.strip_prefix(PREFIX)?.parse().ok()
}

/// Folds or unfolds a session's group.
pub fn toggle(group: &str) {
    let mut folded = folded().lock().unwrap_or_else(|e| e.into_inner());
    if !folded.remove(group) {
        folded.insert(group.to_string());
    }
}

/// `groups` with a group for each attached tmux session, holding the
/// workspaces that show its windows (taken out of any other group).
pub fn with_sessions(groups: Vec<WorkspaceGroup>) -> Vec<WorkspaceGroup> {
    let sessions = tmux::sessions();
    if sessions.is_empty() {
        return groups;
    }
    let folded = folded().lock().unwrap_or_else(|e| e.into_inner()).clone();
    add(groups, &sessions, &folded)
}

fn add(mut groups: Vec<WorkspaceGroup>, sessions: &[SessionView], folded: &HashSet<String>) -> Vec<WorkspaceGroup> {
    for session in sessions {
        let members: Vec<String> = session.windows.iter().map(|(workspace, _)| workspace.to_string()).collect();
        if members.is_empty() {
            continue;
        }
        for group in &mut groups {
            group.members.retain(|member| !members.contains(member));
        }
        let id = format!("{PREFIX}{}", session.gateway);
        groups.push(WorkspaceGroup {
            is_collapsed: folded.contains(&id),
            id,
            name: format!("tmux \u{b7} {}", session.label),
            members,
            color: WorkspaceColor::None,
            custom_color_hex: None,
        });
    }
    groups
}

fn tmux_op(gateway: Id, op: SessionOp) -> Choice {
    Choice::Do(ChromeAction::Tmux { gateway, op })
}

/// The session menu of group `group`; false when it is no session's.
pub fn items(menu: &mut Menu, group: &WorkspaceGroup) -> bool {
    let Some(gateway) = gateway(&group.id) else { return false };
    let Some(session) = tmux::sessions().into_iter().find(|session| session.gateway == gateway) else {
        return false;
    };
    for (workspace, name) in &session.windows {
        menu.add(MenuItem::new("", name), Choice::Do(ChromeAction::ShowWorkspace(*workspace)));
    }
    if !session.unopened.is_empty() {
        menu.submenu("Open Window", |menu| {
            for (window, name) in &session.unopened {
                menu.action(name, tmux_op(gateway, SessionOp::OpenWindow(window.clone())));
            }
        });
    }
    menu.separator();
    menu.add(MenuItem::new("", "New Window").icon(Icon::Plus), tmux_op(gateway, SessionOp::NewWindow));
    if !session.sessions.is_empty() {
        menu.submenu("Switch Session", |menu| {
            for name in &session.sessions {
                menu.action(name, tmux_op(gateway, SessionOp::SwitchSession(name.clone())));
            }
        });
    }
    let fold = if group.is_collapsed { "Expand" } else { "Collapse" };
    menu.action(
        fold,
        Choice::Do(ChromeAction::Workspace(super::workspace_ops::WorkspaceOp::ToggleGroup(group.id.clone()))),
    );
    menu.separator();
    menu.action("Detach", tmux_op(gateway, SessionOp::Detach));
    menu.add(MenuItem::new("", "Kill Session\u{2026}").icon(Icon::Trash), tmux_op(gateway, SessionOp::AskKill));
    true
}

/// Asks which windows of a session with many to open on attach, and
/// before a session is killed.
#[derive(Debug, Default)]
pub struct TmuxDialogs {
    /// The windows ticked in the chooser, for this gateway.
    picked: Option<(Id, Vec<String>)>,
}

impl Part for TmuxDialogs {
    fn id(&self) -> &'static str {
        "tmux-dialogs"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn modal(&self, _cx: &Cx) -> bool {
        tmux::kill_asked().is_some() || tmux::sessions().iter().any(|session| session.choosing.is_some())
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, _cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let sessions = tmux::sessions();
        if let Some(gateway) = tmux::kill_asked() {
            let Some(session) = sessions.iter().find(|session| session.gateway == gateway) else { return Vec::new() };
            return kill(ui.ctx(), session);
        }
        let Some((session, choices)) = sessions.iter().find_map(|session| Some((session, session.choosing.as_ref()?)))
        else {
            self.picked = None;
            return Vec::new();
        };
        let gateway = session.gateway;
        if self.picked.as_ref().is_none_or(|(id, _)| *id != gateway) {
            let active = choices.iter().filter(|choice| choice.active).map(|choice| choice.id.clone()).collect();
            self.picked = Some((gateway, active));
        }
        let Some((_, picked)) = self.picked.as_mut() else { return Vec::new() };
        let title = format!("Open which windows of tmux \u{201c}{}\u{201d}?", session.label);
        let message =
            format!("The session has {} windows. The others stay in the session menu, ready to open.", choices.len());
        let outcome = Dialog::alert("tmux-choose", &title)
            .icon(Icon::SquareTerminal)
            .message(&message)
            .primary("Open Selected")
            .enabled(!picked.is_empty())
            .alternate("Open All")
            .cancel(Some("Only the Current One"))
            .show(ui.ctx(), |ui, theme| {
                egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                    for choice in choices {
                        let mut on = picked.contains(&choice.id);
                        let changed = ui
                            .horizontal(|ui| {
                                let changed = form::switch(ui, &mut on, &choice.name).changed();
                                ui.add_space(Space::SM);
                                ui.label(Type::Body.rich(&choice.name).color(theme.text));
                                changed
                            })
                            .inner;
                        if changed {
                            picked.retain(|id| *id != choice.id);
                            if on {
                                picked.push(choice.id.clone());
                            }
                        }
                    }
                });
            });
        let chosen = match outcome {
            Outcome::Open => return Vec::new(),
            Outcome::Confirm => Some(picked.clone()),
            Outcome::Alternate => None,
            Outcome::Cancel => Some(Vec::new()),
        };
        self.picked = None;
        vec![ChromeAction::Tmux { gateway, op: SessionOp::Choose(chosen) }]
    }
}

fn kill(ctx: &egui::Context, session: &SessionView) -> Vec<ChromeAction> {
    let title = format!("Kill tmux session \u{201c}{}\u{201d}?", session.label);
    let windows = session.windows.len() + session.unopened.len();
    let message = if windows == 1 {
        "Its window and every program running in it end. Detach instead to keep it running.".to_string()
    } else {
        format!("Its {windows} windows and every program running in them end. Detach instead to keep them running.")
    };
    let outcome = Dialog::alert("tmux-kill", &title)
        .icon(Icon::Trash)
        .message(&message)
        .primary("Kill Session")
        .destructive(true)
        .ask(ctx);
    let op = match outcome {
        Outcome::Open => return Vec::new(),
        Outcome::Confirm => SessionOp::Kill,
        Outcome::Alternate | Outcome::Cancel => SessionOp::CancelKill,
    };
    vec![ChromeAction::Tmux { gateway: session.gateway, op }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(gateway: Id, windows: &[Id]) -> SessionView {
        SessionView {
            gateway,
            label: "work".into(),
            windows: windows.iter().map(|id| (*id, "w".to_string())).collect(),
            unopened: Vec::new(),
            sessions: Vec::new(),
            choosing: None,
        }
    }

    #[test]
    fn a_session_takes_its_windows_out_of_other_groups() {
        let (a, b, c, gateway) = (Id::new(), Id::new(), Id::new(), Id::new());
        let saved = WorkspaceGroup::new("mine", vec![a.to_string(), b.to_string()]);
        let mut folded = HashSet::new();
        folded.insert(format!("{PREFIX}{gateway}"));
        let groups = add(vec![saved], &[session(gateway, &[b, c]), session(Id::new(), &[])], &folded);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].members, [a.to_string()]);
        assert_eq!(groups[1].members, [b.to_string(), c.to_string()]);
        assert_eq!(groups[1].name, "tmux \u{b7} work");
        assert!(groups[1].is_collapsed);
        assert!(is_session(&groups[1].id));
        assert_eq!(super::gateway(&groups[1].id), Some(gateway));
    }
}
