use super::*;

impl SettingsWindow {
    /// The theme cards, a grid per appearance. Following the system, each
    /// grid fills its own slot (both stay clickable, whichever appearance
    /// is on); otherwise a card applies its theme.
    pub(super) fn theme_cards(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host) {
        let active_dark = ui.ctx().system_theme().map(|t| t == egui::Theme::Dark);
        for picker in themes::pickers(host) {
            let active = picker.key.is_some() && active_dark == Some(picker.dark);
            theme_cards::heading(ui, theme, picker.title, if active { "Active now" } else { "" });
            let fallback = ThemePreview::fallback(picker.dark);
            let cards: Vec<_> = self
                .themes
                .iter()
                .filter(|t| t.dark == picker.dark)
                .map(|t| theme_cards::Card {
                    name: &t.name,
                    custom: t.custom,
                    preview: self.previews.get(&t.name).unwrap_or(&fallback),
                })
                .collect();
            if let Some(name) = theme_cards::grid(ui, theme, &cards, &picker.selected) {
                picker.pick(host, &name);
            }
        }
    }

    /// The custom themes and their editor; the cards follow a saved change.
    pub(super) fn custom_themes(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host) {
        let before = host.app_setting("customThemesV2");
        self.pages.themes.show(ui, theme, host);
        if host.app_setting("customThemesV2") != before {
            self.refresh_themes(host);
        }
    }

    /// The Shortcuts page: every command with its effective shortcut as a
    /// recorder cell, a reset on changed rows, conflicts in red, and "Reset
    /// all" in the heading.
    pub(super) fn shortcut_list(&self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host, query: &str) {
        let mac = cfg!(target_os = "macos");
        let overrides = shortcuts::read_overrides(host);
        let rows = shortcuts::entries(&self.commands, &overrides);
        let conflicts = shortcuts::conflicts(&rows, mac);
        let mut next = overrides.clone();
        let head = form::Head {
            title: "Command Shortcuts",
            link: (!overrides.is_empty()).then_some("Reset all"),
            ..form::Head::default()
        };
        let shown = form::group_with(ui, theme, head, |g| {
            let mut any = false;
            for entry in rows.iter().filter(|e| shortcuts::matches(e, query, mac)) {
                any = true;
                let key = format!("shortcut.{}", entry.id);
                let line = conflicts
                    .get(&entry.id)
                    .map(|others| shortcuts::conflict_line(others))
                    .or_else(|| shortcuts::problem(&key));
                let row = form::Row {
                    label: &entry.title,
                    modified: entry.modified,
                    problem: line.as_deref(),
                    ..form::Row::default()
                };
                g.row_with(row, |ui| {
                    let text = shortcuts::entry_label(entry, mac);
                    match shortcuts::record_cell(ui, theme, &key, &text, Rule::Command, mac) {
                        Some(Capture::Chord(spec)) => {
                            shortcuts::apply_override(&mut next, &entry.id, entry.default.as_deref(), Some(&spec), mac)
                        }
                        Some(Capture::Unbind) => {
                            shortcuts::apply_override(&mut next, &entry.id, entry.default.as_deref(), None, mac)
                        }
                        _ => {}
                    }
                });
                if g.take_reset() {
                    next.remove(&entry.id);
                }
            }
            if !any {
                g.note("No matching commands");
            }
        });
        if shown.link_clicked {
            next.clear();
        }
        if next != overrides {
            shortcuts::write_overrides(host, &next);
        }
    }

    pub(super) fn plugin_list(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host) {
        let plugins = self.plugins.clone();
        form::group(ui, theme, "Installed", |g| {
            if plugins.is_empty() {
                g.note("No plugins");
            }
            for manifest in &plugins {
                let runs = manifest.runs_here();
                let mut enabled = runs && host.is_plugin_enabled(manifest.id);
                let row = form::Row {
                    icon: (!manifest.icon.is_empty()).then(|| boo_plugin::icons::icon(manifest.icon)),
                    label: manifest.name,
                    help: if runs { manifest.description } else { "Not available on this system." },
                    ..form::Row::default()
                };
                let changed = g.row_with(row, |ui| {
                    if !runs {
                        ui.disable();
                    }
                    form::switch(ui, &mut enabled, manifest.name).changed()
                });
                if changed {
                    host.set_plugin_enabled(manifest.id, enabled);
                }
            }
        });
        let profiles: Vec<String> = self.pages.profiles.names();
        for manifest in plugins {
            let tasks = manifest.id == "agents";
            if (manifest.settings.is_empty() && !tasks) || !manifest.runs_here() {
                continue;
            }
            // A disabled plugin keeps its group, greyed: its settings stay
            // readable but do nothing until it is switched on.
            let enabled = host.is_plugin_enabled(manifest.id);
            let open = !self.folded.contains(manifest.id);
            let head = form::Head {
                title: manifest.name,
                subtitle: manifest.description,
                fold: Some(open),
                ..form::Head::default()
            };
            let shown = form::group_with(ui, theme, head, |g| {
                if !enabled {
                    g.ui.disable();
                }
                for field in manifest.settings {
                    self.plugin_field(g, host, manifest.id, field);
                }
                if tasks {
                    task_profile_row(g, host, &profiles);
                }
            });
            if shown.fold_clicked && !self.folded.remove(manifest.id) {
                self.folded.insert(manifest.id.to_string());
            }
        }
    }
}

/// The agents plugin's `taskProfile`: the profile new agent tasks start in.
/// "None" clears the setting.
fn task_profile_row(g: &mut form::Group, host: &mut dyn Host, profiles: &[String]) {
    const NONE: &str = "None";
    let stored = host.plugin_setting("agents", "taskProfile").and_then(|v| v.as_str().map(str::to_string));
    let current = stored.unwrap_or_default();
    let options = std::iter::once((Value::from(""), NONE, current.is_empty()))
        .chain(profiles.iter().map(|name| (Value::from(name.as_str()), name.as_str(), *name == current)));
    let picked = g.row("Profile for New Tasks", "Agent tasks start in this profile.", |ui| {
        let width = control_width(ui);
        choice(ui, "plugin.agents.taskProfile", width, options)
    });
    if let Some(value) = picked {
        let value = if value.as_str().is_some_and(str::is_empty) { Value::Null } else { value };
        host.set_plugin_setting("agents", "taskProfile", value);
    }
}
