//! The shortcut cheatsheet: every command that has a key, grouped by menu,
//! over the window. Cmd+Shift+H (Ctrl+Shift+H elsewhere) opens it; a filter
//! field narrows the list; Esc, the same key or a click outside closes it.
//!
//! It reads the live keymap ([`crate::keymap`]), so user overrides show and
//! unbound commands do not.

use boo_plugin::style::{Radius, Space, Type};
use boo_plugin::ui::text_field;
use boo_plugin::Shortcut;
use eframe::egui::{self, vec2, Sense, Stroke};

use super::{ChromeAction, Cx, Keyboard, Part, Slot};
use crate::keymap::Entry;
use crate::keys::Action;
use crate::plugin_host::PluginHost;

/// The card's widest extent.
const CARD_WIDTH: f32 = 960.0;
/// A column's narrowest width; fewer columns fit when the window is narrow.
const COLUMN_MIN: f32 = 260.0;
/// The most columns.
const COLUMNS: usize = 3;
/// Share of the window height the list may take.
const LIST_HEIGHT: f32 = 0.6;

/// One command row: its title and shortcut label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub title: String,
    pub keys: String,
}

/// The bound commands of `entries` that match `filter`, grouped by menu in
/// the order the menus first appear. A filter matches a title, a menu or a
/// shortcut label, case-insensitively. Pure, for tests.
pub fn groups(entries: &[Entry], filter: &str, mac: bool) -> Vec<(&'static str, Vec<Row>)> {
    let needle = filter.trim().to_lowercase();
    let mut out: Vec<(&'static str, Vec<Row>)> = Vec::new();
    for entry in entries {
        let Some(shortcut) = Shortcut::parse(&entry.spec) else { continue };
        let keys = shortcut.label(mac);
        let hit = needle.is_empty()
            || [entry.title, entry.menu, &keys].iter().any(|text| text.to_lowercase().contains(&needle));
        if !hit {
            continue;
        }
        let row = Row { title: entry.title.to_string(), keys };
        match out.iter_mut().find(|(menu, _)| *menu == entry.menu) {
            Some((_, rows)) => rows.push(row),
            None => out.push((entry.menu, vec![row])),
        }
    }
    out
}

/// Deals `groups` into `columns` columns, each group to the shortest column
/// (a header counts as one row), keeping their order within a column.
pub fn columns<T: Clone>(groups: &[(&'static str, Vec<T>)], columns: usize) -> Vec<Vec<(&'static str, Vec<T>)>> {
    let mut out: Vec<Vec<(&'static str, Vec<T>)>> = vec![Vec::new(); columns.max(1)];
    let mut heights = vec![0usize; out.len()];
    for group in groups {
        let shortest = (0..heights.len()).min_by_key(|i| heights[*i]).unwrap_or(0);
        heights[shortest] += group.1.len() + 1;
        out[shortest].push(group.clone());
    }
    out
}

/// The cheatsheet overlay.
#[derive(Debug, Default)]
pub struct Cheatsheet {
    open: bool,
    filter: String,
    /// The filter field takes focus on the first frame shown.
    focus: bool,
}

impl Cheatsheet {
    fn close(&mut self) {
        self.open = false;
        self.filter.clear();
    }
}

impl Part for Cheatsheet {
    fn id(&self) -> &'static str {
        "cheatsheet"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn on_action(&mut self, action: Action, _cx: &Cx) -> bool {
        if action != Action::ToggleCheatsheet {
            return false;
        }
        if self.open {
            self.close();
        } else {
            self.open = true;
            self.focus = true;
        }
        true
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        // Field, not Exclusive: the shortcut must still reach `on_action`.
        if self.open {
            Keyboard::Field
        } else {
            Keyboard::None
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        if !self.open {
            return Vec::new();
        }
        let mac = cfg!(target_os = "macos");
        let entries = crate::keymap::current().entries();
        let screen = ui.ctx().content_rect();
        let width = (screen.width() - 2.0 * Space::XXL).min(CARD_WIDTH);
        let count = ((width / COLUMN_MIN).floor() as usize).clamp(1, COLUMNS);
        let tokens = cx.tokens;
        let modal = egui::Modal::new(egui::Id::unique("cheatsheet")).show(ui.ctx(), |ui| {
            ui.set_width(width);
            ui.label(Type::Title.rich("Keyboard Shortcuts"));
            ui.add_space(Space::MD);
            let field = text_field(ui, &mut self.filter, "Filter commands and keys");
            if std::mem::take(&mut self.focus) {
                field.request_focus();
            }
            ui.add_space(Space::LG);
            let shown = groups(&entries, &self.filter, mac);
            if shown.is_empty() {
                ui.label(Type::Body.rich("No shortcut matches.").color(tokens.text_faint));
                return;
            }
            egui::ScrollArea::vertical().max_height(screen.height() * LIST_HEIGHT).auto_shrink([false, true]).show(
                ui,
                |ui| {
                    ui.columns(count, |cols| {
                        for (ui, column) in cols.iter_mut().zip(columns(&shown, count)) {
                            for (menu, rows) in column {
                                ui.label(Type::Section.rich(menu).color(tokens.text_muted));
                                ui.add_space(Space::XS);
                                for row in rows {
                                    row_ui(ui, &row, tokens);
                                }
                                ui.add_space(Space::LG);
                            }
                        }
                    });
                },
            );
        });
        if modal.should_close() {
            self.close();
        }
        Vec::new()
    }
}

/// One row: the title left, the shortcut in a key cap right.
fn row_ui(ui: &mut egui::Ui, row: &Row, t: &super::Tokens) {
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), Type::Control.font().size + 2.0 * Space::XS), Sense::hover());
    let painter = ui.painter();
    let mid = rect.center().y;
    let cap = painter.layout_no_wrap(row.keys.clone(), Type::MonoCaption.font(), t.text_dim);
    let size = cap.size() + 2.0 * vec2(Space::SM, Space::XXS);
    let cap_rect = egui::Rect::from_min_size(egui::pos2(rect.right() - size.x, mid - size.y / 2.0), size);
    painter.rect(cap_rect, Radius::SM, t.control, Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
    painter.galley(cap_rect.center() - cap.size() / 2.0, cap, t.text_dim);
    let title = painter.layout(
        row.title.clone(),
        Type::Control.font(),
        t.text,
        (cap_rect.left() - rect.left() - Space::MD).max(0.0),
    );
    painter.galley(egui::pos2(rect.left(), mid - title.size().y / 2.0), title, t.text);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &'static str, title: &'static str, menu: &'static str, spec: &str) -> Entry {
        Entry { id, title, menu, default_spec: spec.into(), spec: spec.into() }
    }

    fn sample() -> Vec<Entry> {
        vec![
            entry("a", "New Tab", "File", "Primary+T"),
            entry("b", "Find", "Edit", "Primary+F"),
            entry("c", "Close Tab", "File", "Primary+W"),
            entry("d", "Unbound", "File", ""),
        ]
    }

    #[test]
    fn groups_by_menu_and_skips_unbound() {
        let g = groups(&sample(), "", true);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].0, "File");
        assert_eq!(g[0].1.len(), 2);
        assert_eq!(g[0].1[0], Row { title: "New Tab".into(), keys: "\u{2318}T".into() });
    }

    #[test]
    fn filter_matches_title_menu_and_keys() {
        assert_eq!(groups(&sample(), "find", true).len(), 1);
        assert_eq!(groups(&sample(), "FILE", true)[0].1.len(), 2);
        assert_eq!(groups(&sample(), "ctrl+shift+w", false)[0].1[0].title, "Close Tab");
        assert!(groups(&sample(), "zzz", true).is_empty());
    }

    #[test]
    fn columns_balance_and_keep_every_group() {
        let g = groups(&sample(), "", true);
        let cols = columns(&g, 2);
        assert_eq!(cols.len(), 2);
        assert_eq!(cols.iter().map(Vec::len).sum::<usize>(), 2);
        assert_eq!(columns(&g, 0).len(), 1);
    }

    #[test]
    fn the_live_keymap_lists_the_cheatsheet_itself() {
        let entries = crate::keymap::Keymap::defaults(true).entries();
        let g = groups(&entries, "shortcuts", true);
        assert!(g.iter().flat_map(|(_, rows)| rows).any(|r| r.title.contains("Shortcuts")));
    }
}
