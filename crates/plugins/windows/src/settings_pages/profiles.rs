//! The Profiles page: `~/.boo/profiles.json` as a list, the profile new tabs
//! use, and a form for one profile. An empty field inherits.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use boo_core::profile::{default_profile_problems, Profile, ProfileFile};
use boo_plugin::egui::Ui;
use boo_plugin::serde_json::Value;
use boo_plugin::style::{Button, ButtonSize, Icon, Select};
use boo_plugin::{Host, Theme};

use super::{boo_dir, button_bar, mono_field, named, problems, text_field, unique_name, FIELD_WIDTH};
use crate::form;
use crate::themes;

/// `~/.boo/profiles.json` under `home`.
pub fn file(home: &Path) -> PathBuf {
    boo_dir(home).join("profiles.json")
}

/// The cursor styles a profile can name.
pub const CURSORS: &[(&str, &str)] =
    &[("block", "Block"), ("beam", "Bar"), ("underline", "Underline"), ("outline", "Hollow Block")];

/// One line for the list.
pub fn summary(p: &Profile) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(v) = &p.based_on {
        parts.push(format!("based on {v}"));
    }
    parts.extend(p.theme.clone());
    parts.extend(p.font_family.clone());
    if let Some(v) = p.font_size {
        parts.push(format!("{} pt", v as i64));
    }
    if let Some(v) = &p.shader {
        parts.push(if v.is_empty() { "no shader".into() } else { v.clone() });
    }
    parts.extend(p.shell.clone());
    parts.extend(p.cwd.clone());
    if let Some(env) = p.env.as_ref().filter(|e| !e.is_empty()) {
        parts.push(format!("{} env", env.len()));
    }
    if let Some(v) = &p.cursor_style {
        parts.push(format!("{v} cursor"));
    }
    if let Some(v) = &p.badge {
        parts.push(format!("badge {v}"));
    }
    if let Some(v) = p.padding {
        parts.push(format!("padding {}", v as i64));
    }
    parts.join(" \u{b7} ")
}

/// `NAME=value` lines into a map; lines without `=` or a name are skipped.
pub fn parse_env(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (name, value) = line.split_once('=')?;
            let name = name.trim();
            (!name.is_empty()).then(|| (name.to_string(), value.to_string()))
        })
        .collect()
}

pub fn format_env(env: Option<&BTreeMap<String, String>>) -> String {
    env.into_iter().flatten().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\n")
}

/// A profile as the form edits it: text, empty meaning inherit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    /// The name it had on disk; None for a new profile.
    pub original: Option<String>,
    pub name: String,
    pub based_on: String,
    pub theme: String,
    pub font: String,
    pub font_size: String,
    pub cursor: String,
    pub padding: String,
    pub shader: String,
    pub tab_color: String,
    pub badge: String,
    pub shell: String,
    pub cwd: String,
    pub env: String,
    /// Fields the form does not show, kept as they were.
    pub rest: Profile,
}

fn text(value: &Option<String>) -> String {
    value.clone().unwrap_or_default()
}

fn number(value: Option<f64>) -> String {
    value.map(|v| if v.fract() == 0.0 { format!("{}", v as i64) } else { v.to_string() }).unwrap_or_default()
}

fn optional(text: &str) -> Option<String> {
    let t = text.trim();
    (!t.is_empty()).then(|| t.to_string())
}

impl Draft {
    pub fn new(profile: &Profile, original: Option<String>) -> Self {
        Self {
            original,
            name: profile.name.clone(),
            based_on: text(&profile.based_on),
            theme: text(&profile.theme),
            font: text(&profile.font_family),
            font_size: number(profile.font_size),
            cursor: text(&profile.cursor_style),
            padding: number(profile.padding),
            shader: text(&profile.shader),
            tab_color: text(&profile.tab_color),
            badge: text(&profile.badge),
            shell: text(&profile.shell),
            cwd: text(&profile.cwd),
            env: format_env(profile.env.as_ref()),
            rest: profile.clone(),
        }
    }

    /// The profile the form describes, or why it cannot be saved.
    pub fn profile(&self) -> Result<Profile, String> {
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return Err("A profile needs a name.".into());
        }
        let parse = |label: &str, text: &str, range: std::ops::RangeInclusive<f64>| -> Result<Option<f64>, String> {
            let Some(t) = optional(text) else { return Ok(None) };
            match t.parse::<f64>() {
                Ok(v) if range.contains(&v) => Ok(Some(v)),
                _ => Err(format!("{label} must be a number from {} to {}.", range.start(), range.end())),
            }
        };
        let font_size = parse("Font size", &self.font_size, 4.0..=200.0)?;
        let padding = parse("Padding", &self.padding, Profile::PADDING_RANGE)?;
        let tab_color = optional(&self.tab_color);
        if tab_color.as_deref().is_some_and(|c| super::theme_editor::parse_hex(c).is_none()) {
            return Err("Tab color must look like #RRGGBB.".into());
        }
        let env = parse_env(&self.env);
        Ok(Profile {
            name,
            based_on: optional(&self.based_on),
            theme: optional(&self.theme),
            font_family: optional(&self.font),
            font_size,
            cursor_style: optional(&self.cursor),
            padding,
            // An empty shader turns the global shader off, so it is kept
            // only where the profile had it.
            shader: optional(&self.shader).or_else(|| self.rest.shader.as_ref().filter(|s| s.is_empty()).cloned()),
            tab_color,
            badge: optional(&self.badge),
            shell: optional(&self.shell),
            cwd: optional(&self.cwd),
            env: (!env.is_empty()).then_some(env),
            link_target: self.rest.link_target,
        })
    }
}

/// `list` with `profile` saved over `original` (or added). Profiles based on
/// a renamed profile follow the new name.
pub fn saved(list: &[Profile], original: Option<&str>, profile: Profile) -> Result<Vec<Profile>, String> {
    if original != Some(profile.name.as_str()) && list.iter().any(|p| p.name == profile.name) {
        return Err(format!("A profile named \u{201c}{}\u{201d} already exists.", profile.name));
    }
    let mut list = list.to_vec();
    match original.and_then(|old| list.iter().position(|p| p.name == old)) {
        Some(index) => {
            let old = list[index].name.clone();
            if old != profile.name {
                for p in list.iter_mut().filter(|p| p.based_on.as_deref() == Some(old.as_str())) {
                    p.based_on = Some(profile.name.clone());
                }
            }
            list[index] = profile;
        }
        None => list.push(profile),
    }
    Ok(list)
}

/// `list` without `name`; profiles based on it stand on their own.
pub fn removed(list: &[Profile], name: &str) -> Vec<Profile> {
    list.iter()
        .filter(|p| p.name != name)
        .cloned()
        .map(|mut p| {
            if p.based_on.as_deref() == Some(name) {
                p.based_on = None;
            }
            p
        })
        .collect()
}

#[derive(Default)]
pub struct Page {
    path: PathBuf,
    profiles: Vec<Profile>,
    problems: Vec<String>,
    draft: Option<Draft>,
    error: Option<String>,
}

impl Page {
    pub fn load(&mut self, home: &Path) {
        self.path = file(home);
        self.problems.clear();
        self.profiles = match std::fs::read_to_string(&self.path) {
            Ok(text) if !text.trim().is_empty() => match ProfileFile::parse(&text) {
                Ok((profiles, problems)) => {
                    self.problems = problems;
                    profiles
                }
                Err(error) => {
                    self.problems.push(format!("profiles.json is not valid: {error}"));
                    Vec::new()
                }
            },
            _ => Vec::new(),
        };
    }

    pub fn profiles(&self) -> &[Profile] {
        &self.profiles
    }

    /// Every profile a tab can use: the file's, then the ones Boo brings.
    pub fn names(&self) -> Vec<String> {
        boo_core::profile::with_builtins(self.profiles.clone()).into_iter().map(|p| p.name).collect()
    }

    fn write(&mut self, list: Vec<Profile>) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&self.path, ProfileFile::to_text(&list)).map_err(|e| e.to_string())?;
        self.profiles = list;
        Ok(())
    }

    /// Opens a draft for a new profile.
    pub fn add(&mut self) {
        let name = unique_name("New Profile", |n| self.profiles.iter().any(|p| p.name == n));
        self.error = None;
        self.draft = Some(Draft::new(&Profile::new(name), None));
    }

    /// Saves the open draft, keeping `defaultProfile` on a renamed profile.
    pub fn save(&mut self, host: &mut dyn Host) -> Result<(), String> {
        let Some(draft) = self.draft.clone() else { return Ok(()) };
        let profile = draft.profile()?;
        let name = profile.name.clone();
        let list = saved(&self.profiles, draft.original.as_deref(), profile)?;
        self.write(list)?;
        if let Some(old) = draft.original.filter(|old| *old != name) {
            if default_profile(host).as_deref() == Some(old.as_str()) {
                host.set_app_setting("defaultProfile", Value::from(name));
            }
        }
        self.draft = None;
        self.error = None;
        Ok(())
    }

    /// Deletes the profile the draft edits.
    pub fn delete(&mut self, host: &mut dyn Host) -> Result<(), String> {
        let Some(name) = self.draft.as_ref().and_then(|d| d.original.clone()) else {
            self.draft = None;
            return Ok(());
        };
        self.write(removed(&self.profiles, &name))?;
        if default_profile(host).as_deref() == Some(name.as_str()) {
            host.set_app_setting("defaultProfile", Value::Null);
        }
        self.draft = None;
        Ok(())
    }

    pub fn show(&mut self, ui: &mut Ui, theme: &Theme, host: &mut dyn Host) {
        form::description(
            ui,
            theme,
            "A profile overrides parts of the global settings for one tab. Rules switch profiles by host, \
             folder, container or Kubernetes context.",
        );
        let names: HashSet<String> = self.names().into_iter().collect();
        let default = default_profile(host);
        let mut all = self.problems.clone();
        all.extend(default_profile_problems(default.as_deref(), &names));
        problems(ui, theme, &all);

        form::group(ui, theme, "Default", |g| {
            g.row("New tabs use", "Used when no rule matches.", |ui| {
                let mut current = default.clone().unwrap_or_default();
                let options = std::iter::once((String::new(), "None".to_string()))
                    .chain(self.names().into_iter().map(|name| (name.clone(), name)));
                let select = Select::new("boo.settings.profiles.default", &mut current).options(options).width(180.0);
                if ui.add(select).changed() {
                    let value = if current.is_empty() { Value::Null } else { Value::from(current) };
                    host.set_app_setting("defaultProfile", value);
                }
            });
        });

        let editing = self.draft.as_ref().and_then(|d| d.original.clone());
        form::group(ui, theme, "Profiles", |g| {
            if self.profiles.is_empty() {
                g.note("No profiles yet.");
            }
            for profile in &self.profiles {
                let mut detail = summary(profile);
                if default.as_deref() == Some(profile.name.as_str()) {
                    detail = if detail.is_empty() { "Default".into() } else { format!("Default \u{b7} {detail}") };
                }
                let selected = editing.as_deref() == Some(profile.name.as_str());
                if g.item(Some(Icon::User), &profile.name, &detail, selected).clicked() {
                    self.error = None;
                    self.draft = Some(Draft::new(profile, Some(profile.name.clone())));
                }
            }
            button_bar(g, |ui| {
                if ui.add(Button::secondary("Open profiles.json").size(ButtonSize::Sm)).clicked() {
                    if !self.path.exists() {
                        let _ = self.write(self.profiles.clone());
                    }
                    host.open_in_editor(&self.path.to_string_lossy());
                }
                if ui.add(Button::secondary("Add Profile").size(ButtonSize::Sm).icon(Icon::Plus)).clicked() {
                    self.add();
                }
            });
        });

        if self.draft.is_some() {
            self.editor(ui, theme, host);
        }
    }

    fn editor(&mut self, ui: &mut Ui, theme: &Theme, host: &mut dyn Host) {
        let themes: Vec<String> = themes::list(host).into_iter().map(|t| t.name).collect();
        let parents: Vec<String> = self.profiles.iter().map(|p| p.name.clone()).collect();
        let Some(draft) = self.draft.as_mut() else { return };
        let is_new = draft.original.is_none();
        let parents: Vec<String> = parents.into_iter().filter(|p| Some(p) != draft.original.as_ref()).collect();
        let mut action = None;
        form::group(ui, theme, if is_new { "New Profile" } else { "Edit Profile" }, |g| {
            g.row("Name", "", |ui| text_field(ui, "Name", &mut draft.name, "Production", FIELD_WIDTH));
            if !parents.is_empty() || !draft.based_on.is_empty() {
                g.row("Based on", "Empty fields take this profile's value first.", |ui| {
                    inherit_select(ui, "boo.settings.profiles.based", &mut draft.based_on, "None", &parents)
                });
            }
            g.row("Theme", "", |ui| {
                inherit_select(ui, "boo.settings.profiles.theme", &mut draft.theme, "Inherit", &themes)
            });
            g.row("Font", "", |ui| text_field(ui, "Font", &mut draft.font, "Inherit", FIELD_WIDTH));
            g.row("Font size", "Points, 4 to 200.", |ui| {
                text_field(ui, "Font size", &mut draft.font_size, "Inherit", 80.0)
            });
            g.row("Cursor", "", |ui| {
                let options: Vec<(String, String)> =
                    CURSORS.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect();
                let mut current = draft.cursor.clone();
                let select = Select::new("boo.settings.profiles.cursor", &mut current)
                    .options(std::iter::once((String::new(), "Inherit".to_string())).chain(options))
                    .width(180.0);
                if ui.add(select).changed() {
                    draft.cursor = current;
                }
            });
            g.row("Padding", "Points, 0 to 40.", |ui| text_field(ui, "Padding", &mut draft.padding, "Inherit", 80.0));
            g.row("Shader", "A preset name or a GLSL file.", |ui| {
                mono_field(ui, "Shader", &mut draft.shader, "Inherit", FIELD_WIDTH)
            });
            g.row("Tab color", "Replaces the theme's accent on the tab.", |ui| {
                mono_field(ui, "Tab color", &mut draft.tab_color, "#RRGGBB", 100.0)
            });
            g.row("Badge", "A short label next to the tab title.", |ui| {
                text_field(ui, "Badge", &mut draft.badge, "PROD", 120.0)
            });
            g.row("Shell", "New tabs only.", |ui| mono_field(ui, "Shell", &mut draft.shell, "/bin/zsh", FIELD_WIDTH));
            g.row("Directory", "New tabs only.", |ui| {
                mono_field(ui, "Directory", &mut draft.cwd, "~/work", FIELD_WIDTH)
            });
            g.row("Environment", "One NAME=value per line. New tabs only.", |ui| {
                let edit = boo_plugin::egui::TextEdit::multiline(&mut draft.env)
                    .font(boo_plugin::egui::TextStyle::Monospace)
                    .hint_text("NAME=value")
                    .desired_rows(3)
                    .desired_width(FIELD_WIDTH);
                named(ui.add(edit), "Environment")
            });
            if let Some(error) = &self.error {
                g.block(|ui| ui.label(form::SECONDARY.rich(error.as_str()).color(theme.error)));
            }
            button_bar(g, |ui| {
                let can_save = !draft.name.trim().is_empty();
                if ui.add(Button::primary("Save").size(ButtonSize::Sm).enabled(can_save)).clicked() {
                    action = Some(Edit::Save);
                }
                if ui.add(Button::secondary("Cancel").size(ButtonSize::Sm)).clicked() {
                    action = Some(Edit::Cancel);
                }
                if !is_new && ui.add(Button::destructive("Delete").size(ButtonSize::Sm)).clicked() {
                    action = Some(Edit::Delete);
                }
            });
        });
        let result = match action {
            Some(Edit::Save) => self.save(host),
            Some(Edit::Delete) => self.delete(host),
            Some(Edit::Cancel) => {
                self.draft = None;
                Ok(())
            }
            None => Ok(()),
        };
        if let Err(error) = result {
            self.error = Some(error);
        }
    }
}

enum Edit {
    Save,
    Cancel,
    Delete,
}

/// A pop-up over `options` with an empty first choice labeled `none`.
fn inherit_select(ui: &mut Ui, id: &str, value: &mut String, none: &str, options: &[String]) {
    let mut current = value.clone();
    let mut all: Vec<(String, String)> = vec![(String::new(), none.to_string())];
    all.extend(options.iter().map(|o| (o.clone(), o.clone())));
    if !current.is_empty() && !options.contains(&current) {
        all.push((current.clone(), current.clone()));
    }
    if ui.add(Select::new(id, &mut current).options(all).width(180.0)).changed() {
        *value = current;
    }
}

fn default_profile(host: &dyn Host) -> Option<String> {
    host.app_setting("defaultProfile").and_then(|v| v.as_str().map(str::to_string)).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::json;
    use boo_plugin::RecordingHost;

    fn profile(name: &str) -> Profile {
        Profile::new(name)
    }

    #[test]
    fn summary_lists_the_overrides() {
        let mut p = profile("Prod");
        p.theme = Some("Boo Dark".into());
        p.font_size = Some(14.0);
        p.badge = Some("PROD".into());
        p.env = Some(BTreeMap::from([("A".into(), "1".into())]));
        assert_eq!(summary(&p), "Boo Dark \u{b7} 14 pt \u{b7} 1 env \u{b7} badge PROD");
        assert_eq!(summary(&profile("x")), "");
    }

    #[test]
    fn drafts_round_trip() {
        let mut p = profile("Prod");
        p.font_size = Some(13.5);
        p.padding = Some(8.0);
        p.cursor_style = Some("beam".into());
        p.tab_color = Some("#ff0000".into());
        p.env = Some(parse_env("A=1\nB = x=y\n\nbad"));
        let draft = Draft::new(&p, Some("Prod".into()));
        assert_eq!(draft.padding, "8");
        assert_eq!(draft.profile(), Ok(p));
    }

    #[test]
    fn drafts_reject_bad_values() {
        let mut draft = Draft::new(&profile("x"), None);
        draft.font_size = "2".into();
        assert!(draft.profile().unwrap_err().starts_with("Font size"));
        draft.font_size.clear();
        draft.tab_color = "red".into();
        assert!(draft.profile().is_err());
        draft.tab_color.clear();
        draft.name = "  ".into();
        assert_eq!(draft.profile(), Err("A profile needs a name.".into()));
    }

    #[test]
    fn renames_follow_and_deletes_detach() {
        let mut child = profile("Child");
        child.based_on = Some("Base".into());
        let list = vec![profile("Base"), child];
        let renamed = saved(&list, Some("Base"), profile("Root")).unwrap();
        assert_eq!(renamed[0].name, "Root");
        assert_eq!(renamed[1].based_on.as_deref(), Some("Root"));
        assert!(saved(&list, None, profile("Base")).is_err());
        let rest = removed(&renamed, "Root");
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].based_on, None);
    }

    #[test]
    fn saving_writes_the_file_and_moves_the_default() {
        let home = std::env::temp_dir().join(format!("boo-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let mut host = RecordingHost::new();
        let mut page = Page::default();
        page.load(&home);
        page.add();
        page.save(&mut host).unwrap();
        assert_eq!(page.profiles()[0].name, "New Profile");
        host.app_settings.insert("defaultProfile".into(), json!("New Profile"));
        let mut draft = Draft::new(&page.profiles()[0], Some("New Profile".into()));
        draft.name = "Work".into();
        page.draft = Some(draft);
        page.save(&mut host).unwrap();
        assert_eq!(host.app_settings.get("defaultProfile"), Some(&json!("Work")));
        let mut reloaded = Page::default();
        reloaded.load(&home);
        assert_eq!(reloaded.profiles()[0].name, "Work");
        reloaded.draft = Some(Draft::new(&reloaded.profiles()[0].clone(), Some("Work".into())));
        reloaded.delete(&mut host).unwrap();
        assert!(reloaded.profiles().is_empty());
        assert_eq!(host.app_settings.get("defaultProfile"), Some(&Value::Null));
        let _ = std::fs::remove_dir_all(&home);
    }
}
