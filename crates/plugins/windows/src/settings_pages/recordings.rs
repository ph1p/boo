//! The recordings library on the Recordings page: every `.cast` in the
//! recordings folder, newest first. A row's menu plays it in a tab, reveals,
//! copies, renames or deletes it.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use boo_plugin::egui::{self, Ui};
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::serde_json::Value;
use boo_plugin::style::{Button, ButtonSize, Icon};
use boo_plugin::{ContentType, FilePick, Host, Theme};

use super::{boo_dir, button_bar, text_field, FIELD_WIDTH};
use crate::form;
use crate::history_window::relative_time;

/// The command that opens a `.cast` file in a player tab (boo-gui).
pub const OPEN_RECORDING: &str = "recording.open";

/// One recording on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct Recording {
    pub path: PathBuf,
    /// The file name without `.cast`.
    pub name: String,
    /// Seconds since the epoch.
    pub modified: i64,
    pub size: u64,
    /// Seconds, from the last event; None when unreadable.
    pub duration: Option<f64>,
}

/// The recordings folder for a `recordingsFolder` setting: empty is
/// `~/.boo/recordings`, a leading `~` is `home` (as boo-app's `recording::folder`).
pub fn resolve_folder(setting: &str, home: &Path) -> PathBuf {
    let trimmed = setting.trim();
    if trimmed.is_empty() {
        boo_dir(home).join("recordings")
    } else if trimmed == "~" {
        home.to_path_buf()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(trimmed)
    }
}

/// The recordings folder `host` stores.
pub fn folder(host: &dyn Host, home: &Path) -> PathBuf {
    let setting = host.app_setting("recordingsFolder");
    resolve_folder(setting.as_ref().and_then(Value::as_str).unwrap_or_default(), home)
}

/// The length of an asciicast v2 recording: the time of its last event
/// (`[1.25, "o", "..."]`). `tail` is the end of the file.
pub fn cast_duration(tail: &str) -> Option<f64> {
    tail.lines().rev().map(str::trim).filter(|l| l.starts_with('[')).find_map(|line| {
        let event: Value = boo_plugin::serde_json::from_str(line).ok()?;
        event.get(0)?.as_f64()
    })
}

/// The last `bytes` of `path`, as text (a cut first line is skipped by
/// [`cast_duration`], which only reads whole events).
fn read_tail(path: &Path, bytes: u64) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(bytes))).ok()?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Every `.cast` file in `dir`, newest first.
pub fn scan(dir: &Path) -> Vec<Recording> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut list: Vec<Recording> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("cast") {
                return None;
            }
            let meta = entry.metadata().ok().filter(|m| m.is_file())?;
            let modified =
                meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
            let name = path.file_stem()?.to_string_lossy().into_owned();
            let duration = read_tail(&path, 64 * 1024).as_deref().and_then(cast_duration);
            Some(Recording { path, name, modified, size: meta.len(), duration })
        })
        .collect();
    list.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name)));
    list
}

/// `m:ss`, or `h:mm:ss` from an hour.
pub fn format_duration(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// The row's detail: when, how long, how big.
pub fn detail(recording: &Recording, now: i64) -> String {
    let when = match relative_time(now, recording.modified).as_str() {
        "now" => "just now".to_string(),
        ago => format!("{ago} ago"),
    };
    let mut parts = vec![when];
    if let Some(duration) = recording.duration {
        parts.push(format_duration(duration));
    }
    parts.push(boo_plugin::ui::human_bytes(recording.size));
    parts.join(" \u{b7} ")
}

/// A new name for `path`, kept in its folder with the `.cast` extension.
/// None when `name` is empty or holds a path separator.
pub fn renamed(path: &Path, name: &str) -> Option<PathBuf> {
    let name = name.trim();
    let name = name.strip_suffix(".cast").unwrap_or(name);
    if name.is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
        return None;
    }
    Some(path.with_file_name(format!("{name}.cast")))
}

#[derive(Clone, Debug)]
enum Action {
    Play(PathBuf),
    Reveal(PathBuf),
    CopyPath(PathBuf),
    Rename(PathBuf),
    Delete(PathBuf),
}

fn menu_owner() -> egui::Id {
    egui::Id::unique("boo.windows.settings.recordings.menu")
}

/// The library's state.
#[derive(Default)]
pub struct Library {
    folder: PathBuf,
    list: Vec<Recording>,
    /// The recording being renamed, with the name typed so far.
    renaming: Option<(PathBuf, String)>,
    /// The recording waiting for its delete to be confirmed.
    deleting: Option<PathBuf>,
    error: Option<String>,
}

impl Library {
    pub fn refresh(&mut self, host: &dyn Host, home: &Path) {
        self.folder = folder(host, home);
        self.list = scan(&self.folder);
    }

    pub fn recordings(&self) -> &[Recording] {
        &self.list
    }

    fn run(&mut self, host: &mut dyn Host, action: Action) {
        self.error = None;
        match action {
            Action::Play(path) => host.open_tab(ContentType::CastPlayer, &path.to_string_lossy()),
            Action::Reveal(path) => host.reveal(&path.to_string_lossy()),
            Action::CopyPath(path) => host.copy(&path.to_string_lossy()),
            Action::Rename(path) => {
                let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                self.deleting = None;
                self.renaming = Some((path, name));
            }
            Action::Delete(path) => {
                self.renaming = None;
                self.deleting = Some(path);
            }
        }
    }

    /// Renames `from` to `name`; the error to show when it fails.
    pub fn rename(&mut self, from: &Path, name: &str) -> Result<(), String> {
        let to = renamed(from, name).ok_or("Enter a name without slashes.")?;
        if to != from && to.exists() {
            return Err(format!("\u{201c}{}\u{201d} already exists.", to.display()));
        }
        std::fs::rename(from, &to).map_err(|e| e.to_string())?;
        self.list = scan(&self.folder);
        Ok(())
    }

    /// Deletes `path` from disk.
    pub fn delete(&mut self, path: &Path) -> Result<(), String> {
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
        self.list = scan(&self.folder);
        Ok(())
    }

    pub fn show(&mut self, ui: &mut Ui, theme: &Theme, host: &mut dyn Host, home: &Path) {
        if let Some(action) = ActionMenu::<Action>::take(ui.ctx(), menu_owner()) {
            self.run(host, action);
        }
        let shown = self.folder.to_string_lossy().into_owned();
        form::group(ui, theme, "Library", |g| {
            g.row("Location", &shown, |ui| {
                if ui.add(Button::secondary("Reveal").size(ButtonSize::Sm)).clicked() {
                    let _ = std::fs::create_dir_all(&self.folder);
                    host.reveal(&self.folder.to_string_lossy());
                }
                if ui.add(Button::secondary("Choose\u{2026}").size(ButtonSize::Sm)).clicked() {
                    let pick = FilePick::folder("Recordings Folder").directory(self.folder.clone());
                    if let Some(dir) = host.pick_path(pick) {
                        host.set_app_setting("recordingsFolder", Value::from(dir.to_string_lossy().into_owned()));
                        self.refresh(&*host, home);
                    }
                }
            });
        });

        let total: u64 = self.list.iter().map(|r| r.size).sum();
        let count = match self.list.len() {
            1 => "1 recording".to_string(),
            n => format!("{n} recordings"),
        };
        let title = if self.list.is_empty() {
            "Recordings".to_string()
        } else {
            format!("Recordings \u{b7} {count} \u{b7} {}", boo_plugin::ui::human_bytes(total))
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let mut chosen: Option<(egui::Pos2, PathBuf)> = None;
        let mut finished_rename: Option<(PathBuf, String)> = None;
        let mut confirmed_delete: Option<PathBuf> = None;
        form::group(ui, theme, &title, |g| {
            if self.list.is_empty() {
                g.note("No recordings yet. Start one with Shell \u{25b8} Start Recording.");
            }
            for recording in &self.list {
                if let Some((path, name)) = self.renaming.as_mut().filter(|(p, _)| *p == recording.path) {
                    g.row("New name", "", |ui| {
                        if ui.add(Button::primary("Rename").size(ButtonSize::Sm)).clicked() {
                            finished_rename = Some((path.clone(), name.clone()));
                        }
                        if ui.add(Button::secondary("Cancel").size(ButtonSize::Sm)).clicked() {
                            finished_rename = Some((PathBuf::new(), String::new()));
                        }
                        let edit = text_field(ui, "Name", name, "Name", FIELD_WIDTH);
                        if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            finished_rename = Some((path.clone(), name.clone()));
                        }
                    });
                    continue;
                }
                if self.deleting.as_ref() == Some(&recording.path) {
                    let question = format!("Delete \u{201c}{}\u{201d}?", recording.name);
                    g.row(&question, "The file is removed from disk.", |ui| {
                        if ui.add(Button::destructive("Delete").size(ButtonSize::Sm)).clicked() {
                            confirmed_delete = Some(recording.path.clone());
                        }
                        if ui.add(Button::secondary("Cancel").size(ButtonSize::Sm)).clicked() {
                            confirmed_delete = Some(PathBuf::new());
                        }
                    });
                    continue;
                }
                let response = g.item(Some(Icon::Film), &recording.name, &detail(recording, now), false);
                if response.double_clicked() {
                    chosen = None;
                    host.open_tab(ContentType::CastPlayer, &recording.path.to_string_lossy());
                } else if response.clicked() || response.secondary_clicked() {
                    let at = response.interact_pointer_pos().unwrap_or(response.rect.left_bottom());
                    chosen = Some((at, recording.path.clone()));
                }
            }
            if let Some(error) = &self.error {
                g.note(error);
            }
            button_bar(g, |ui| {
                if ui.add(Button::secondary("Open\u{2026}").size(ButtonSize::Sm)).clicked() {
                    host.run_command(OPEN_RECORDING);
                }
                if ui.add(Button::secondary("Refresh").size(ButtonSize::Sm).icon(Icon::RefreshCw)).clicked() {
                    self.refresh(&*host, home);
                }
            });
        });
        form::footer(ui, theme, "Click a recording for Play, Reveal, Rename and Delete. Double-click plays it.");

        if let Some((path, name)) = finished_rename {
            self.renaming = None;
            if !path.as_os_str().is_empty() {
                if let Err(error) = self.rename(&path, &name) {
                    self.error = Some(error);
                    self.renaming = Some((path, name));
                }
            }
        }
        if let Some(path) = confirmed_delete {
            self.deleting = None;
            if !path.as_os_str().is_empty() {
                if let Err(error) = self.delete(&path) {
                    self.error = Some(error);
                }
            }
        }
        if let Some((_, path)) = chosen {
            recording_menu(&path).show(ui.ctx(), menu_owner());
        }
    }
}

fn recording_menu(path: &Path) -> ActionMenu<Action> {
    let item = |label: &str, icon: Icon| MenuItem::new("", label).icon(icon);
    let path = path.to_path_buf();
    let mut menu = ActionMenu::new();
    menu.add(item("Play", Icon::Play), Action::Play(path.clone()));
    menu.add(item(reveal_label(), Icon::FolderOpen), Action::Reveal(path.clone()));
    menu.add(item("Copy Path", Icon::Copy), Action::CopyPath(path.clone()));
    menu.separator();
    menu.add(item("Rename\u{2026}", Icon::Pencil), Action::Rename(path.clone()));
    menu.add(item("Delete\u{2026}", Icon::Trash).destructive(), Action::Delete(path));
    menu
}

fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else {
        "Show in Folder"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::json;
    use boo_plugin::RecordingHost;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-recordings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn folder_follows_the_setting() {
        let home = Path::new("/home/me");
        assert_eq!(resolve_folder("", home), PathBuf::from("/home/me/.boo/recordings"));
        assert_eq!(resolve_folder("  ", home), PathBuf::from("/home/me/.boo/recordings"));
        assert_eq!(resolve_folder("~", home), PathBuf::from("/home/me"));
        assert_eq!(resolve_folder("~/casts", home), PathBuf::from("/home/me/casts"));
        assert_eq!(resolve_folder("/data/casts", home), PathBuf::from("/data/casts"));
        let mut host = RecordingHost::new();
        host.app_settings.insert("recordingsFolder".into(), json!("~/x"));
        assert_eq!(folder(&host, home), PathBuf::from("/home/me/x"));
    }

    #[test]
    fn duration_is_the_last_event() {
        let cast = "{\"version\":2,\"width\":80}\n[0.5, \"o\", \"a\"]\n[12.25, \"o\", \"b\"]\n";
        assert_eq!(cast_duration(cast), Some(12.25));
        // A tail cut mid-line still finds the last whole event.
        assert_eq!(cast_duration("o\", \"x\"]\n[3.0, \"o\", \"y\"]"), Some(3.0));
        assert_eq!(cast_duration("{\"version\":2}\n"), None);
        assert_eq!(format_duration(65.4), "1:05");
        assert_eq!(format_duration(3725.0), "1:02:05");
    }

    #[test]
    fn scan_lists_casts_newest_first() {
        let dir = temp("scan");
        std::fs::write(dir.join("a.cast"), "{}\n[1.0, \"o\", \"x\"]\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "no").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(dir.join("b.cast"), "{}\n[2.0, \"o\", \"x\"]\n").unwrap();
        let list = scan(&dir);
        let names: Vec<_> = list.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["b", "a"]);
        assert_eq!(list[0].duration, Some(2.0));
        assert!(detail(&list[0], list[0].modified).starts_with("just now \u{b7} 0:02 \u{b7} "));
        assert!(scan(&dir.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_and_delete_change_the_library() {
        let dir = temp("edit");
        std::fs::write(dir.join("a.cast"), "{}\n").unwrap();
        let mut host = RecordingHost::new();
        host.app_settings.insert("recordingsFolder".into(), json!(dir.to_string_lossy()));
        let mut library = Library::default();
        library.refresh(&host, Path::new("/unused"));
        assert_eq!(library.recordings().len(), 1);
        assert!(library.rename(&dir.join("a.cast"), "a/b").is_err());
        library.rename(&dir.join("a.cast"), "demo.cast").unwrap();
        assert_eq!(library.recordings()[0].name, "demo");
        library.delete(&dir.join("demo.cast")).unwrap();
        assert!(library.recordings().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn menu_actions_reach_the_host() {
        let mut host = RecordingHost::new();
        let mut library = Library::default();
        library.run(&mut host, Action::Play(PathBuf::from("/r/a.cast")));
        library.run(&mut host, Action::Reveal(PathBuf::from("/r/a.cast")));
        library.run(&mut host, Action::Rename(PathBuf::from("/r/a.cast")));
        assert_eq!(library.renaming, Some((PathBuf::from("/r/a.cast"), "a".into())));
        library.run(&mut host, Action::Delete(PathBuf::from("/r/a.cast")));
        assert!(library.renaming.is_none());
        assert_eq!(library.deleting, Some(PathBuf::from("/r/a.cast")));
        assert!(!host.calls_to("open_tab").is_empty());
        assert!(!host.calls_to("reveal").is_empty());
        assert_eq!(recording_menu(Path::new("/r/a.cast")).finish().1.len(), 5);
    }
}
