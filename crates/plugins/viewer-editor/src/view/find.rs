use boo_plugin::egui::StrokeKind;
use boo_plugin::style::{Radius, Size};

use super::*;

/// The width the match count keeps, so the buttons after it hold still.
const COUNT_WIDTH: f32 = 84.0;
/// The side of an option toggle inside the find field.
const TOGGLE: f32 = 20.0;
/// The gap between option toggles, and between the last and the field edge.
const TOGGLE_GAP: f32 = 2.0;

/// A find or replace field: a [`Size::CONTROL_SM`] tall well, as tall as the
/// buttons beside it, with a frameless text edit and `trailing` points kept
/// free on its right for option toggles. Returns the edit and the free strip.
fn field_box(ui: &mut Ui, width: f32, trailing: f32, edit: egui::TextEdit<'_>) -> (egui::Response, Rect) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, Size::CONTROL_SM), Sense::hover());
    let visuals = ui.visuals();
    let radius = Radius::corners(Radius::CONTROL);
    ui.painter().rect(rect, radius, visuals.extreme_bg_color, visuals.widgets.inactive.bg_stroke, StrokeKind::Inside);
    let strip = Rect::from_min_max(
        egui::pos2(rect.right() - trailing - TOGGLE_GAP, rect.top()),
        egui::pos2(rect.right() - TOGGLE_GAP, rect.bottom()),
    );
    let text = Rect::from_min_max(
        egui::pos2(rect.left() + Space::MD, rect.top()),
        egui::pos2(strip.left() - Space::XS, rect.bottom()),
    );
    let edit = edit
        .frame(egui::Frame::NONE)
        .font(Type::Control.font())
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(text.width());
    let response = ui.put(text, edit);
    boo_plugin::style::focus_ring_at(ui, &response, rect, radius);
    (response, strip)
}

impl EditorTab {
    /// Selects match `index` and scrolls to it.
    pub(super) fn go_to_match(&mut self, index: usize) {
        if let (Some(doc), Some(range)) = (self.doc.as_mut(), self.find.matches.get(index).cloned()) {
            doc.select_range(range);
            self.reveal = Reveal::Center;
        }
    }

    /// Goes to the next or previous match from the primary selection.
    pub(super) fn step(&mut self, forward: bool, from_start: bool) {
        let Some(doc) = self.doc.as_ref() else { return };
        self.find.refresh(doc);
        let sel = doc.primary();
        // Inside a scope, a fresh query starts at the scope, not at the
        // selection that is the scope.
        let from = match &self.find.query.scope {
            Some(scope) if from_start => scope.start,
            _ if forward && !from_start => sel.end(),
            _ => sel.start(),
        };
        if let Some(i) = search::next_match(&self.find.matches, from, forward) {
            self.go_to_match(i);
        }
    }

    pub(super) fn replace_current(&mut self) {
        let Some(doc) = self.doc.as_mut() else { return };
        self.find.refresh(doc);
        let range = doc.primary().range();
        if self.find.matches.contains(&range) {
            let with =
                search::replacements(doc, &self.find.query, std::slice::from_ref(&range), &self.find.replacement);
            self.find.shift_scope(range.len(), with[0].chars().count());
            doc.replace_matches(&[range], &with, Instant::now());
        }
        self.step(true, false);
    }

    pub(super) fn replace_all(&mut self) {
        let Some(doc) = self.doc.as_mut() else { return };
        self.find.refresh(doc);
        let matches = std::mem::take(&mut self.find.matches);
        let with = search::replacements(doc, &self.find.query, &matches, &self.find.replacement);
        let removed: usize = matches.iter().map(Range::len).sum();
        let inserted: usize = with.iter().map(|w| w.chars().count()).sum();
        self.find.shift_scope(removed, inserted);
        doc.replace_matches(&matches, &with, Instant::now());
        self.find.computed = None;
    }

    /// Turns find-in-selection on (scoped to the primary selection, when it
    /// is not empty) or off.
    fn toggle_in_selection(&mut self) {
        let scope = self.doc.as_ref().map(|d| d.primary().range()).filter(|r| !r.is_empty());
        self.find.query.scope = match self.find.query.scope {
            Some(_) => None,
            None => scope,
        };
    }

    pub(super) fn find_bar(&mut self, ui: &mut Ui, theme: &Theme, text_id: egui::Id) {
        let mut step: Option<(bool, bool)> = None;
        let mut close = false;
        let mut replace_one = false;
        let mut replace_all = false;
        let mut in_selection = false;
        if let Some(doc) = self.doc.as_ref() {
            self.find.refresh(doc);
        }
        let current = self.doc.as_ref().and_then(|d| self.find.current(d));
        let count = self.find.matches.len();
        let typed = !self.find.query.text.is_empty();
        let field_width = (ui.available_width() * 0.4).clamp(FIND_FIELD_WIDTH, FIND_FIELD_WIDTH * 1.8);
        let field_id = ui.make_persistent_id("boo-editor-find");

        kit::bar(ui, theme, Edge::Top, |ui| {
            let expand = if self.find.replace { Icon::ChevronDown } else { Icon::ChevronRight };
            if ui.add(Button::icon_only(expand).size(ButtonSize::Sm).tooltip("Toggle replace")).clicked() {
                self.find.replace ^= true;
            }
            // Up and Down walk the recent queries; read them before the
            // field takes the keys.
            if ui.memory(|m| m.has_focus(field_id)) {
                let up = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
                let down = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
                if (up || down) && self.find.walk_history(up) {
                    step = Some((true, true));
                }
            }
            let miss = typed && count == 0;
            let edit = egui::TextEdit::singleline(&mut self.find.query.text)
                .id(field_id)
                .hint_text(Type::Control.rich("Find").color(theme.text_tertiary))
                .text_color_opt(miss.then_some(theme.red));
            let toggles_width = 4.0 * TOGGLE + 3.0 * TOGGLE_GAP;
            let (response, strip) = field_box(ui, field_width, toggles_width, edit);
            if self.find.focus_query {
                response.request_focus();
                // Select the seeded text, so typing replaces it.
                let mut state = egui::TextEdit::load_state(ui.ctx(), field_id).unwrap_or_default();
                let all =
                    egui::text::CCursorRange::two(CCursor::new(0), CCursor::new(self.find.query.text.chars().count()));
                state.cursor.set_char_range(Some(all));
                state.store(ui.ctx(), field_id);
                self.find.focus_query = false;
            }
            if response.changed() {
                self.find.history = None;
                step = Some((true, true));
            }
            let (enter, shift, escape) =
                ui.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift, i.key_pressed(Key::Escape)));
            if response.lost_focus() && enter {
                step = Some((!shift, false));
                search::remember(&self.find.query.text);
                response.request_focus();
            }
            if escape && (response.has_focus() || response.lost_focus()) {
                close = true;
            }

            let query = &mut self.find.query;
            let toggles = [
                (Icon::CaseSensitive, query.case_sensitive, "Match case"),
                (Icon::WholeWord, query.whole_word, "Match whole word"),
                (Icon::Regex, query.regex, "Use regular expression"),
                (Icon::TextSelect, query.scope.is_some(), "Find in selection"),
            ];
            // The options sit inside the field, on its right, like other editors.
            for (i, (icon, on, tip)) in toggles.into_iter().enumerate() {
                let x = strip.left() + i as f32 * (TOGGLE + TOGGLE_GAP);
                let at = Rect::from_min_size(egui::pos2(x, strip.center().y - TOGGLE / 2.0), Vec2::splat(TOGGLE));
                let toggle = Button::icon_only(icon).square(TOGGLE, IconSize::STANDARD).selected(on).tooltip(tip);
                if ui.put(at, toggle).clicked() {
                    match i {
                        0 => query.case_sensitive ^= true,
                        1 => query.whole_word ^= true,
                        2 => query.regex ^= true,
                        _ => in_selection = true,
                    }
                    step = Some((true, true));
                }
            }

            ui.add_space(Space::SM);
            let (label, color) = match (&self.find.error, current) {
                (Some(error), _) => (error.clone(), theme.red),
                (None, Some(i)) => (format!("{} of {count}", i + 1), theme.text_secondary),
                (None, None) if count > 0 => (format!("{count} results"), theme.text_secondary),
                (None, None) => ("No results".into(), if typed { theme.red } else { theme.text_tertiary }),
            };
            let label = if count >= search::MAX_MATCHES { format!("{label}+") } else { label };
            ui.allocate_ui_with_layout(
                Vec2::new(COUNT_WIDTH, ui.available_height()),
                egui::Layout::left_to_right(Align::Center),
                |ui| {
                    ui.add(egui::Label::new(Type::Caption.rich(label).color(color)).truncate())
                        .on_hover_text(self.find.error.clone().unwrap_or_default());
                },
            );
            let some = count > 0;
            let nav = |ui: &mut Ui, icon, tip| {
                ui.add(Button::icon_only(icon).size(ButtonSize::Sm).enabled(some).tooltip(tip)).clicked()
            };
            if nav(ui, Icon::ArrowUp, "Previous match (Shift+Return)") {
                step = Some((false, false));
                search::remember(&self.find.query.text);
            }
            if nav(ui, Icon::ArrowDown, "Next match (Return)") {
                step = Some((true, false));
                search::remember(&self.find.query.text);
            }
            kit::bar_end(ui, |ui| {
                if ui.add(Button::icon_only(Icon::X).size(ButtonSize::Sm).tooltip("Close (Escape)")).clicked() {
                    close = true;
                }
            });
        });
        if self.find.replace {
            kit::bar(ui, theme, Edge::Top, |ui| {
                // Line the field up under the find field.
                ui.add_space(Size::CONTROL_SM + ui.spacing().item_spacing.x);
                let hint = if self.find.query.regex { "Replace ($1 for a group)" } else { "Replace" };
                let edit = egui::TextEdit::singleline(&mut self.find.replacement)
                    .hint_text(Type::Control.rich(hint).color(theme.text_tertiary));
                let (response, _) = field_box(ui, field_width, 0.0, edit);
                ui.add_space(Space::SM);
                if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    replace_one = true;
                    response.request_focus();
                }
                if ui.input(|i| i.key_pressed(Key::Escape)) && (response.has_focus() || response.lost_focus()) {
                    close = true;
                }
                let some = count > 0;
                let button = |icon, tip| Button::icon_only(icon).size(ButtonSize::Sm).enabled(some).tooltip(tip);
                if ui.add(button(Icon::Replace, "Replace (Return)")).clicked() {
                    replace_one = true;
                }
                if ui.add(button(Icon::ReplaceAll, "Replace all")).clicked() {
                    replace_all = true;
                }
            });
        }
        if in_selection {
            self.toggle_in_selection();
        }
        if let Some((forward, from_start)) = step {
            self.step(forward, from_start);
        }
        if replace_one {
            search::remember(&self.find.query.text);
            self.replace_current();
        }
        if replace_all {
            search::remember(&self.find.query.text);
            self.replace_all();
        }
        if close {
            search::remember(&self.find.query.text);
            self.find.open = false;
            ui.memory_mut(|m| m.request_focus(text_id));
        }
    }
}
