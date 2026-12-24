//! New Agent… / Edit Agent…: the form over one agent file (a role a crew
//! can use). Save rewrites only the keys that changed, so comments and the
//! keys of other tools stay (`catalog::patch_front`). A file in another
//! tool's folder (`catalog::owner`) is edited in place, never moved.

use std::path::{Path, PathBuf};

use boo_core::agents::catalog::{
    agent_dir, global_agent_dirs, project_root, read_agent, rename_member, shared_with, AgentDef, Catalog, Opened,
    Scope,
};
use boo_core::agents::AgentKind;
use boo_plugin::egui;
use boo_plugin::style::{Icon, Select, Space, Type};
use boo_plugin::ui::{field_label, text_area, text_field, Dialog, Outcome};
use boo_plugin::{NativeFrame, NativeWindow, PluginContext, ToastKind, Window};

use crate::scan::installed_agents;
use crate::state::Shared;

pub const NEW_TITLE: &str = "New Agent";
pub const EDIT_TITLE: &str = "Edit Agent";
const WIDTH: f32 = 440.0;
const OPEN_HEIGHT: f32 = 640.0;
const PROMPT_ROWS: usize = 10;
const NAME_NUDGE: &str = "Name the agent.";

/// The file the agent editor opens next.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    New,
    File(PathBuf),
}

/// What the dialog holds while open.
#[derive(Default)]
struct Form {
    /// The project folder new project files go in; None offers global only.
    root: Option<PathBuf>,
    boo_dir: Option<PathBuf>,
    /// The file being edited; None for a new one.
    opened: Option<Opened>,
    scope: Option<Scope>,
    name: String,
    description: String,
    /// `boo.agent` as written; None = the lead's harness.
    harness: Option<String>,
    model: String,
    /// `boo.writes`, comma separated.
    writes: String,
    prompt: String,
    /// The harnesses on this machine.
    installed: Vec<AgentKind>,
    /// Every agent file's name and path, for the name-taken check.
    known: Vec<(String, PathBuf)>,
    /// Save found the name taken by this file: asking whether to go on.
    asking: Option<PathBuf>,
    error: Option<String>,
    focus: bool,
    nudge: bool,
}

/// What Save did.
#[derive(Debug, PartialEq)]
enum Saved {
    /// Written there; the crews it renamed the agent in.
    Done(PathBuf, Vec<PathBuf>),
    /// The name is taken by another file: ask first.
    Taken(PathBuf),
}

impl Form {
    /// The form for `target`, read from the catalog of `root`.
    fn load(target: &Target, root: Option<PathBuf>, boo_dir: Option<PathBuf>, installed: Vec<AgentKind>) -> Form {
        let catalog = match &root {
            Some(root) => Catalog::load(root, boo_dir.as_deref()),
            None => Catalog::load(Path::new(""), boo_dir.as_deref()),
        };
        let mut known: Vec<(String, PathBuf)> =
            catalog.agents.iter().map(|agent| (agent.name.clone(), agent.path.clone())).collect();
        known.extend(catalog.shadowed.iter().filter(|s| s.kind == "agent").map(|s| (s.name.clone(), s.hidden.clone())));
        let mut form = Form {
            scope: Some(if root.is_some() { Scope::Project } else { Scope::Global }),
            root,
            boo_dir,
            installed,
            focus: true,
            ..Form::default()
        };
        if let Target::File(path) = target {
            match read_agent(path, scope_of(path, form.boo_dir.as_deref())) {
                Ok((agent, opened)) => form.fill(agent, opened),
                Err(error) => form.error = Some(error),
            }
        }
        form.known = known;
        form
    }

    fn fill(&mut self, agent: AgentDef, opened: Opened) {
        self.scope = Some(agent.scope);
        self.name = agent.name;
        self.description = agent.description;
        self.harness = agent.agent;
        self.model = agent.model.unwrap_or_default();
        self.writes = agent.writes.join(", ");
        self.prompt = agent.body;
        self.opened = Some(opened);
    }

    fn title(&self) -> &'static str {
        if self.opened.is_some() {
            EDIT_TITLE
        } else {
            NEW_TITLE
        }
    }

    /// Where a new file goes, or the opened file's path.
    fn path(&self) -> Option<PathBuf> {
        if let Some(opened) = &self.opened {
            return Some(opened.path.clone());
        }
        let dir = agent_dir(self.scope?, self.root.as_deref().unwrap_or(Path::new("")), self.boo_dir.as_deref())?;
        Some(dir.join(format!("{}.md", self.name.trim())))
    }

    /// The agent the form holds.
    fn agent(&self) -> Option<AgentDef> {
        let text = |value: &str| Some(value.trim().to_string()).filter(|value| !value.is_empty());
        Some(AgentDef {
            name: self.name.trim().to_string(),
            description: self.description.trim().to_string(),
            agent: self.harness.as_deref().and_then(text),
            model: text(&self.model),
            writes: self.writes.split(',').filter_map(text).collect(),
            body: self.prompt.trim().to_string(),
            path: self.path()?,
            scope: self.scope?,
        })
    }

    /// Saves the agent. A name another agent file uses asks first, unless
    /// `anyway`: two files of one name hide one of them.
    fn save(&self, anyway: bool) -> Result<Saved, String> {
        let agent = self.agent().ok_or("Pick where the agent goes.")?;
        let old = self.opened.as_ref().map(|opened| opened.name.clone());
        if !anyway && old.as_deref() != Some(agent.name.as_str()) {
            let own = self.opened.as_ref().map(|opened| opened.path.as_path());
            if let Some((_, path)) =
                self.known.iter().find(|(name, path)| *name == agent.name && Some(path.as_path()) != own)
            {
                return Ok(Saved::Taken(path.clone()));
            }
        }
        let path = agent.save(self.opened.as_ref())?;
        // Project crews follow a rename; global crews may serve other projects.
        let mut crews = Vec::new();
        if let (Some(old), Some(root)) = (old.filter(|old| *old != agent.name), &self.root) {
            let catalog = Catalog::load(root, None);
            let project: Vec<_> = catalog.crews.into_iter().filter(|crew| crew.scope == Scope::Project).collect();
            crews = rename_member(&project, &old, &agent.name)?;
        }
        Ok(Saved::Done(path, crews))
    }

    /// The harness choices: the lead's, the installed ones, the others, and a
    /// value Boo does not know as written.
    fn harness_options(&self) -> Vec<(Option<String>, String)> {
        let mut options = vec![(None, "Default (lead's)".to_string())];
        let installed = AgentKind::TASK_KINDS.into_iter().filter(|kind| self.installed.contains(kind));
        let missing = AgentKind::TASK_KINDS.into_iter().filter(|kind| !self.installed.contains(kind));
        options.extend(installed.map(|kind| (Some(kind.ipc_name().to_string()), kind.display_name().to_string())));
        options.extend(
            missing.map(|kind| (Some(kind.ipc_name().to_string()), format!("{} (not installed)", kind.display_name()))),
        );
        if let Some(raw) =
            self.harness.as_ref().filter(|raw| !options.iter().any(|(value, _)| value.as_ref() == Some(*raw)))
        {
            options.push((Some(raw.clone()), raw.clone()));
        }
        options
    }

    /// A warning for a `boo.agent` value no harness answers to.
    fn harness_warning(&self) -> Option<String> {
        let raw = self.harness.as_deref().filter(|raw| !raw.trim().is_empty())?;
        AgentKind::infer(raw, Some(raw))
            .is_none()
            .then(|| format!("Boo knows no agent \"{raw}\": use one of {}.", AgentKind::ipc_name_list()))
    }
}

pub struct AgentEditWindow {
    shared: Shared,
    form: Form,
}

impl AgentEditWindow {
    pub fn new(shared: Shared) -> Self {
        AgentEditWindow { shared, form: Form::default() }
    }

    fn load(&mut self, cx: &PluginContext, target: &Target) {
        let (root, boo_dir, installed) = place(cx);
        self.form = Form::load(target, root, boo_dir, installed);
    }
}

/// `path` for the editors' caption: relative to the project, else with `~`.
pub(crate) fn shown_path(path: &Path, root: Option<&Path>, home: Option<&str>) -> String {
    let home = home.filter(|home| !home.is_empty());
    let short = if let Some(rel) = root.and_then(|root| path.strip_prefix(root).ok()) {
        rel.to_path_buf()
    } else if let Some(rel) = home.and_then(|home| path.strip_prefix(home).ok()) {
        Path::new("~").join(rel)
    } else {
        path.to_path_buf()
    };
    // Collected anew: a path joined from "a/b" mixes both separators on Windows.
    short.components().collect::<PathBuf>().display().to_string()
}

/// The terminal's folder: its local cwd, else its workspace folder.
pub(crate) fn folder(cx: &PluginContext) -> String {
    let terminal = cx.terminal;
    if terminal.local_cwd.is_empty() {
        terminal.workspace_folder.clone()
    } else {
        terminal.local_cwd.clone()
    }
}

/// Boo's own folder (`~/.boo`), home of the global crews and agents.
pub(crate) fn boo_dir() -> Option<PathBuf> {
    boo_core::path::boo_dir(&|key| std::env::var(key).ok())
}

/// The scope of a crew or agent file: global inside Boo's folder and in the
/// home folders of the other tools.
pub(crate) fn scope_of(path: &Path, boo_dir: Option<&Path>) -> Scope {
    let shared = |boo: &Path| path.parent().is_some_and(|dir| global_agent_dirs(boo).iter().any(|known| known == dir));
    if boo_dir.is_some_and(|boo| path.starts_with(boo) || shared(boo)) {
        Scope::Global
    } else {
        Scope::Project
    }
}

/// Where an editor works: the project of the terminal's folder (None
/// outside one), Boo's folder and the agent CLIs on this machine.
pub(crate) fn place(cx: &PluginContext) -> (Option<PathBuf>, Option<PathBuf>, Vec<AgentKind>) {
    let folder = folder(cx);
    let root = (!folder.is_empty()).then(|| PathBuf::from(project_root(&folder)));
    let boo = boo_dir();
    let installed = installed_agents(boo.as_deref().and_then(Path::parent));
    (root, boo, installed)
}

impl Window for AgentEditWindow {
    fn id(&self) -> &'static str {
        crate::AGENT_EDIT_WINDOW
    }

    fn title(&self) -> &'static str {
        NEW_TITLE
    }

    fn opened(&mut self, cx: &mut PluginContext) {
        let target = self.shared.borrow_mut().agent_edit.take().unwrap_or(Target::New);
        self.load(cx, &target);
    }

    fn native(&self) -> Option<NativeWindow> {
        let width = Dialog::new("agents.agent_edit", NEW_TITLE).width(WIDTH).window_width();
        Some(NativeWindow { size: [width, OPEN_HEIGHT], min_size: [width, 200.0], resizable: false })
    }

    fn show_native(&mut self, ui: &mut egui::Ui, frame: NativeFrame, open: &mut bool, cx: &mut PluginContext) {
        // Opened again while open: show the new target.
        let target = self.shared.borrow_mut().agent_edit.take();
        if let Some(target) = target {
            self.load(cx, &target);
        }
        let top = frame.title_bar;
        let form = &mut self.form;
        let home = crate::fetch::home();

        if let Some(taken) = form.asking.clone() {
            let message = format!(
                "{} already defines \"{}\". Two files of one name hide one of them. Save anyway?",
                shown_path(&taken, form.root.as_deref(), home.as_deref()),
                form.name.trim()
            );
            match Dialog::alert("agents.agent_edit.taken", "Name Taken")
                .icon(Icon::TriangleAlert)
                .message(&message)
                .width(WIDTH)
                .primary("Save Anyway")
                .ask_in(ui, top)
            {
                Outcome::Open => return,
                Outcome::Confirm => {
                    form.asking = None;
                    if finish(form.save(true), form, &self.shared, cx) {
                        *open = false;
                    }
                    return;
                }
                _ => form.asking = None,
            }
        }

        let title = form.title();
        let shared = form.opened.as_ref().and_then(|opened| shared_with(&opened.path));
        let message = match shared {
            Some(tool) => {
                format!("This file is shared with {tool}. Boo adds its own keys under boo: and keeps the rest.")
            }
            None => "A role a crew can use: who it is, which agent runs it, and its prompt.".to_string(),
        };
        let path = form.path().map(|path| shown_path(&path, form.root.as_deref(), home.as_deref()));
        let mut dialog =
            Dialog::new("agents.agent_edit", title).icon(Icon::Bot).width(WIDTH).message(&message).primary("Save");
        if form.opened.is_some() {
            dialog = dialog.alternate("Open File");
        }
        let outcome = dialog.show_in(ui, top, |ui, theme| {
            let width = ui.available_width();
            field_label(ui, theme, "Name");
            let name = text_field(ui, &mut form.name, "e.g. reviewer");
            if form.focus {
                name.request_focus();
                form.focus = false;
            }
            ui.add_space(Space::LG);
            field_label(ui, theme, "Description");
            text_field(ui, &mut form.description, "What it does, for the lead");
            ui.add_space(Space::LG);
            let gap = Space::LG;
            let half = (width - gap) / 2.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.vertical(|ui| {
                    ui.set_width(half);
                    field_label(ui, theme, "Agent");
                    let options = form.harness_options();
                    ui.add(Select::new("agents.agent_edit.harness", &mut form.harness).options(options).width(half));
                });
                ui.vertical(|ui| {
                    ui.set_width(half);
                    field_label(ui, theme, "Model (optional)");
                    text_field(ui, &mut form.model, "The agent's default");
                });
            });
            if let Some(warning) = form.harness_warning() {
                ui.add_space(Space::SM);
                ui.label(Type::Caption.rich(warning).color(theme.warning));
            }
            ui.add_space(Space::LG);
            field_label(ui, theme, "May edit (optional)");
            text_field(ui, &mut form.writes, "e.g. src/**, docs/**");
            ui.add_space(Space::LG);
            field_label(ui, theme, "Prompt");
            text_area(ui, &mut form.prompt, "How this role works", PROMPT_ROWS);
            if form.opened.is_none() && form.root.is_some() {
                ui.add_space(Space::LG);
                field_label(ui, theme, "Where");
                let scopes = [(Some(Scope::Project), "This project"), (Some(Scope::Global), "Every project (~/.boo)")];
                ui.add(Select::new("agents.agent_edit.scope", &mut form.scope).options(scopes).width(width));
            }
            if let Some(path) = &path {
                ui.add_space(Space::SM);
                ui.label(Type::Caption.rich(path).color(theme.muted));
            }
            if form.nudge && form.name.trim().is_empty() {
                ui.add_space(Space::SM);
                ui.label(Type::Caption.rich(NAME_NUDGE).color(theme.warning));
            }
            if let Some(error) = &form.error {
                ui.add_space(Space::SM);
                ui.label(Type::Caption.rich(error).color(theme.error));
            }
        });
        let close = match outcome {
            Outcome::Open => false,
            Outcome::Cancel => true,
            Outcome::Alternate => {
                if let Some(opened) = &form.opened {
                    cx.host.open_file(&opened.path.display().to_string());
                }
                false
            }
            Outcome::Confirm if form.name.trim().is_empty() => {
                form.nudge = true;
                form.focus = true;
                false
            }
            Outcome::Confirm => finish(form.save(false), form, &self.shared, cx),
        };
        if close {
            *open = false;
        }
    }
}

/// Acts on a save: toast and close, ask, or show the error. Whether to close.
fn finish(saved: Result<Saved, String>, form: &mut Form, shared: &Shared, cx: &mut PluginContext) -> bool {
    match saved {
        Ok(Saved::Taken(path)) => {
            form.asking = Some(path);
            false
        }
        Ok(Saved::Done(_, crews)) => {
            shared.borrow_mut().catalog_rev += 1;
            let name = form.name.trim();
            let text = match crews.len() {
                0 => format!("Saved {name}"),
                count => format!("Saved {name}; renamed it in {count} crew{}", if count == 1 { "" } else { "s" }),
            };
            cx.host.toast_kind(&text, ToastKind::Success);
            true
        }
        Err(error) => {
            form.error = Some(error);
            false
        }
    }
}

#[cfg(test)]
#[path = "agent_edit_tests.rs"]
mod tests;
