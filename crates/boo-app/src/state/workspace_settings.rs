//! Changing one workspace's settings overrides.

use boo_core::content::ContentType;
use boo_core::pane::ProfileSource;
use boo_core::profile;
use boo_core::workspace::WorkspaceSettings;
use boo_core::Id;

use super::AppState;

impl AppState {
    /// Replaces workspace `id`'s settings; false when nothing changed. Its
    /// terminal tabs that run a default profile (not picked by hand, not
    /// set by a rule) follow a new default profile at once, as Swift did.
    pub fn set_workspace_settings(&mut self, id: Id, settings: WorkspaceSettings) -> bool {
        let global = self.settings.default_profile();
        let profiles = &self.profiles;
        let Some(ws) = self.windows.iter_mut().flat_map(|w| w.workspaces.iter_mut()).find(|ws| ws.id == id) else {
            return false;
        };
        if ws.settings == settings {
            return false;
        }
        let new_default = settings.default_profile != ws.settings.default_profile;
        ws.settings = settings;
        if !new_default {
            return true;
        }
        let resolved = profile::resolve(None, &[], ws.settings.default_profile.as_deref(), global.as_deref(), profiles)
            .map(|found| (found.profile.name, found.source));
        let (name, source) = resolved.unzip();
        let panes: Vec<Id> = ws.panes().keys().copied().collect();
        for pane in panes {
            let Some(pane) = ws.pane_mut(pane) else { continue };
            for index in 0..pane.tabs().len() {
                let tab = &pane.tabs()[index];
                let follows = matches!(
                    tab.state.profile_source,
                    None | Some(ProfileSource::WorkspaceDefault | ProfileSource::GlobalDefault)
                );
                if tab.content_type() != ContentType::Terminal || tab.state.profile_override.is_some() || !follows {
                    continue;
                }
                pane.set_profile(index, None, name.clone(), source.clone());
            }
        }
        true
    }
}
