//! Open Folder: a small picker, drawn as the shared [`Dialog`], that opens a
//! folder as a new workspace. It needs no system open panel, so it works the same on every
//! platform, Wayland without a portal included.
//!
//! The path field filters as you type: everything up to the last separator is
//! the folder listed, the rest a name prefix. Up and Down choose a listed
//! folder, Tab goes into it and Return opens it.

use std::path::{is_separator, Path, PathBuf};

use boo_plugin::style::{Icon, Radius, Size, Space, Type};
use boo_plugin::ui::{self, Dialog, Outcome as DialogOutcome};
use boo_plugin::Theme;
use eframe::egui;

/// The most folders listed; a longer prefix narrows the rest down.
const MAX_ENTRIES: usize = 400;
/// The dialog content width: room for a long path.
const WIDTH: f32 = 440.0;
/// The folder list scrolls past this height.
const LIST_HEIGHT: f32 = 260.0;

/// The text under the title.
const MESSAGE: &str = "Opens a folder as a new workspace. Up and Down choose one from the list, Tab goes into it.";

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
    focused: bool,
    /// The listed folder chosen with Up and Down.
    picked: Option<usize>,
    /// The choice moved this frame: scroll it into view.
    scroll: bool,
    /// The path field, once drawn.
    field: Option<egui::Id>,
}

impl FolderPicker {
    /// A picker starting in `start` (shown with a trailing separator, so its
    /// subfolders list right away).
    pub fn new(start: &str, home: Option<PathBuf>) -> Self {
        let mut input = start.to_owned();
        if !input.ends_with(is_separator) {
            input.push(std::path::MAIN_SEPARATOR);
        }
        Self { input, home, listed: None, focused: false, picked: None, scroll: false, field: None }
    }

    /// Draws the picker as a [`Dialog`]; `Some` once the user opens or cancels.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Outcome> {
        if self.listed.as_ref().is_none_or(|(input, _)| *input != self.input) {
            let (dir, prefix) = split_input(&self.input, self.home.as_deref());
            self.listed = Some((self.input.clone(), subfolders(&dir, &prefix)));
            self.picked = None;
        }
        let target = self.target();
        let outcome = Dialog::new("open-folder", "Open Folder")
            .icon(Icon::Folder)
            .message(MESSAGE)
            .primary("Open")
            .enabled(target.is_some())
            .width(WIDTH)
            .show(ctx, |ui, theme| self.body(ui, theme));
        match outcome {
            DialogOutcome::Confirm => target.map(Outcome::Open),
            DialogOutcome::Cancel => Some(Outcome::Cancel),
            DialogOutcome::Open | DialogOutcome::Alternate => None,
        }
    }

    /// The folder Open takes: the chosen one, else the one the path names.
    fn target(&self) -> Option<PathBuf> {
        match self.picked_name() {
            Some(name) => resolve(&self.dir().join(name).to_string_lossy(), None),
            None => resolve(&self.input, self.home.as_deref()),
        }
    }

    /// The folder listed.
    fn dir(&self) -> PathBuf {
        split_input(&self.input, self.home.as_deref()).0
    }

    fn picked_name(&self) -> Option<&String> {
        self.listed.as_ref()?.1.get(self.picked?)
    }

    /// Takes Up, Down and Tab before the path field sees them. Returns the
    /// folder Tab goes into: the chosen one, else the first.
    fn keys(&mut self, ui: &egui::Ui, count: usize) -> Option<usize> {
        let (up, down, tab) = ui.input_mut(|i| {
            let mut take = |key| i.modifiers.is_none() && i.consume_key(egui::Modifiers::NONE, key);
            (take(egui::Key::ArrowUp), take(egui::Key::ArrowDown), take(egui::Key::Tab))
        });
        if count == 0 {
            return None;
        }
        if down {
            self.picked = Some(self.picked.map_or(0, |at| (at + 1).min(count - 1)));
        }
        if up {
            // Up from the first folder goes back to the typed path.
            self.picked = self.picked.and_then(|at| at.checked_sub(1));
        }
        self.scroll = up || down;
        tab.then(|| self.picked.unwrap_or(0))
    }

    /// The path field and, under it, the folders it lists in an inset well
    /// of fixed height, so the dialog keeps its size while the list narrows.
    fn body(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let names = self.listed.as_ref().map(|(_, names)| names.clone()).unwrap_or_default();
        let typing = self.field.is_some_and(|id| ui.memory(|m| m.has_focus(id)));
        let entered = if typing { self.keys(ui, names.len()) } else { None };
        let field = ui::text_field(ui, &mut self.input, "Folder path");
        self.field = Some(field.id);
        if field.has_focus() {
            // Without a folder to go into, Tab moves on to the buttons.
            let filter = egui::EventFilter {
                tab: !names.is_empty(),
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: false,
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(field.id, filter));
            if ui.input(|i| i.modifiers.shift && i.key_pressed(egui::Key::Tab)) {
                ui.memory_mut(|m| m.move_focus(egui::FocusDirection::Previous));
            }
        }
        if !self.focused {
            field.request_focus();
            self.focused = true;
        }
        ui.add_space(Space::MD);
        let (dir, prefix) = split_input(&self.input, self.home.as_deref());
        let mut descend = entered.map(|at| dir.join(&names[at]));
        let well = egui::Frame::new()
            .fill(theme.subtle_fill)
            .stroke(egui::Stroke::new(Size::HAIRLINE, theme.separator))
            .corner_radius(Radius::corners(Radius::CONTROL))
            .inner_margin(Space::XS);
        well.show(ui, |ui| {
            let height = LIST_HEIGHT - 2.0 * Space::XS;
            egui::ScrollArea::vertical().min_scrolled_height(height).max_height(height).auto_shrink(false).show(
                ui,
                |ui| {
                    ui::rows(ui, |ui| {
                        if let Some(parent) = dir.parent() {
                            if ui::row(ui, theme, Icon::ArrowUp, "..", "", false).clicked() {
                                descend = Some(parent.to_path_buf());
                            }
                        }
                        for (at, name) in names.iter().enumerate() {
                            let picked = self.picked == Some(at);
                            // The fill alone is faint in the well on a light theme.
                            let ink = if picked { theme.accent } else { theme.muted };
                            let row = ui::row_colored(ui, theme, Icon::Folder, ink, name, "", picked);
                            if picked && self.scroll {
                                row.scroll_to_me(None);
                            }
                            if row.clicked() {
                                descend = Some(dir.join(name));
                            }
                        }
                    });
                    let note = if names.is_empty() && !prefix.is_empty() {
                        Some(format!("No folder starts with \u{201c}{prefix}\u{201d}."))
                    } else if names.is_empty() {
                        Some("No folders here.".to_string())
                    } else if names.len() >= MAX_ENTRIES {
                        Some("More folders: type to narrow the list.".to_string())
                    } else {
                        None
                    };
                    if let Some(note) = note {
                        ui.add_space(Space::SM);
                        ui.vertical_centered(|ui| {
                            ui.label(Type::Caption.rich(note).color(theme.muted));
                        });
                    }
                },
            );
        });
        if let Some(path) = descend {
            self.input = with_separator(&path);
            field.request_focus();
        }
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

    /// Pictures of the picker in Boo Dark and Boo Light:
    /// `BOO_SNAPSHOT_DIR=/some/dir cargo test -p boo-gui folder_picker_snapshots -- --ignored`
    #[test]
    #[ignore = "renders with wgpu; run with --ignored"]
    fn folder_picker_snapshots() {
        use crate::chrome::snapshot::{self, Shot};
        let dir = scratch("shot");
        for sub in ["crates", "documentation", "examples", "packaging", "scripts"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let model = snapshot::model();
        for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
            let mut picker = FolderPicker::new(&dir.to_string_lossy(), None);
            let shot =
                Shot { name: &format!("folder-picker-{suffix}"), theme, size: egui::vec2(620.0, 680.0), pointer: None };
            let path = shot.render(&model, |ui, _cx| {
                let _ = picker.show(ui.ctx());
            });
            eprintln!("{}", path.display());
            let mut picker = FolderPicker::new(&dir.to_string_lossy(), None);
            let shot = Shot { name: &format!("folder-picker-chosen-{suffix}"), ..shot };
            shot.render(&model, |ui, _cx| {
                picker.show(ui.ctx());
                picker.picked = Some(2);
            });
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Draws the picker, presses `keys` one after another, and returns what
    /// it decided and the path it shows.
    fn press(start: &str, keys: &[egui::Key]) -> (Option<Outcome>, String) {
        let picker = FolderPicker::new(start, None);
        let mut harness = egui_kittest::Harness::builder()
            .allow_missing_glyphs()
            .with_context_setup(|ctx| {
                crate::fonts::install_fallbacks(ctx);
            })
            .build_ui_state(
                |ui, (picker, outcome): &mut (FolderPicker, Option<Outcome>)| {
                    if let Some(decided) = picker.show(ui.ctx()) {
                        *outcome = Some(decided);
                    }
                },
                (picker, None),
            );
        harness.run();
        for key in keys {
            harness.key_press(*key);
            harness.run();
        }
        let (picker, outcome) = harness.state();
        (outcome.clone(), picker.input.clone())
    }

    #[test]
    fn arrows_choose_a_folder_and_return_opens_it() {
        use egui::Key::{ArrowDown, ArrowUp, Enter};
        let dir = scratch("arrows");
        let start = dir.to_string_lossy();
        let opened = |keys: &[egui::Key]| match press(&start, keys).0 {
            Some(Outcome::Open(path)) => path,
            other => panic!("{other:?}"),
        };
        assert!(opened(&[ArrowDown, ArrowDown, Enter]).ends_with("alps"));
        assert!(opened(&[ArrowDown, ArrowDown, ArrowDown, ArrowDown, Enter]).ends_with("beta"));
        // Back above the first folder, Return opens the typed path again.
        assert_eq!(opened(&[ArrowDown, ArrowUp, Enter]), resolve(&start, None).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tab_goes_into_the_chosen_folder() {
        use egui::Key::{ArrowDown, Tab};
        let dir = scratch("tab");
        let start = dir.to_string_lossy();
        assert_eq!(press(&start, &[Tab]), (None, with_separator(&dir.join("Alpha"))));
        assert_eq!(press(&start, &[ArrowDown, ArrowDown, Tab]), (None, with_separator(&dir.join("alps"))));
        std::fs::remove_dir_all(&dir).unwrap();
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
