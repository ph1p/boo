//! `~/.boo/profiles.json`: named overlays on the global settings, applied to
//! one tab's terminal, and the order a tab's profile is picked in.

use crate::pane::ProfileSource;
use crate::path::expanding_tilde;
use crate::rules::ProfileMatch;
use crate::settings::{json, CursorStyle, LinkTarget};
use crate::workspace::Rgb;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// A named overlay on the global settings. Every `None` field inherits the
/// app settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub name: String,
    /// A theme name from Settings → Theme (built-in or custom).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    /// A shader preset name or a path to a GLSL file; "" turns the global shader off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shader: Option<String>,
    /// Runs instead of the login shell in new tabs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    /// Starting directory for new tabs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_target: Option<LinkTarget>,
    /// "block", "beam", "underline" or "outline".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_style: Option<String>,
    /// "#RRGGBB" for the tab's accent line and badge; replaces the theme's accent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_color: Option<String>,
    /// A short label shown next to the tab title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    /// Space between the terminal text and the pane's edge, in points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<f64>,
    /// The profile whose fields fill the ones this profile leaves out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub based_on: Option<String>,
}

/// How a new tab's terminal starts: a command typed into its shell, a working
/// directory and extra environment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchSpec {
    /// Typed into the shell as soon as it starts (no trailing newline).
    pub command: Option<String>,
    /// Overrides the tab's working directory.
    pub cwd: Option<String>,
    /// Added to the shell's environment.
    pub env: BTreeMap<String, String>,
    /// Runs instead of the login shell (via `/bin/sh -c`).
    pub program: Option<String>,
}

impl Profile {
    /// The range `padding` must lie in.
    pub const PADDING_RANGE: std::ops::RangeInclusive<f64> = 0.0..=40.0;

    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), ..Self::default() }
    }

    /// This profile with `parent`'s values in every field it leaves out.
    /// `env` merges per key; this profile's variables win.
    pub fn filling(&self, parent: &Profile) -> Profile {
        let mut p = self.clone();
        let fill = |own: &Option<String>, theirs: &Option<String>| own.clone().or_else(|| theirs.clone());
        p.theme = fill(&self.theme, &parent.theme);
        p.font_family = fill(&self.font_family, &parent.font_family);
        p.font_size = self.font_size.or(parent.font_size);
        p.shader = fill(&self.shader, &parent.shader);
        p.shell = fill(&self.shell, &parent.shell);
        p.cwd = fill(&self.cwd, &parent.cwd);
        p.link_target = self.link_target.or(parent.link_target);
        p.cursor_style = fill(&self.cursor_style, &parent.cursor_style);
        p.tab_color = fill(&self.tab_color, &parent.tab_color);
        p.badge = fill(&self.badge, &parent.badge);
        p.padding = self.padding.or(parent.padding);
        if self.env.is_some() || parent.env.is_some() {
            let mut env = parent.env.clone().unwrap_or_default();
            env.extend(self.env.clone().unwrap_or_default());
            p.env = Some(env);
        }
        p
    }

    /// What a new tab with this profile starts with; `base` unchanged when the
    /// profile sets no shell, cwd or env. `home` expands a leading `~` in `cwd`.
    pub fn launch_spec(&self, base: Option<LaunchSpec>, home: &str) -> Option<LaunchSpec> {
        let has_env = self.env.as_ref().is_some_and(|env| !env.is_empty());
        if self.shell.is_none() && self.cwd.is_none() && !has_env {
            return base;
        }
        let mut spec = base.unwrap_or_default();
        if spec.program.is_none() {
            spec.program = self.shell.clone().filter(|s| !s.is_empty());
        }
        if spec.cwd.is_none() {
            spec.cwd = self.cwd.as_deref().filter(|s| !s.is_empty()).map(|cwd| expanding_tilde(cwd, home));
        }
        // The launch's own variables win over the profile's.
        let mut env = self.env.clone().unwrap_or_default();
        env.extend(std::mem::take(&mut spec.env));
        spec.env = env;
        Some(spec)
    }
}

/// The profile a tab runs, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileResolution {
    pub profile: Profile,
    pub source: ProfileSource,
}

/// The profile a tab runs: its own pick, else the first matching rule, else
/// the workspace default, else the global default. A name without a profile is
/// skipped, so a deleted profile falls through to the next step.
pub fn resolve(
    override_: Option<&str>,
    rule_matches: &[ProfileMatch],
    workspace_default: Option<&str>,
    global_default: Option<&str>,
    profiles: &[Profile],
) -> Option<ProfileResolution> {
    let mut candidates: Vec<(&str, ProfileSource)> = Vec::new();
    if let Some(name) = override_ {
        candidates.push((name, ProfileSource::Manual));
    }
    candidates.extend(rule_matches.iter().map(|m| (m.name.as_str(), ProfileSource::Rule(m.rule_id.clone()))));
    if let Some(name) = workspace_default {
        candidates.push((name, ProfileSource::WorkspaceDefault));
    }
    if let Some(name) = global_default {
        candidates.push((name, ProfileSource::GlobalDefault));
    }
    candidates.into_iter().find_map(|(name, source)| {
        profiles.iter().find(|p| p.name == name).map(|profile| ProfileResolution { profile: profile.clone(), source })
    })
}

/// `profiles` plus the profiles Boo brings on this platform, after them. On
/// Windows that is PowerShell, Command Prompt and, when it is installed, WSL;
/// elsewhere none. A profile of the user's with the same name replaces one.
pub fn with_builtins(mut profiles: Vec<Profile>) -> Vec<Profile> {
    if cfg!(windows) {
        let wsl = std::env::var_os("SystemRoot")
            .map(|root| std::path::Path::new(&root).join("System32").join("wsl.exe"))
            .is_some_and(|exe| exe.is_file());
        let builtins = windows_builtins(wsl);
        let taken: HashSet<String> = profiles.iter().map(|p| p.name.clone()).collect();
        profiles.extend(builtins.into_iter().filter(|p| !taken.contains(&p.name)));
    }
    profiles
}

/// The Windows profiles: PowerShell is the default shell, so it needs none.
fn windows_builtins(wsl: bool) -> Vec<Profile> {
    let shell = |name: &str, shell: &str| Profile { shell: Some(shell.to_string()), ..Profile::new(name) };
    let mut profiles = vec![Profile::new("PowerShell"), shell("Command Prompt", "cmd.exe")];
    if wsl {
        // `~` starts in the Linux home, not the Windows folder.
        profiles.push(shell("WSL", "wsl.exe ~"));
    }
    profiles
}

/// A warning when the global default names a profile that is gone.
pub fn default_profile_problems(name: Option<&str>, known: &HashSet<String>) -> Vec<String> {
    match name {
        Some(name) if !known.contains(name) => {
            vec![format!("default profile \"{name}\" does not exist, new tabs use the plain settings")]
        }
        _ => Vec::new(),
    }
}

/// The `{"profiles": [...]}` file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileFile {
    pub profiles: Vec<Profile>,
}

impl ProfileFile {
    /// Parses `{"profiles": [...]}`. Unnamed and duplicate profiles are
    /// dropped and reported; a bad look value costs only that field. Err when
    /// the text is not a profiles file at all.
    pub fn parse(text: &str) -> Result<(Vec<Profile>, Vec<String>), String> {
        let file: ProfileFile = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let mut seen = HashSet::new();
        let mut problems = Vec::new();
        let mut profiles = Vec::new();
        for (index, profile) in file.profiles.into_iter().enumerate() {
            let name = profile.name.trim_matches([' ', '\t']).to_string();
            if name.is_empty() {
                problems.push(format!("profile #{}: missing \"name\"", index + 1));
                continue;
            }
            if !seen.insert(name.clone()) {
                problems.push(format!("profile \"{name}\": duplicate name, ignored"));
                continue;
            }
            if profile.font_size.is_some_and(|size| !(4.0..=200.0).contains(&size)) {
                problems.push(format!("profile \"{name}\": \"fontSize\" must be between 4 and 200"));
                continue;
            }
            let mut p = Profile { name: name.clone(), ..profile };
            if p.cursor_style.as_deref().is_some_and(|s| CursorStyle::from_profile_value(s).is_none()) {
                problems.push(format!(
                    "profile \"{name}\": \"cursorStyle\" must be block, beam, underline or outline, ignored"
                ));
                p.cursor_style = None;
            }
            if p.tab_color.as_deref().is_some_and(|c| Rgb::from_hex(c).is_none()) {
                problems.push(format!("profile \"{name}\": \"tabColor\" must look like \"#RRGGBB\", ignored"));
                p.tab_color = None;
            }
            if p.padding.is_some_and(|pad| !Profile::PADDING_RANGE.contains(&pad)) {
                problems.push(format!("profile \"{name}\": \"padding\" must be between 0 and 40, ignored"));
                p.padding = None;
            }
            if p.badge.as_deref().is_some_and(|b| b.trim_matches([' ', '\t']).is_empty()) {
                p.badge = None;
            }
            profiles.push(p);
        }
        Ok((profiles, problems))
    }

    /// Fills every profile from its `basedOn` chain. A missing parent or a
    /// cycle is reported and that profile is used as written.
    pub fn resolve(profiles: &[Profile]) -> (Vec<Profile>, Vec<String>) {
        let mut resolver =
            Resolver { by_name: HashMap::new(), problems: Vec::new(), done: HashMap::new(), looped: HashSet::new() };
        for profile in profiles {
            resolver.by_name.entry(profile.name.clone()).or_insert(profile);
        }
        let mut result = Vec::with_capacity(profiles.len());
        for profile in profiles {
            match resolver.resolved(profile, &[]) {
                Some(merged) => result.push(merged),
                None => {
                    resolver
                        .problems
                        .push(format!("profile \"{}\": \"basedOn\" runs into a loop, ignored", profile.name));
                    result.push(profile.clone());
                }
            }
        }
        (result, resolver.problems)
    }

    /// Parses the file and fills every profile from its `basedOn` chain:
    /// what new tabs use.
    pub fn load(text: &str) -> Result<(Vec<Profile>, Vec<String>), String> {
        let (profiles, mut problems) = Self::parse(text)?;
        let (resolved, more) = Self::resolve(&profiles);
        problems.extend(more);
        Ok((resolved, problems))
    }

    /// The file text: pretty-printed with sorted keys, as `JSONEncoder` writes it.
    pub fn to_text(profiles: &[Profile]) -> String {
        let value = serde_json::to_value(ProfileFile { profiles: profiles.to_vec() }).unwrap_or_default();
        json::pretty_sorted(&json::whole_numbers(&value))
    }
}

struct Resolver<'a> {
    by_name: HashMap<String, &'a Profile>,
    problems: Vec<String>,
    done: HashMap<String, Profile>,
    /// Profiles whose chain runs into a loop; none of them can be merged.
    looped: HashSet<String>,
}

impl Resolver<'_> {
    fn resolved(&mut self, profile: &Profile, path: &[String]) -> Option<Profile> {
        if self.looped.contains(&profile.name) {
            self.looped.extend(path.iter().cloned());
            return None;
        }
        if let Some(hit) = self.done.get(&profile.name) {
            return Some(hit.clone());
        }
        let parent_name = match profile.based_on.as_deref() {
            Some(name) if !name.is_empty() => name.to_string(),
            _ => {
                self.done.insert(profile.name.clone(), profile.clone());
                return Some(profile.clone());
            }
        };
        // None: the chain loops back, so nothing on it can be merged.
        if path.contains(&parent_name) || parent_name == profile.name {
            self.looped.extend(path.iter().cloned());
            self.looped.insert(profile.name.clone());
            return None;
        }
        let Some(parent) = self.by_name.get(&parent_name).copied() else {
            self.problems.push(format!(
                "profile \"{}\": \"basedOn\" names \"{parent_name}\", which does not exist",
                profile.name
            ));
            self.done.insert(profile.name.clone(), profile.clone());
            return Some(profile.clone());
        };
        let mut next = path.to_vec();
        next.push(profile.name.clone());
        let base = self.resolved(parent, &next)?;
        let merged = profile.filling(&base);
        self.done.insert(profile.name.clone(), merged.clone());
        Some(merged)
    }
}

#[cfg(test)]
mod tests;
