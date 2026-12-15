//! Plugin enablement, plugin settings, sidebar state and their migrations.

use super::{coerce_bool, json, keys, AppSettings, SettingsStore, AGENTS_PLUGIN_ID, EXPLORER, GIT_PANEL, SIDEBAR};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};

impl<S: SettingsStore> AppSettings<S> {
    pub fn disabled_plugin_ids(&self) -> Vec<String> {
        self.strings(keys::DISABLED_PLUGIN_IDS)
    }

    pub fn set_disabled_plugin_ids(&mut self, ids: &[String]) {
        self.put(keys::DISABLED_PLUGIN_IDS, Value::from(ids.to_vec()));
    }

    pub fn is_plugin_enabled(&self, id: &str) -> bool {
        !self.disabled_plugin_ids().iter().any(|d| d == id)
    }

    pub fn set_plugin_enabled(&mut self, id: &str, enabled: bool) {
        self.set_listed(keys::DISABLED_PLUGIN_IDS, id, !enabled);
    }

    /// Adds `id` to the id list under `key`, or removes it.
    fn set_listed(&mut self, key: &str, id: &str, listed: bool) {
        let mut ids = self.strings(key);
        if listed == ids.iter().any(|i| i == id) {
            return;
        }
        ids.retain(|i| i != id);
        if listed {
            ids.push(id.to_string());
        }
        self.put(key, Value::from(ids));
    }

    /// Takes `old` out of the id list under `key`, putting `new` (once) in
    /// its place when given, without saving. Whether the list changed.
    fn move_listed(&mut self, key: &str, old: &str, new: Option<&str>) -> bool {
        let mut ids = self.strings(key);
        if !ids.iter().any(|i| i == old) {
            return false;
        }
        ids.retain(|i| i != old && Some(i.as_str()) != new);
        ids.extend(new.map(str::to_string));
        self.put_quietly(key, Value::from(ids));
        true
    }

    pub fn agents_enabled(&self) -> bool {
        self.is_plugin_enabled(AGENTS_PLUGIN_ID)
    }

    pub fn set_agents_enabled(&mut self, enabled: bool) {
        self.set_plugin_enabled(AGENTS_PLUGIN_ID, enabled);
    }

    /// Plugin ids in sidebar tab order (`sidebarPluginOrder`).
    pub fn sidebar_tab_order(&self) -> Vec<String> {
        self.strings(keys::SIDEBAR_PLUGIN_ORDER)
    }

    pub fn set_sidebar_tab_order(&mut self, ids: &[String]) {
        self.put(keys::SIDEBAR_PLUGIN_ORDER, Value::from(ids.to_vec()));
    }

    /// Panel ids left out of the sidebar switcher (`sidebarHiddenPanels`).
    /// Their plugins stay on: only the switcher cell goes.
    pub fn hidden_sidebar_panels(&self) -> Vec<String> {
        self.strings(keys::SIDEBAR_HIDDEN_PANELS)
    }

    pub fn is_sidebar_panel_hidden(&self, id: &str) -> bool {
        self.hidden_sidebar_panels().iter().any(|h| h == id)
    }

    pub fn set_sidebar_panel_hidden(&mut self, id: &str, hidden: bool) {
        self.set_listed(keys::SIDEBAR_HIDDEN_PANELS, id, hidden);
    }

    /// Every plugin's settings by plugin id, each an object. Read as Swift's
    /// `as? [String: [String: Any]]`: one non-object entry empties it all.
    pub fn plugin_settings(&self) -> Map<String, Value> {
        match self.object(keys::PLUGIN_SETTINGS) {
            Some(Value::Object(map)) if map.values().all(Value::is_object) => map,
            _ => Map::new(),
        }
    }

    /// Stores without saving the file, as Swift's `pluginSettingsDict` setter.
    pub fn set_plugin_settings(&mut self, all: Map<String, Value>) {
        self.put_quietly(keys::PLUGIN_SETTINGS, Value::Object(all));
    }

    /// One plugin's settings.
    pub fn plugin_settings_for(&self, plugin_id: &str) -> Map<String, Value> {
        match self.plugin_settings().remove(plugin_id) {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        }
    }

    pub fn plugin_value(&self, plugin_id: &str, key: &str) -> Option<Value> {
        self.plugin_settings_for(plugin_id).remove(key)
    }

    pub fn plugin_bool(&self, plugin_id: &str, key: &str, default: bool) -> bool {
        self.plugin_value(plugin_id, key).as_ref().and_then(json::swift_bool).unwrap_or(default)
    }

    pub fn plugin_string(&self, plugin_id: &str, key: &str, default: &str) -> String {
        match self.plugin_value(plugin_id, key) {
            Some(Value::String(s)) => s,
            _ => default.to_string(),
        }
    }

    pub fn plugin_double(&self, plugin_id: &str, key: &str, default: f64) -> f64 {
        self.plugin_value(plugin_id, key).and_then(|v| v.as_f64()).unwrap_or(default)
    }

    /// Sets one plugin setting and saves the file.
    pub fn set_plugin_setting(&mut self, plugin_id: &str, key: &str, value: Value) {
        let mut all = self.plugin_settings();
        let mut plugin = match all.remove(plugin_id) {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        plugin.insert(key.to_string(), value);
        all.insert(plugin_id.to_string(), Value::Object(plugin));
        self.set_plugin_settings(all);
        let _ = self.save_to_file();
    }

    fn sidebar_value(&self, key: &str) -> Option<Value> {
        self.plugin_value(SIDEBAR, key)
    }

    /// Section heights by section id.
    pub fn sidebar_section_heights(&self) -> BTreeMap<String, f64> {
        let Some(Value::Object(map)) = self.sidebar_value("sectionHeights") else {
            return BTreeMap::new();
        };
        map.iter().map(|(k, v)| v.as_f64().map(|v| (k.clone(), v))).collect::<Option<_>>().unwrap_or_default()
    }

    /// Section order by plugin id.
    pub fn sidebar_section_order(&self) -> BTreeMap<String, Vec<String>> {
        let Some(Value::Object(map)) = self.sidebar_value("sectionOrder") else {
            return BTreeMap::new();
        };
        map.iter()
            .map(|(k, v)| json::string_array(v).map(|ids| (k.clone(), ids)))
            .collect::<Option<_>>()
            .unwrap_or_default()
    }

    pub fn sidebar_global_expanded_section_ids(&self) -> BTreeSet<String> {
        self.sidebar_value("globalExpandedSectionIDs")
            .as_ref()
            .and_then(json::string_array)
            .into_iter()
            .flatten()
            .collect()
    }

    pub fn sidebar_global_user_collapsed_section_ids(&self) -> BTreeSet<String> {
        self.sidebar_value("globalUserCollapsedSectionIDs")
            .as_ref()
            .and_then(json::string_array)
            .into_iter()
            .flatten()
            .collect()
    }

    pub fn sidebar_global_selected_plugin_tab_id(&self) -> Option<String> {
        match self.sidebar_value("globalSelectedPluginTabID") {
            Some(Value::String(id)) => Some(id),
            _ => None,
        }
    }

    /// Scroll offsets `(x, y)` by key; entries without two numbers are skipped.
    pub fn sidebar_global_scroll_offsets(&self) -> BTreeMap<String, (f64, f64)> {
        let Some(Value::Object(map)) = self.sidebar_value("globalScrollOffsets") else {
            return BTreeMap::new();
        };
        let numbers: Option<Vec<(String, Vec<f64>)>> = map
            .iter()
            .map(|(k, v)| {
                let items = v.as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<f64>>>()?;
                Some((k.clone(), items))
            })
            .collect();
        numbers.unwrap_or_default().into_iter().filter_map(|(k, v)| (v.len() == 2).then(|| (k, (v[0], v[1])))).collect()
    }

    /// Saves the sidebar's section layout under the `__sidebar` plugin
    /// settings; the optional global state is kept when None.
    pub fn save_sidebar_state(
        &mut self,
        heights: &BTreeMap<String, f64>,
        order: &BTreeMap<String, Vec<String>>,
        global_expanded_section_ids: Option<&BTreeSet<String>>,
        global_user_collapsed_section_ids: Option<&BTreeSet<String>>,
        global_selected_plugin_tab_id: Option<&str>,
        global_scroll_offsets: Option<&BTreeMap<String, (f64, f64)>>,
    ) {
        let mut sidebar = self.plugin_settings_for(SIDEBAR);
        let heights: Map<String, Value> = heights.iter().map(|(k, v)| (k.clone(), json::num(*v))).collect();
        sidebar.insert("sectionHeights".into(), Value::Object(heights));
        let order: Map<String, Value> = order.iter().map(|(k, v)| (k.clone(), Value::from(v.clone()))).collect();
        sidebar.insert("sectionOrder".into(), Value::Object(order));
        if let Some(ids) = global_expanded_section_ids {
            sidebar.insert("globalExpandedSectionIDs".into(), Value::from(ids.iter().cloned().collect::<Vec<_>>()));
        }
        if let Some(ids) = global_user_collapsed_section_ids {
            sidebar
                .insert("globalUserCollapsedSectionIDs".into(), Value::from(ids.iter().cloned().collect::<Vec<_>>()));
        }
        if let Some(id) = global_selected_plugin_tab_id {
            sidebar.insert("globalSelectedPluginTabID".into(), Value::from(id));
        }
        if let Some(offsets) = global_scroll_offsets {
            let offsets: Map<String, Value> = offsets
                .iter()
                .map(|(k, (x, y))| (k.clone(), Value::Array(vec![json::num(*x), json::num(*y)])))
                .collect();
            sidebar.insert("globalScrollOffsets".into(), Value::Object(offsets));
        }
        let mut all = self.plugin_settings();
        all.insert(SIDEBAR.into(), Value::Object(sidebar));
        self.set_plugin_settings(all);
        let _ = self.save_to_file();
    }

    /// Whether SSH ControlMaster sharing was approved; None until asked.
    pub fn ssh_control_master_approved(&self) -> Option<bool> {
        self.object(keys::SSH_CONTROL_MASTER_APPROVED).map(|value| coerce_bool(&value))
    }

    pub fn set_ssh_control_master_approved(&mut self, value: Option<bool>) {
        self.put(keys::SSH_CONTROL_MASTER_APPROVED, value.map_or(Value::Null, Value::Bool));
    }

    /// Moves a plugin's settings, sidebar order, selection, tab order and
    /// disabled state from `old_id` to `new_id` (a renamed plugin).
    pub fn migrate_plugin_identity(&mut self, old_id: &str, new_id: &str) {
        if old_id == new_id {
            return;
        }
        let mut changed = false;
        let mut all = self.plugin_settings();
        if !all.contains_key(new_id) {
            if let Some(old) = all.get(old_id).cloned() {
                all.insert(new_id.into(), old);
                changed = true;
            }
        }
        if let Some(Value::Object(sidebar)) = all.get_mut(SIDEBAR) {
            let order = sidebar.get("sectionOrder").and_then(Value::as_object).filter(|order| {
                order.values().all(|ids| json::string_array(ids).is_some())
                    && !order.contains_key(new_id)
                    && order.contains_key(old_id)
            });
            if let Some(mut order) = order.cloned() {
                if let Some(old) = order.remove(old_id) {
                    order.insert(new_id.into(), old);
                }
                sidebar.insert("sectionOrder".into(), Value::Object(order));
                changed = true;
            }
            if sidebar.get("globalSelectedPluginTabID").and_then(Value::as_str) == Some(old_id) {
                sidebar.insert("globalSelectedPluginTabID".into(), Value::from(new_id));
                changed = true;
            }
        }
        if changed {
            self.set_plugin_settings(all);
        }
        let order = self.sidebar_tab_order();
        let migrated: Vec<String> =
            order.iter().map(|id| if id == old_id { new_id.into() } else { id.clone() }).collect();
        if migrated != order {
            let mut seen = HashSet::new();
            let deduped: Vec<String> = migrated.into_iter().filter(|id| seen.insert(id.clone())).collect();
            self.put_quietly(keys::SIDEBAR_PLUGIN_ORDER, Value::from(deduped));
            changed = true;
        }
        changed |= self.move_listed(keys::DISABLED_PLUGIN_IDS, old_id, Some(new_id));
        changed |= self.move_listed(keys::SIDEBAR_HIDDEN_PANELS, old_id, Some(new_id));
        if changed {
            let _ = self.save_to_file();
        }
    }

    /// Moves a saved layout off a retired built-in sidebar panel onto `into`:
    /// strip order, section order and the selected tab follow it, its hidden
    /// mark and saved sizes go. Hiding a built-in panel never disabled a
    /// plugin, so `into` stays enabled. Saves only when something changed.
    pub fn retire_sidebar_panel(&mut self, old_id: &str, into: &str) {
        if old_id == into {
            return;
        }
        let mut changed = false;
        let mut all = self.plugin_settings();
        if all.remove(old_id).is_some() {
            changed = true;
        }
        if let Some(Value::Object(sidebar)) = all.get_mut(SIDEBAR) {
            if let Some(Value::Object(order)) = sidebar.get_mut("sectionOrder") {
                if let Some(old) = order.remove(old_id) {
                    order.entry(into.to_string()).or_insert(old);
                    changed = true;
                }
            }
            if sidebar.get("globalSelectedPluginTabID").and_then(Value::as_str) == Some(old_id) {
                sidebar.insert("globalSelectedPluginTabID".into(), Value::from(into));
                changed = true;
            }
        }
        if changed {
            self.set_plugin_settings(all);
        }
        let order = self.sidebar_tab_order();
        if order.iter().any(|id| id == old_id) {
            let mut seen = HashSet::new();
            let migrated: Vec<String> = order
                .into_iter()
                .map(|id| if id == old_id { into.to_string() } else { id })
                .filter(|id| seen.insert(id.clone()))
                .collect();
            self.put_quietly(keys::SIDEBAR_PLUGIN_ORDER, Value::from(migrated));
            changed = true;
        }
        changed |= self.move_listed(keys::DISABLED_PLUGIN_IDS, old_id, None);
        changed |= self.move_listed(keys::SIDEBAR_HIDDEN_PANELS, old_id, None);
        if changed {
            let _ = self.save_to_file();
        }
    }

    /// Once: moves the old `statusBarShowGitBranch`, `showHiddenFiles` and
    /// `explorerIconsEnabled` keys into plugin settings.
    pub fn migrate_plugin_settings(&mut self) {
        if self.bool_or(keys::MIGRATED_PLUGIN_SETTINGS, false) {
            return;
        }
        let mut all = self.plugin_settings();
        let mut merge = |plugin: &str, entries: Vec<(&str, bool)>| {
            if entries.is_empty() {
                return;
            }
            let mut map = match all.remove(plugin) {
                Some(Value::Object(map)) => map,
                _ => Map::new(),
            };
            for (key, value) in entries {
                map.insert(key.into(), Value::Bool(value));
            }
            all.insert(plugin.into(), Value::Object(map));
        };
        let old = |key: &str| self.object(key).map(|value| coerce_bool(&value));
        merge(GIT_PANEL, old(keys::STATUS_BAR_SHOW_GIT_BRANCH).map(|v| ("showBranch", v)).into_iter().collect());
        let explorer: Vec<(&str, bool)> = [
            old(keys::SHOW_HIDDEN_FILES).map(|v| ("showHiddenFiles", v)),
            old(keys::EXPLORER_ICONS_ENABLED).map(|v| ("showIcons", v)),
        ]
        .into_iter()
        .flatten()
        .collect();
        merge(EXPLORER, explorer);
        self.set_plugin_settings(all);
        self.put_quietly(keys::MIGRATED_PLUGIN_SETTINGS, Value::Bool(true));
        let _ = self.save_to_file();
    }

    /// Disables each of `ids` (the plugins whose manifest says off by
    /// default) once, so a user who enables one keeps it enabled.
    pub fn apply_default_off_plugins(&mut self, ids: &[&str]) {
        let applied = self.strings(keys::DEFAULT_OFF_PLUGINS_APPLIED);
        let pending: Vec<String> =
            ids.iter().filter(|id| !applied.iter().any(|a| a == *id)).map(|s| s.to_string()).collect();
        if pending.is_empty() {
            return;
        }
        let mut disabled = self.disabled_plugin_ids();
        for id in &pending {
            if !disabled.contains(id) {
                disabled.push(id.clone());
            }
        }
        self.put_quietly(keys::DISABLED_PLUGIN_IDS, Value::from(disabled));
        let mut all_applied = applied;
        all_applied.extend(pending);
        self.put_quietly(keys::DEFAULT_OFF_PLUGINS_APPLIED, Value::from(all_applied));
        let _ = self.save_to_file();
    }
}
