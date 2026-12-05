//! Profiles for new terminals (Swift's `launchProfile`): before a tab's shell
//! starts, the rules, the workspace default and the global default pick its
//! profile, and the profile's shell, folder and variables shape the launch.

use crate::frontend::Frontend;
use crate::state::AppState;
use boo_core::git_head;
use boo_core::pane::ProfileSource;
use boo_core::profile;
use boo_core::rule_engine::{kube_current_context, kubeconfig_path, launch_context, Ambient, WorkspaceInfo};
use boo_core::rules::{profile_matches, RuleSet};
use boo_core::Id;

/// The local user name, from `$USER` (else `$LOGNAME`).
pub fn local_user() -> String {
    std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).unwrap_or_default()
}

/// Minutes since local midnight.
pub fn local_minute() -> u32 {
    let now = crate::recording::now_unix();
    let local = now + crate::recording::local_utc_offset(now);
    u32::try_from(local.rem_euclid(86_400) / 60).unwrap_or(0)
}

/// The kube context `~/.kube/config` (or `$KUBECONFIG`) selects.
pub fn kube_context(home: &str) -> Option<String> {
    let path = kubeconfig_path(std::env::var("KUBECONFIG").ok().as_deref(), home);
    kube_current_context(&std::fs::read_to_string(path).ok()?)
}

/// What the rules read from outside a tab, only for what some rule uses.
/// `branch` reads the git branch of a folder.
pub fn ambient(rules: &RuleSet, home: &str, folder: &str, branch: &mut dyn FnMut(&str) -> Option<String>) -> Ambient {
    Ambient {
        kube_context: if rules.uses_kube_context() { kube_context(home) } else { None },
        git_branch: if rules.uses_git_branch() && !folder.is_empty() { branch(folder) } else { None },
        minute_of_day: rules.uses_time().then(local_minute),
        user: local_user(),
    }
}

/// Picks the profile of terminal tab `tab` about to start in `cwd`, records
/// it on the tab, and hands its launch to the frontend. Does nothing for a
/// tab that is not in the model.
pub fn prepare(state: &mut AppState, frontend: &mut dyn Frontend, tab: Id, cwd: &str) {
    prepare_in(state, frontend, tab, cwd, false);
}

/// [`prepare`] for an agent task: `profile` (when it names a profile) is the
/// tab's own pick, and the profile's folder is dropped so the task keeps the
/// folder it was opened in (a worktree).
pub fn prepare_task(state: &mut AppState, frontend: &mut dyn Frontend, tab: Id, cwd: &str, profile: Option<&str>) {
    let known = profile.filter(|name| state.profiles.iter().any(|p| p.name == *name));
    if let Some(name) = known {
        for workspace in state.windows.iter_mut().flat_map(|w| w.workspaces.iter_mut()) {
            let Some(pane_id) =
                workspace.panes().values().find(|pane| pane.tabs().iter().any(|t| t.id == tab)).map(|pane| pane.id)
            else {
                continue;
            };
            if let Some(pane) = workspace.pane_mut(pane_id) {
                if let Some(index) = pane.tabs().iter().position(|t| t.id == tab) {
                    pane.set_profile(
                        index,
                        Some(name.to_string()),
                        Some(name.to_string()),
                        Some(ProfileSource::Manual),
                    );
                }
            }
            break;
        }
    }
    prepare_in(state, frontend, tab, cwd, true);
}

fn prepare_in(state: &mut AppState, frontend: &mut dyn Frontend, tab: Id, cwd: &str, keep_cwd: bool) {
    let home = state.paths.home().to_string_lossy().into_owned();
    let global_default = state.settings.default_profile();
    let mut branch = |folder: &str| git_head::branch_at(std::path::Path::new(folder));
    let ambient = ambient(&state.rules, &home, cwd, &mut branch);
    let AppState { windows, profiles, rules, .. } = state;
    for workspace in windows.iter_mut().flat_map(|w| w.workspaces.iter_mut()) {
        let Some(pane_id) =
            workspace.panes().values().find(|pane| pane.tabs().iter().any(|t| t.id == tab)).map(|pane| pane.id)
        else {
            continue;
        };
        let name = workspace.display_name();
        let folder = workspace.folder_path.clone();
        let info = WorkspaceInfo { name: &name, folder: &folder };
        let workspace_default = workspace.settings.default_profile.clone();
        let Some(pane) = workspace.pane_mut(pane_id) else { return };
        let Some(index) = pane.tabs().iter().position(|t| t.id == tab) else { return };
        let state = &pane.tabs()[index].state;
        let context = launch_context(cwd, Some(state), Some(info), &ambient);
        let override_ = state.profile_override.clone();
        let resolved = profile::resolve(
            override_.as_deref(),
            &profile_matches(&context, rules),
            workspace_default.as_deref(),
            global_default.as_deref(),
            profiles,
        );
        let (name, source) = match &resolved {
            Some(found) => (Some(found.profile.name.clone()), Some(found.source.clone())),
            None => (None, None),
        };
        pane.set_profile(index, override_, name, source);
        if let Some(mut spec) = resolved.and_then(|found| found.profile.launch_spec(None, &home)) {
            if keep_cwd {
                spec.cwd = None;
            }
            frontend.prepare_launch(tab, spec);
        }
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_core::profile::ProfileFile;

    #[test]
    fn local_minute_is_within_a_day() {
        assert!(local_minute() < 24 * 60);
    }

    #[test]
    fn ambient_reads_only_what_rules_use() {
        let (rules, _) =
            RuleSet::parse(r#"{"rules":[{"id":"a","when":{"cwd":"/x"},"then":{"profile":"p"}}]}"#).expect("rules");
        let mut asked = false;
        let mut branch = |_: &str| {
            asked = true;
            Some("main".to_string())
        };
        let ambient = ambient(&rules, "/nowhere", "/repo", &mut branch);
        assert!(!asked);
        assert_eq!(ambient.git_branch, None);
        assert_eq!(ambient.minute_of_day, None);
        assert_eq!(ambient.kube_context, None);

        let (rules, _) = RuleSet::parse(r#"{"rules":[{"id":"b","when":{"gitBranch":"main"},"then":{"profile":"p"}}]}"#)
            .expect("rules");
        let mut branch = |_: &str| Some("main".to_string());
        assert_eq!(ambient_of(&rules, &mut branch).git_branch.as_deref(), Some("main"));
    }

    fn ambient_of(rules: &RuleSet, branch: &mut dyn FnMut(&str) -> Option<String>) -> Ambient {
        ambient(rules, "/nowhere", "/repo", branch)
    }

    #[test]
    fn profiles_file_parses_for_launch() {
        let (profiles, problems) =
            ProfileFile::load(r#"{"profiles":[{"name":"p","env":{"A":"1"}}]}"#).expect("profiles");
        assert!(problems.is_empty());
        let spec = profiles[0].launch_spec(None, "/home").expect("spec");
        assert_eq!(spec.env.get("A").map(String::as_str), Some("1"));
    }
}
