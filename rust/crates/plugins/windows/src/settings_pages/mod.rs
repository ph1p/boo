//! Settings pages that are more than a list of stored values: the
//! recordings library, permissions, profiles, rules and the custom theme
//! editor. Each owns its state between frames; [`Pages::refresh`] reloads
//! what they read from disk when the window opens.

pub mod permissions;
pub mod profiles;
pub mod recordings;
pub mod rules;
pub mod status_bar;
pub mod theme_editor;

use std::path::{Path, PathBuf};

use boo_plugin::egui::{self, Align, Layout, Ui};
use boo_plugin::style::{paint_icon, Icon, IconSize, Space};
use boo_plugin::{Host, Theme};

use crate::form;

/// The user's home folder: `HOME`, else `USERPROFILE`, else the current folder.
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|h| !h.is_empty()))
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
}

/// `~/.boo` under `home`.
pub fn boo_dir(home: &Path) -> PathBuf {
    home.join(".boo")
}

/// The pages' state.
#[derive(Default)]
pub struct Pages {
    /// Overrides [`home_dir`] (tests).
    home: Option<PathBuf>,
    pub recordings: recordings::Library,
    pub permissions: permissions::Page,
    pub profiles: profiles::Page,
    pub rules: rules::Page,
    pub themes: theme_editor::Editor,
}

impl Pages {
    /// Pages that read and write under `home` instead of the user's home.
    pub fn with_home(home: impl Into<PathBuf>) -> Self {
        Self { home: Some(home.into()), ..Self::default() }
    }

    pub fn home(&self) -> PathBuf {
        self.home.clone().unwrap_or_else(home_dir)
    }

    /// Reloads what the pages show from disk and settings.
    pub fn refresh(&mut self, host: &dyn Host) {
        let home = self.home();
        self.recordings.refresh(host, &home);
        self.permissions.refresh(&home);
        self.profiles.load(&home);
        self.rules.load(&home);
    }
}

/// The width of a text field in a row.
pub const FIELD_WIDTH: f32 = 220.0;

/// A one-line text field in the form style; `label` names it for screen
/// readers (normally the row title).
pub fn text_field(ui: &mut Ui, label: &str, text: &mut String, hint: &str, width: f32) -> egui::Response {
    let edit = egui::TextEdit::singleline(text)
        .hint_text(hint)
        .desired_width(width)
        .margin(Space::margin_xy(Space::SM, Space::XS));
    named(ui.add(edit), label)
}

/// The same in the monospaced font (paths, commands, patterns).
pub fn mono_field(ui: &mut Ui, label: &str, text: &mut String, hint: &str, width: f32) -> egui::Response {
    let edit = egui::TextEdit::singleline(text)
        .hint_text(hint)
        .font(egui::TextStyle::Monospace)
        .desired_width(width)
        .margin(Space::margin_xy(Space::SM, Space::XS));
    named(ui.add(edit), label)
}

/// Names a widget for screen readers, when it shows no label of its own.
pub fn named(response: egui::Response, label: &str) -> egui::Response {
    response.ctx.accesskit_node_builder(response.id, |node| node.set_label(label));
    response
}

/// A status line: a check or a warning sign, and `text`.
pub fn status(ui: &mut Ui, theme: &Theme, ok: bool, text: &str) {
    ui.label(form::SECONDARY.rich(text).color(theme.text_secondary));
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(IconSize::STANDARD), egui::Sense::hover());
    let (icon, color) = if ok { (Icon::CircleCheck, theme.success) } else { (Icon::TriangleAlert, theme.warning) };
    paint_icon(ui.painter(), rect.center(), icon, IconSize::STANDARD, color);
}

/// A row of buttons along the right edge of a group.
pub fn button_bar<R>(g: &mut form::Group, add: impl FnOnce(&mut Ui) -> R) -> R {
    g.block(|ui| {
        // Bounded to one row: a right-to-left layout otherwise takes all the
        // height left, which is unbounded in a scroll area.
        let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), add).inner
    })
}

/// Problems with a file, in the warning color, one per line.
pub fn problems(ui: &mut Ui, theme: &Theme, problems: &[String]) {
    if problems.is_empty() {
        return;
    }
    form::group(ui, theme, "", |g| {
        for problem in problems {
            g.block(|ui| {
                ui.horizontal_wrapped(|ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(IconSize::STANDARD), egui::Sense::hover());
                    paint_icon(ui.painter(), rect.center(), Icon::TriangleAlert, IconSize::STANDARD, theme.warning);
                    ui.label(form::SECONDARY.rich(problem).color(theme.text));
                });
            });
        }
    });
}

/// `name`, or `name 2`, `name 3`... whichever `taken` does not hold.
pub fn unique_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    (2..).map(|n| format!("{name} {n}")).find(|candidate| !taken(candidate)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_names_count_up() {
        assert_eq!(unique_name("Mine", |_| false), "Mine");
        let taken = ["Mine", "Mine 2"];
        assert_eq!(unique_name("Mine", |n| taken.contains(&n)), "Mine 3");
    }

    #[test]
    fn boo_dir_is_under_home() {
        assert_eq!(boo_dir(Path::new("/h")), PathBuf::from("/h/.boo"));
    }
}
