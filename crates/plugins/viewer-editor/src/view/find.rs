use super::*;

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
        let from = if forward && !from_start { sel.end() } else { sel.start() };
        if let Some(i) = search::next_match(&self.find.matches, from, forward) {
            self.go_to_match(i);
        }
    }

    pub(super) fn replace_current(&mut self) {
        let Some(doc) = self.doc.as_mut() else { return };
        self.find.refresh(doc);
        let range = doc.primary().range();
        if self.find.matches.contains(&range) {
            doc.replace_matches(&[range], &self.find.replacement, Instant::now());
        }
        self.step(true, false);
    }

    pub(super) fn replace_all(&mut self) {
        let Some(doc) = self.doc.as_mut() else { return };
        self.find.refresh(doc);
        let matches = std::mem::take(&mut self.find.matches);
        doc.replace_matches(&matches, &self.find.replacement, Instant::now());
        self.find.computed = None;
    }

    pub(super) fn find_bar(&mut self, ui: &mut Ui, theme: &Theme, text_id: egui::Id) {
        let mut step: Option<(bool, bool)> = None;
        let mut close = false;
        let mut replace_one = false;
        let mut replace_all = false;
        if let Some(doc) = self.doc.as_ref() {
            self.find.refresh(doc);
        }
        let current = self.doc.as_ref().and_then(|d| self.find.current(d));
        ui.horizontal(|ui| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.find.query.text).hint_text("Find").desired_width(FIND_FIELD_WIDTH),
            );
            boo_plugin::style::focus_ring(ui, &response);
            if self.find.focus_query {
                response.request_focus();
                self.find.focus_query = false;
            }
            if response.changed() {
                step = Some((true, true));
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                step = Some((!ui.input(|i| i.modifiers.shift), false));
                response.request_focus();
            }
            if response.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                close = true;
            }
            // Selected labels take `selection.stroke`, the field focus colour.
            ui.visuals_mut().selection.stroke.color = ui.visuals().text_color();
            let case = ui.selectable_label(self.find.query.case_sensitive, "Aa").on_hover_text("Match case");
            let word = ui.selectable_label(self.find.query.whole_word, "W").on_hover_text("Whole word");
            if case.clicked() {
                self.find.query.case_sensitive ^= true;
                step = Some((true, true));
            }
            if word.clicked() {
                self.find.query.whole_word ^= true;
                step = Some((true, true));
            }
            let count = self.find.matches.len();
            let label = match current {
                Some(i) if count > 0 => format!("{} of {count}", i + 1),
                _ if self.find.query.text.is_empty() => String::new(),
                _ => format!("{count} found"),
            };
            ui.label(Type::Body.rich(label).color(if count == 0 && !self.find.query.text.is_empty() {
                theme.red
            } else {
                theme.text_secondary
            }));
            if kit::tool_button(ui, Icon::ArrowUp, "Previous (Shift+Return)").clicked() {
                step = Some((false, false));
            }
            if kit::tool_button(ui, Icon::ArrowDown, "Next (Return)").clicked() {
                step = Some((true, false));
            }
            if kit::tool_button(ui, Icon::X, "Close (Escape)").clicked() {
                close = true;
            }
        });
        if self.find.replace {
            ui.horizontal(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.find.replacement)
                        .hint_text("Replace")
                        .desired_width(FIND_FIELD_WIDTH),
                );
                boo_plugin::style::focus_ring(ui, &response);
                if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    replace_one = true;
                    response.request_focus();
                }
                if response.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                    close = true;
                }
                if ui.add(Button::secondary("Replace").size(ButtonSize::Sm)).clicked() {
                    replace_one = true;
                }
                if ui.add(Button::secondary("All").size(ButtonSize::Sm)).clicked() {
                    replace_all = true;
                }
            });
        }
        if let Some((forward, from_start)) = step {
            self.step(forward, from_start);
        }
        if replace_one {
            self.replace_current();
        }
        if replace_all {
            self.replace_all();
        }
        if close {
            self.find.open = false;
            ui.memory_mut(|m| m.request_focus(text_id));
        }
    }
}
