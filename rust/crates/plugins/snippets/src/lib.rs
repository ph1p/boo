//! Snippets: saved terminal commands (Swift's `SnippetsPlugin`). A click
//! runs one in the focused terminal; the context menu pastes it without
//! running, edits or removes it. Stored in `~/.boo/snippets.json`, shared
//! with the Swift app.

pub mod model;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use boo_plugin::egui::{self, Sense, Shape, TextEdit, Ui};
use boo_plugin::style::{paint_icon, Button, ButtonSize, Icon, IconSize, Radius, Space, Type};
use boo_plugin::{ui, Command, Manifest, Plugin, PluginContext, Registry, Theme};

pub use model::{Snippet, SnippetStore};

pub const ID: &str = "snippets";
const ADD: &str = "snippets.add";
/// How often the panel checks the file for outside changes.
const RELOAD_EVERY: Duration = Duration::from_secs(1);

/// Adds the plugin to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_plugin(SnippetsPlugin::new(default_path()));
}

/// `~/.boo/snippets.json`.
pub fn default_path() -> PathBuf {
    home_dir().join(".boo").join("snippets.json")
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}

/// The add/edit form.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    /// `None`: a new snippet.
    pub id: Option<String>,
    pub name: String,
    pub command: String,
    pub description: String,
}

pub struct SnippetsPlugin {
    path: PathBuf,
    store: Option<SnippetStore>,
    checked: Option<Instant>,
    query: String,
    form: Option<Form>,
    error: Option<String>,
}

impl SnippetsPlugin {
    pub fn new(path: PathBuf) -> Self {
        Self { path, store: None, checked: None, query: String::new(), form: None, error: None }
    }

    fn store(&mut self) -> &mut SnippetStore {
        let path = &self.path;
        self.store.get_or_insert_with(|| SnippetStore::open(path.clone()))
    }

    pub fn snippets(&mut self) -> &[Snippet] {
        self.store().snippets()
    }

    /// Opens the form for a new snippet.
    pub fn begin_add(&mut self) {
        self.form = Some(Form::default());
    }

    pub fn begin_edit(&mut self, id: &str) {
        if let Some(s) = self.store().get(id).cloned() {
            self.form = Some(Form { id: Some(s.id), name: s.name, command: s.command, description: s.description });
        }
    }

    pub fn form_mut(&mut self) -> Option<&mut Form> {
        self.form.as_mut()
    }

    /// Saves the form; keeps it open when the name or command is empty.
    pub fn save_form(&mut self) -> bool {
        let Some(form) = self.form.clone() else { return false };
        if !model::can_save(&form.name, &form.command) {
            return false;
        }
        let store = self.store();
        let result = match &form.id {
            Some(id) => store.update(id, &form.name, &form.command, &form.description),
            None => store.add(&form.name, &form.command, &form.description).map(|_| ()),
        };
        self.set_result(result);
        self.form = None;
        true
    }

    pub fn remove(&mut self, id: &str) {
        let result = self.store().remove(id);
        self.set_result(result);
    }

    fn set_result(&mut self, result: std::io::Result<()>) {
        self.error = result.err().map(|e| format!("Could not save snippets: {e}"));
    }

    /// Types the snippet's command and presses return.
    pub fn run(&mut self, id: &str, cx: &mut PluginContext) {
        if let Some(command) = self.store().get(id).map(|s| s.command.clone()) {
            cx.host.exec(&command);
        }
    }

    /// Types the snippet's command without running it.
    pub fn paste(&mut self, id: &str, cx: &mut PluginContext) {
        if let Some(command) = self.store().get(id).map(|s| s.command.clone()) {
            cx.host.send_text(&command);
        }
    }

    fn draw_form(&mut self, ui: &mut Ui, theme: &Theme) {
        let Some(form) = self.form.as_mut() else { return };
        ui::section(ui, theme, if form.id.is_some() { "Edit Snippet" } else { "New Snippet" });
        let width = ui.available_width();
        ui.add(TextEdit::singleline(&mut form.name).hint_text("Name").desired_width(width));
        ui.add(
            TextEdit::multiline(&mut form.command)
                .hint_text("Command")
                .font(egui::TextStyle::Monospace)
                .desired_rows(2)
                .desired_width(width),
        );
        ui.add(TextEdit::singleline(&mut form.description).hint_text("Description (optional)").desired_width(width));
        let valid = model::can_save(&form.name, &form.command);
        let mut save = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            cancel = ui.add(Button::secondary("Cancel").size(ButtonSize::Sm)).clicked();
            save = ui.add(Button::primary("Save").size(ButtonSize::Sm).enabled(valid)).clicked();
        });
        if save {
            self.save_form();
        } else if cancel {
            self.form = None;
        }
    }
}

impl Plugin for SnippetsPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Snippets", "curlybraces.square")
            .description("Save and paste frequently-used terminal commands")
            .order(60)
    }

    fn deactivate(&mut self) {
        self.store = None;
        self.form = None;
    }

    fn update(&mut self, _cx: &mut PluginContext) {
        if self.checked.is_some_and(|t| t.elapsed() < RELOAD_EVERY) {
            return;
        }
        self.checked = Some(Instant::now());
        // Keep an open edit form's target; a reload only refreshes the list.
        self.store().reload_if_changed();
    }

    fn commands(&self) -> Vec<Command> {
        vec![Command::new(ADD, "New Snippet…")]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        if id != ADD {
            return false;
        }
        cx.host.show_sidebar_panel(ID);
        self.begin_add();
        true
    }

    fn sidebar(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        let theme = cx.theme;
        ui.horizontal(|ui| {
            ui::section(ui, theme, "Snippets");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::tool_button(ui, Icon::Plus, "Add snippet").clicked() {
                    self.begin_add();
                }
            });
        });
        if let Some(error) = &self.error {
            ui::error(ui, theme, error);
        }
        if self.form.is_some() {
            self.draw_form(ui, theme);
            return;
        }
        if self.store().snippets().is_empty() {
            ui.add_space(Space::MD);
            ui::empty(ui, theme, "No snippets yet");
            ui::empty(ui, theme, "Add commands you use often");
            return;
        }
        ui::search(ui, &mut self.query, "Filter snippets");
        ui.add_space(Space::XS);
        let query = self.query.clone();
        let shown = self.store().filter(&query);
        if shown.is_empty() {
            ui::empty(ui, theme, "No matches");
            return;
        }
        let snippets: Vec<Snippet> = shown.iter().map(|&i| self.store().snippets()[i].clone()).collect();
        let mut action = None;
        for snippet in &snippets {
            let response = snippet_row(ui, theme, snippet);
            if response.clicked() {
                action = Some(Action::Run(snippet.id.clone()));
            }
            response.context_menu(|ui| {
                if ui.button("Run").clicked() {
                    action = Some(Action::Run(snippet.id.clone()));
                }
                if ui.button("Paste without running").clicked() {
                    action = Some(Action::Paste(snippet.id.clone()));
                }
                ui.separator();
                if ui.button("Edit…").clicked() {
                    action = Some(Action::Edit(snippet.id.clone()));
                }
                if ui.button("Remove").clicked() {
                    action = Some(Action::Remove(snippet.id.clone()));
                }
            });
        }
        match action {
            Some(Action::Run(id)) => self.run(&id, cx),
            Some(Action::Paste(id)) => self.paste(&id, cx),
            Some(Action::Edit(id)) => self.begin_edit(&id),
            Some(Action::Remove(id)) => self.remove(&id),
            None => {}
        }
    }
}

enum Action {
    Run(String),
    Paste(String),
    Edit(String),
    Remove(String),
}

/// One snippet: name, command in monospace, the description; a ▶ on hover.
fn snippet_row(ui: &mut Ui, theme: &Theme, snippet: &Snippet) -> egui::Response {
    let background = ui.painter().add(Shape::Noop);
    let inner = ui.vertical(|ui| {
        ui.add_space(Space::XS);
        ui.horizontal(|ui| {
            ui.add_space(Space::SM);
            ui.label(Type::Body.rich(snippet.name.as_str()).color(theme.foreground));
        });
        ui.horizontal(|ui| {
            ui.add_space(Space::SM);
            ui.add(egui::Label::new(Type::MonoBody.rich(snippet.command.as_str()).color(theme.muted)).truncate());
        });
        if !snippet.description.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(Space::SM);
                ui.add(egui::Label::new(Type::Body.rich(snippet.description.as_str()).color(theme.muted)).truncate());
            });
        }
        ui.add_space(Space::XS);
    });
    let mut rect = inner.response.rect;
    rect.set_width(ui.available_width());
    let response = ui.interact(rect, ui.make_persistent_id(("snippet", &snippet.id)), Sense::click());
    if response.hovered() {
        ui.painter().set(background, Shape::rect_filled(rect, Radius::SM, theme.highlight));
        let center = egui::pos2(rect.right() - 10.0, rect.center().y);
        paint_icon(ui.painter(), center, Icon::Play, IconSize::INLINE, theme.accent);
    }
    response.on_hover_text(&snippet.command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{RecordingHost, TerminalContext};

    fn plugin() -> (SnippetsPlugin, PathBuf) {
        let dir = std::env::temp_dir().join(format!("boo-snippets-plugin-{}", boo_plugin::Id::new()));
        (SnippetsPlugin::new(dir.join("snippets.json")), dir)
    }

    #[test]
    fn manifest_matches_swift() {
        let (p, _) = plugin();
        let m = p.manifest();
        assert_eq!(m.id, "snippets");
        assert_eq!(m.name, "Snippets");
        assert!(m.default_enabled);
        assert!(m.settings.is_empty());
    }

    #[test]
    fn form_adds_and_edits() {
        let (mut p, dir) = plugin();
        p.begin_add();
        assert!(!p.save_form(), "empty form is not saved");
        let form = p.form_mut().unwrap();
        form.name = "List".into();
        form.command = "ls -la".into();
        assert!(p.save_form());
        let id = p.snippets()[0].id.clone();
        p.begin_edit(&id);
        p.form_mut().unwrap().command = "ls".into();
        assert!(p.save_form());
        assert_eq!(p.snippets().len(), 1);
        assert_eq!(p.snippets()[0].command, "ls");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn run_and_paste_type_into_terminal() {
        let (mut p, dir) = plugin();
        p.begin_add();
        let form = p.form_mut().unwrap();
        form.name = "Size".into();
        form.command = "du -sh".into();
        p.save_form();
        let id = p.snippets()[0].id.clone();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        p.run(&id, &mut cx);
        p.paste(&id, &mut cx);
        assert_eq!(
            host.calls_to("control send_text"),
            vec![r#"control send_text {"text":"du -sh\r"}"#, r#"control send_text {"text":"du -sh"}"#]
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn add_command_opens_form() {
        let (mut p, _) = plugin();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(p.run_command(ADD, &mut cx));
        assert!(p.form_mut().is_some());
        assert!(!p.run_command("other", &mut cx));
    }
}
