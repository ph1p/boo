//! Open Folder: a small in-window picker that opens a folder as a new
//! workspace. It needs no native dialog, so it works the same on every
//! platform, Wayland without a portal included.
//!
//! The path field filters as you type: everything up to the last separator is
//! the folder listed, the rest a name prefix.

use std::path::{is_separator, Path, PathBuf};

use boo_plugin::style::{Button, ButtonSize, Space};
use eframe::egui::{self, Key};

/// The most folders listed; a longer prefix narrows the rest down.
const MAX_ENTRIES: usize = 400;

/// What the picker decided this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Open(PathBuf),
    Cancel,
}

pub struct FolderPicker {
    input: String,
    home: Option<PathBuf>,
    /// The input the list was read for, and the list.
    listed: Option<(String, Vec<String>)>,
    error: Option<String>,
    focused: bool,
}

impl FolderPicker {
    /// A picker starting in `start` (shown with a trailing separator, so its
    /// subfolders list right away).
    pub fn new(start: &str, home: Option<PathBuf>) -> Self {
        let mut input = start.to_owned();
        if !input.ends_with(is_separator) {
            input.push(std::path::MAIN_SEPARATOR);
        }
        Self { input, home, listed: None, error: None, focused: false }
    }

    /// Draws the picker as a modal; `Some` once the user opens or cancels.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Outcome> {
        if self.listed.as_ref().is_none_or(|(input, _)| *input != self.input) {
            let (dir, prefix) = split_input(&self.input, self.home.as_deref());
            self.listed = Some((self.input.clone(), subfolders(&dir, &prefix)));
        }
        let mut outcome = None;
        let modal = egui::Modal::new(egui::Id::unique("open-folder")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading("Open Folder");
            ui.label("Opens the folder as a new workspace.");
            ui.add_space(Space::SM);
            let field = ui.add(egui::TextEdit::singleline(&mut self.input).desired_width(f32::INFINITY));
            boo_plugin::style::focus_ring(ui, &field);
            if !self.focused {
                field.request_focus();
                self.focused = true;
            }
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let (dir, _) = split_input(&self.input, self.home.as_deref());
            let names = self.listed.as_ref().map(|(_, names)| names.clone()).unwrap_or_default();
            let mut descend = None;
            egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                if dir.parent().is_some() && ui.selectable_label(false, "..").clicked() {
                    descend = dir.parent().map(Path::to_path_buf);
                }
                for name in &names {
                    if ui.selectable_label(false, format!("{name}{}", std::path::MAIN_SEPARATOR)).clicked() {
                        descend = Some(dir.join(name));
                    }
                }
                if names.len() >= MAX_ENTRIES {
                    ui.weak("More folders: type to narrow the list.");
                }
            });
            if let Some(path) = descend {
                self.input = with_separator(&path);
                self.error = None;
                field.request_focus();
            }
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.add_space(Space::SM);
            ui.horizontal(|ui| {
                if ui.add(Button::primary("Open").size(ButtonSize::Lg)).clicked() || enter {
                    match resolve(&self.input, self.home.as_deref()) {
                        Some(path) => outcome = Some(Outcome::Open(path)),
                        None => self.error = Some("Not a folder.".into()),
                    }
                }
                if ui.add(Button::secondary("Cancel").size(ButtonSize::Lg)).clicked() {
                    outcome = Some(Outcome::Cancel);
                }
            });
        });
        if outcome.is_none() && modal.should_close() {
            outcome = Some(Outcome::Cancel);
        }
        outcome
    }
}

/// `~` and `~/…` expanded to `home`.
pub fn expand_tilde(input: &str, home: Option<&Path>) -> PathBuf {
    let Some(home) = home else { return PathBuf::from(input) };
    match input.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with(is_separator) => home.join(rest.trim_start_matches(is_separator)),
        _ => PathBuf::from(input),
    }
}

/// The folder to list and the name prefix to filter by: a trailing separator
/// or an existing folder lists that folder; otherwise the last part filters
/// its parent.
pub fn split_input(input: &str, home: Option<&Path>) -> (PathBuf, String) {
    let path = expand_tilde(input.trim(), home);
    if input.ends_with(is_separator) || path.is_dir() {
        return (path, String::new());
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => (parent.to_path_buf(), name.to_string_lossy().into_owned()),
        _ => (path, String::new()),
    }
}

/// Subfolders of `dir` whose names start with `prefix` (case-insensitive),
/// sorted. Hidden folders show only when the prefix starts with a dot.
pub fn subfolders(dir: &Path, prefix: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let wanted = prefix.to_lowercase();
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| prefix.starts_with('.') || !name.starts_with('.'))
        .filter(|name| name.to_lowercase().starts_with(&wanted))
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.truncate(MAX_ENTRIES);
    names
}

/// The folder `input` names, if it is one.
pub fn resolve(input: &str, home: Option<&Path>) -> Option<PathBuf> {
    let path = expand_tilde(input.trim(), home);
    if !path.is_dir() {
        return None;
    }
    let path = path.canonicalize().unwrap_or(path);
    Some(strip_verbatim(path))
}

/// Windows' canonical form starts with `\\?\`, which shells do not like.
fn strip_verbatim(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => path,
    }
}

fn with_separator(path: &Path) -> String {
    let mut text = path.to_string_lossy().into_owned();
    if !text.ends_with(is_separator) {
        text.push(std::path::MAIN_SEPARATOR);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-picker-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["Alpha", "alps", "beta", ".hidden"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        std::fs::write(dir.join("afile"), b"x").unwrap();
        dir
    }

    #[test]
    fn lists_matching_subfolders_without_files_or_hidden_ones() {
        let dir = scratch("list");
        assert_eq!(subfolders(&dir, ""), vec!["Alpha", "alps", "beta"]);
        assert_eq!(subfolders(&dir, "al"), vec!["Alpha", "alps"]);
        assert_eq!(subfolders(&dir, "."), vec![".hidden"]);
        assert!(subfolders(&dir.join("missing"), "").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn input_splits_into_folder_and_prefix() {
        let dir = scratch("split");
        let sep = std::path::MAIN_SEPARATOR;
        let text = dir.to_string_lossy().into_owned();
        assert_eq!(split_input(&format!("{text}{sep}"), None), (PathBuf::from(format!("{text}{sep}")), String::new()));
        assert_eq!(split_input(&text, None), (dir.clone(), String::new()));
        assert_eq!(split_input(&format!("{text}{sep}al"), None), (dir.clone(), "al".to_string()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tilde_expands_to_home_only_at_the_start() {
        let home = Path::new("/home/u");
        assert_eq!(expand_tilde("~", Some(home)), PathBuf::from("/home/u"));
        assert_eq!(expand_tilde("~/src", Some(home)), home.join("src"));
        assert_eq!(expand_tilde("~bob", Some(home)), PathBuf::from("~bob"));
        assert_eq!(expand_tilde("/a/~", Some(home)), PathBuf::from("/a/~"));
        assert_eq!(expand_tilde("~/src", None), PathBuf::from("~/src"));
    }

    #[test]
    fn only_folders_resolve() {
        let dir = scratch("resolve");
        assert!(resolve(&dir.join("beta").to_string_lossy(), None).is_some_and(|path| path.ends_with("beta")));
        assert_eq!(resolve(&dir.join("afile").to_string_lossy(), None), None);
        assert_eq!(resolve(&dir.join("nope").to_string_lossy(), None), None);
        assert_eq!(strip_verbatim(PathBuf::from(r"\\?\C:\src")), PathBuf::from(r"C:\src"));
        assert_eq!(strip_verbatim(PathBuf::from(r"\\?\UNC\host\share")), PathBuf::from(r"\\?\UNC\host\share"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
