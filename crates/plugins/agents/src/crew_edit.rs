//! New Crew… / Edit Crew…: the form over one crew file. Members are picked
//! from what Boo finds: agent files, the agent CLIs on PATH and the agents
//! running in this project. A CLI or a running agent becomes a new agent
//! file on Save, so every member has one (the lead reads them).

use std::path::{Path, PathBuf};

use boo_core::agents::board::Board;
use boo_core::agents::catalog::{
    agent_dir, check_name, crew_dir, project_root, read_crew, shared_with, AgentDef, Catalog, CrewDef, Opened, Scope,
    Shadow,
};
use boo_core::agents::AgentKind;
use boo_plugin::egui;
use boo_plugin::style::{Button, ButtonSize, Icon, Select, Space, Switch, Type};
use boo_plugin::ui::{field_label, text_area, text_field, Dialog, Outcome};
use boo_plugin::{NativeFrame, NativeWindow, PluginContext, ToastKind, Window};

use crate::agent_edit;
use crate::scan::installed_in;
use crate::state::Shared;

pub const NEW_TITLE: &str = "New Crew";
pub const EDIT_TITLE: &str = "Edit Crew";
const WIDTH: f32 = 480.0;
const OPEN_HEIGHT: f32 = 720.0;
/// The form scrolls past this height.
const BODY_HEIGHT: f32 = 520.0;
const RULES_ROWS: usize = 4;
const MAX_CHOICES: u32 = 8;

/// The crew the crew editor opens next.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    New,
    File(PathBuf),
    /// New Crew filled from this crew file; nothing is written until Save.
    Copy(PathBuf),
    /// Asks whether to delete this crew file, then closes.
    Delete(PathBuf),
}

/// A member Save creates an agent file for.
#[derive(Clone, Debug, PartialEq)]
struct NewMember {
    name: String,
    description: String,
    /// None: the lead's harness.
    harness: Option<AgentKind>,
}

/// What the dialog holds while open.
#[derive(Default)]
struct Form {
    root: Option<PathBuf>,
    boo_dir: Option<PathBuf>,
    /// The crew file being edited; None for a new one.
    opened: Option<Opened>,
    scope: Option<Scope>,
    name: String,
    description: String,
    lead: Option<String>,
    /// The picked members that have (or had) an agent file.
    members: Vec<String>,
    /// The picked members Save creates agent files for.
    added: Vec<NewMember>,
    max_members: Option<u32>,
    rules: String,
    /// The agent files Boo sees, the winning one per name.
    agents: Vec<AgentDef>,
    shadowed: Vec<Shadow>,
    installed: Vec<AgentKind>,
    /// Agents running in this project: a name for them and their harness.
    running: Vec<(String, AgentKind)>,
    /// `Shared.catalog_rev` when the agent files were read.
    rev: u64,
    asking_delete: bool,
    /// Opened only to delete: the window closes after the question.
    only_delete: bool,
    error: Option<String>,
    focus: bool,
}

impl Form {
    fn load(
        target: &Target,
        root: Option<PathBuf>,
        boo_dir: Option<PathBuf>,
        installed: Vec<AgentKind>,
        running: Vec<(String, AgentKind)>,
    ) -> Form {
        let mut form = Form {
            scope: Some(if root.is_some() { Scope::Project } else { Scope::Global }),
            root,
            boo_dir,
            installed,
            running,
            focus: true,
            ..Form::default()
        };
        form.read_agents();
        let path = match target {
            Target::New => return form,
            Target::File(path) | Target::Copy(path) | Target::Delete(path) => path,
        };
        form.only_delete = matches!(target, Target::Delete(_));
        form.asking_delete = form.only_delete;
        let global = form.boo_dir.as_ref().is_some_and(|boo| path.starts_with(boo));
        match read_crew(path, if global { Scope::Global } else { Scope::Project }) {
            Ok((crew, opened)) => {
                form.description = crew.description;
                form.lead = Some(crew.lead);
                form.members = crew.members;
                form.max_members = crew.max_members;
                form.rules = crew.body;
                if matches!(target, Target::Copy(_)) {
                    form.name = format!("{}-copy", crew.name);
                    if form.root.is_some() {
                        form.scope = Some(crew.scope);
                    }
                } else {
                    form.name = crew.name;
                    form.scope = Some(crew.scope);
                    form.opened = Some(opened);
                }
            }
            Err(error) => form.error = Some(error),
        }
        form
    }

    /// Reads the agent files again (after an agent editor saved), keeping
    /// what the form holds.
    fn read_agents(&mut self) {
        let catalog = Catalog::load(self.root.as_deref().unwrap_or(Path::new("")), self.boo_dir.as_deref());
        self.agents = catalog.agents;
        self.shadowed = catalog.shadowed.into_iter().filter(|shadow| shadow.kind == "agent").collect();
        // A new member whose file now exists is an agent file member.
        let agents = &self.agents;
        let (exist, added): (Vec<NewMember>, Vec<NewMember>) =
            std::mem::take(&mut self.added).into_iter().partition(|new| agents.iter().any(|a| a.name == new.name));
        self.added = added;
        for new in exist {
            if !self.members.contains(&new.name) {
                self.members.push(new.name);
            }
        }
    }

    fn title(&self) -> &'static str {
        if self.opened.is_some() {
            EDIT_TITLE
        } else {
            NEW_TITLE
        }
    }

    fn path(&self) -> Option<PathBuf> {
        if let Some(opened) = &self.opened {
            return Some(opened.path.clone());
        }
        let dir = crew_dir(self.scope?, self.root.as_deref().unwrap_or(Path::new("")), self.boo_dir.as_deref())?;
        Some(dir.join(format!("{}.md", self.name.trim())))
    }

    /// Every name in use: agent files and new members.
    fn taken(&self, name: &str) -> bool {
        self.agents.iter().any(|agent| agent.name == name) || self.added.iter().any(|new| new.name == name)
    }

    /// `base`, else `base-2`, `base-3`, ... whichever is free.
    fn free_name(&self, base: &str) -> String {
        let base = if base.is_empty() { "agent" } else { base };
        (1..)
            .map(|n| if n == 1 { base.to_string() } else { format!("{base}-{n}") })
            .find(|name| !self.taken(name))
            .unwrap_or_default()
    }

    /// Adds a new member running on `harness`, named after `base`.
    fn add(&mut self, base: &str, harness: Option<AgentKind>) {
        let name = self.free_name(base);
        self.added.push(NewMember { name, description: String::new(), harness });
    }

    /// Picks or drops the agent file member `name`.
    fn toggle(&mut self, name: &str, on: bool) {
        self.members.retain(|member| member != name);
        if on {
            self.members.push(name.to_string());
        }
    }

    /// The lead choices: agent files and new members.
    fn lead_options(&self) -> Vec<(Option<String>, String)> {
        let mut options: Vec<(Option<String>, String)> =
            self.agents.iter().map(|agent| (Some(agent.name.clone()), agent.name.clone())).collect();
        options.extend(self.added.iter().map(|new| (Some(new.name.clone()), format!("{} (new)", new.name))));
        if let Some(lead) =
            self.lead.as_ref().filter(|lead| !options.iter().any(|(value, _)| value.as_ref() == Some(*lead)))
        {
            options.push((Some(lead.clone()), format!("{lead} (no file)")));
        }
        options
    }

    /// The crew the form holds.
    fn crew(&self) -> Option<CrewDef> {
        let lead = self.lead.clone()?;
        let mut members: Vec<String> = self.members.iter().filter(|member| **member != lead).cloned().collect();
        members.extend(self.added.iter().map(|new| new.name.trim().to_string()).filter(|name| *name != lead));
        Some(CrewDef {
            name: self.name.trim().to_string(),
            description: self.description.trim().to_string(),
            lead,
            members,
            max_members: self.max_members,
            body: self.rules.trim().to_string(),
            path: self.path()?,
            scope: self.scope?,
        })
    }

    /// What the crew lacks or risks, one line each.
    fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let Some(crew) = self.crew() else { return problems };
        for name in crew.roster() {
            let new = self.added.iter().any(|new| new.name == *name);
            match self.agents.iter().find(|agent| agent.name == *name) {
                None if !new => problems.push(format!("{name} has no agent file.")),
                Some(agent) if crew.scope == Scope::Global && agent.scope == Scope::Project => {
                    problems.push(format!("{name} is a file of this project: other projects lack it."))
                }
                _ => {}
            }
            if let Some(shadow) = self.shadowed.iter().find(|shadow| shadow.name == *name) {
                problems.push(format!("{name}: {} hides {}.", file_name(&shadow.by), file_name(&shadow.hidden)));
            }
        }
        problems
    }

    /// Writes the new members' agent files, then the crew file.
    fn save(&self) -> Result<PathBuf, String> {
        if self.name.trim().is_empty() {
            return Err("Name the crew.".into());
        }
        let crew = self.crew().ok_or("Pick a lead.")?;
        let scope = crew.scope;
        let dir = agent_dir(scope, self.root.as_deref().unwrap_or(Path::new("")), self.boo_dir.as_deref())
            .ok_or("No folder for the agent files.")?;
        for (index, new) in self.added.iter().enumerate() {
            let name = new.name.trim();
            check_name(name)?;
            if self.agents.iter().any(|agent| agent.name == name)
                || self.added[..index].iter().any(|other| other.name.trim() == name)
            {
                return Err(format!("An agent named {name} exists already: pick it from the list."));
            }
        }
        for new in &self.added {
            let name = new.name.trim().to_string();
            let agent = AgentDef {
                path: dir.join(format!("{name}.md")),
                name,
                description: new.description.trim().to_string(),
                agent: new.harness.map(|kind| kind.ipc_name().to_string()),
                model: None,
                writes: Vec::new(),
                body: String::new(),
                scope,
            };
            agent.save(None)?;
        }
        crew.save(self.opened.as_ref())
    }

    /// The agent file of `name`, for its Edit button.
    fn agent_path(&self, name: &str) -> Option<&Path> {
        self.agents.iter().find(|agent| agent.name == name).map(|agent| agent.path.as_path())
    }
}

fn file_name(path: &Path) -> String {
    let dir = path.parent().and_then(Path::parent).and_then(Path::file_name);
    match dir {
        Some(dir) => format!("{}/{}", dir.to_string_lossy(), path.file_name().unwrap_or_default().to_string_lossy()),
        None => path.display().to_string(),
    }
}

/// Where an agent file comes from, as a short badge.
fn source(agent: &AgentDef) -> &'static str {
    match (agent.scope, shared_with(&agent.path)) {
        (Scope::Global, _) => "global",
        (_, Some("Claude Code")) => ".claude",
        (_, Some(_)) => ".opencode",
        _ => ".boo",
    }
}

/// `text` as an agent name: lowercase words joined by `-`.
fn slug(text: &str) -> String {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let mut slug = words.join("-");
    slug.truncate(40);
    slug.trim_end_matches('-').to_string()
}

/// The agents running in `root`: a name for each and its harness.
fn running_in(shared: &Shared, root: Option<&Path>) -> Vec<(String, AgentKind)> {
    let Some(root) = root else { return Vec::new() };
    let agents = shared.borrow();
    let Ok(inbox) = &agents.inbox else { return Vec::new() };
    inbox
        .items
        .iter()
        .filter(|item| item.cwd.as_deref().is_some_and(|cwd| Path::new(cwd).starts_with(root)))
        .filter_map(|item| {
            let kind = AgentKind::from_ipc_name(&item.agent)?;
            let name = item.task.as_deref().map(slug).filter(|name| !name.is_empty());
            Some((name.unwrap_or_else(|| kind.ipc_name().to_string()), kind))
        })
        .collect()
}

pub struct CrewEditWindow {
    shared: Shared,
    form: Form,
}

impl CrewEditWindow {
    pub fn new(shared: Shared) -> Self {
        CrewEditWindow { shared, form: Form::default() }
    }

    fn load(&mut self, cx: &PluginContext, target: &Target) {
        let terminal = cx.terminal;
        let folder =
            if terminal.local_cwd.is_empty() { terminal.workspace_folder.clone() } else { terminal.local_cwd.clone() };
        let root = (!folder.is_empty()).then(|| PathBuf::from(project_root(&folder)));
        let boo_dir = boo_core::path::boo_dir(&|key| std::env::var(key).ok());
        let installed = std::env::var_os("PATH").map(|path| installed_in(&path)).unwrap_or_default();
        let running = running_in(&self.shared, root.as_deref());
        self.form = Form::load(target, root, boo_dir, installed, running);
        self.form.rev = self.shared.borrow().catalog_rev;
    }
}

/// What the member section asks for.
enum Ask {
    EditAgent(PathBuf),
    NewAgent,
}

impl Window for CrewEditWindow {
    fn id(&self) -> &'static str {
        crate::CREW_EDIT_WINDOW
    }

    fn title(&self) -> &'static str {
        NEW_TITLE
    }

    fn command_title(&self) -> Option<&'static str> {
        Some("Agents: New Crew\u{2026}")
    }

    fn opened(&mut self, cx: &mut PluginContext) {
        let target = self.shared.borrow_mut().crew_edit.take().unwrap_or(Target::New);
        self.load(cx, &target);
    }

    fn native(&self) -> Option<NativeWindow> {
        let width = Dialog::new("agents.crew_edit", NEW_TITLE).width(WIDTH).window_width();
        Some(NativeWindow { size: [width, OPEN_HEIGHT], min_size: [width, 240.0], resizable: false })
    }

    fn show_native(&mut self, ui: &mut egui::Ui, frame: NativeFrame, open: &mut bool, cx: &mut PluginContext) {
        let (target, rev) = {
            let mut shared = self.shared.borrow_mut();
            (shared.crew_edit.take(), shared.catalog_rev)
        };
        if let Some(target) = target {
            self.load(cx, &target);
        } else if rev != self.form.rev {
            // An agent editor saved: show its file.
            self.form.rev = rev;
            self.form.read_agents();
        }
        let top = frame.title_bar;
        let form = &mut self.form;

        if form.asking_delete {
            let name = form.name.trim().to_string();
            let message = format!("Deletes the crew file of {name}. Its agent files stay: other crews may use them.");
            match Dialog::alert("agents.crew_edit.delete", "Delete Crew?")
                .icon(Icon::TriangleAlert)
                .message(&message)
                .width(WIDTH)
                .primary("Delete")
                .destructive(true)
                .ask_in(ui, top)
            {
                Outcome::Open => {}
                Outcome::Confirm => {
                    form.asking_delete = false;
                    let path = form.opened.as_ref().map(|opened| opened.path.display().to_string()).unwrap_or_default();
                    match boo_plugin::process::trash(&path) {
                        Ok(()) => {
                            self.shared.borrow_mut().catalog_rev += 1;
                            cx.host.toast_kind(&format!("Deleted {name}"), ToastKind::Success);
                            *open = false;
                        }
                        Err(error) => form.error = Some(error),
                    }
                }
                _ => {
                    form.asking_delete = false;
                    if form.only_delete {
                        *open = false;
                    }
                }
            }
            return;
        }

        let home = crate::fetch::home();
        let path = form.path().map(|path| match form.root.as_deref().and_then(|root| path.strip_prefix(root).ok()) {
            Some(rel) => rel.display().to_string(),
            None => boo_core::agents::handoff::abbreviating_with_tilde(&path.display().to_string(), home.as_deref()),
        });
        let mut ask = None;
        let editing = form.opened.is_some();
        let outcome = Dialog::new("agents.crew_edit", form.title())
            .icon(Icon::Users)
            .width(WIDTH)
            .message("A lead that plans a goal and hands the work to its members.")
            .primary("Save")
            .alternate("Save & Start\u{2026}")
            .show_in(ui, top, |ui, theme| {
                egui::ScrollArea::vertical().id_salt("agents.crew_edit.body").max_height(BODY_HEIGHT).show(ui, |ui| {
                    let width = ui.available_width();
                    field_label(ui, theme, "Name");
                    let name = text_field(ui, &mut form.name, "e.g. app");
                    if form.focus {
                        name.request_focus();
                        form.focus = false;
                    }
                    ui.add_space(Space::LG);
                    field_label(ui, theme, "Description");
                    text_field(ui, &mut form.description, "What this crew is for");
                    ui.add_space(Space::LG);
                    field_label(ui, theme, "Lead");
                    let options = form.lead_options();
                    ui.add(Select::new("agents.crew_edit.lead", &mut form.lead).options(options).width(width));
                    ui.add_space(Space::LG);
                    field_label(ui, theme, "Members");
                    members(ui, theme, form, &mut ask);
                    ui.add_space(Space::LG);
                    field_label(ui, theme, "At once");
                    let default = format!("Default ({})", Board::DEFAULT_MAX_MEMBERS);
                    let choices = std::iter::once((None, default))
                        .chain((1..=MAX_CHOICES).map(|n| (Some(n), format!("{n} members"))));
                    ui.add(Select::new("agents.crew_edit.max", &mut form.max_members).options(choices).width(width));
                    ui.add_space(Space::LG);
                    field_label(ui, theme, "House rules (optional)");
                    text_area(ui, &mut form.rules, "What the lead should know about this project", RULES_ROWS);
                    if !editing && form.root.is_some() {
                        ui.add_space(Space::LG);
                        field_label(ui, theme, "Where");
                        let scopes =
                            [(Some(Scope::Project), "This project"), (Some(Scope::Global), "Every project (~/.boo)")];
                        ui.add(Select::new("agents.crew_edit.scope", &mut form.scope).options(scopes).width(width));
                    }
                    if let Some(path) = &path {
                        ui.add_space(Space::SM);
                        ui.label(Type::Caption.rich(path).color(theme.muted));
                    }
                    for problem in form.problems() {
                        ui.add_space(Space::SM);
                        ui.label(Type::Caption.rich(problem).color(theme.warning));
                    }
                    if let Some(error) = &form.error {
                        ui.add_space(Space::SM);
                        ui.label(Type::Caption.rich(error).color(theme.error));
                    }
                    if let Some(opened) = &form.opened {
                        ui.add_space(Space::LG);
                        ui.horizontal(|ui| {
                            if ui.add(Button::secondary("Open File").size(ButtonSize::Sm)).clicked() {
                                cx.host.open_file(&opened.path.display().to_string());
                            }
                            let deletable = shared_with(&opened.path).is_none();
                            if ui
                                .add(Button::destructive("Delete\u{2026}").size(ButtonSize::Sm).enabled(deletable))
                                .clicked()
                            {
                                form.asking_delete = true;
                            }
                        });
                    }
                });
            });
        match ask {
            Some(Ask::EditAgent(path)) => {
                self.shared.borrow_mut().agent_edit = Some(agent_edit::Target::File(path));
                cx.host.open_window(crate::AGENT_EDIT_WINDOW);
            }
            Some(Ask::NewAgent) => {
                self.shared.borrow_mut().agent_edit = Some(agent_edit::Target::New);
                cx.host.open_window(crate::AGENT_EDIT_WINDOW);
            }
            None => {}
        }
        let start = match outcome {
            Outcome::Open => return,
            Outcome::Cancel => {
                *open = false;
                return;
            }
            Outcome::Alternate => true,
            Outcome::Confirm => false,
        };
        match form.save() {
            Ok(_) => {
                let name = form.name.trim().to_string();
                let mut shared = self.shared.borrow_mut();
                shared.catalog_rev += 1;
                if start {
                    shared.crew_focus = Some(name);
                    drop(shared);
                    cx.host.open_window(crate::NEW_TASK_WINDOW);
                } else {
                    drop(shared);
                    cx.host.toast_kind(&format!("Saved {name}"), ToastKind::Success);
                }
                *open = false;
            }
            Err(error) => form.error = Some(error),
        }
    }
}

/// The member list: agent files to pick, new members, and the buttons that
/// add one.
fn members(ui: &mut egui::Ui, theme: &boo_plugin::Theme, form: &mut Form, ask: &mut Option<Ask>) {
    let lead = form.lead.clone();
    let mut toggles = Vec::new();
    for agent in form.agents.iter().filter(|agent| Some(&agent.name) != lead.as_ref()) {
        ui.horizontal(|ui| {
            let mut on = form.members.contains(&agent.name);
            if ui.add(Switch::new(&mut on).label(&agent.name)).changed() {
                toggles.push((agent.name.clone(), on));
            }
            let harness = agent.agent.as_deref().unwrap_or("lead's agent");
            let detail = match &agent.model {
                Some(model) => format!("{harness} \u{b7} {model} \u{b7} {}", source(agent)),
                None => format!("{harness} \u{b7} {}", source(agent)),
            };
            ui.label(Type::Caption.rich(detail).color(theme.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(Button::plain("Edit").size(ButtonSize::Sm)).clicked() {
                    *ask = Some(Ask::EditAgent(agent.path.clone()));
                }
            });
        });
    }
    // Members named in the file without an agent file.
    let missing: Vec<String> = form
        .members
        .iter()
        .filter(|name| form.agent_path(name).is_none() && Some(*name) != lead.as_ref())
        .cloned()
        .collect();
    for name in missing {
        ui.horizontal(|ui| {
            let mut on = true;
            if ui.add(Switch::new(&mut on).label(&name)).changed() {
                toggles.push((name.clone(), on));
            }
            ui.label(Type::Caption.rich("no agent file").color(theme.warning));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(Button::plain("Create").size(ButtonSize::Sm)).clicked() {
                    toggles.push((name.clone(), false));
                    form.added.push(NewMember { name: name.clone(), description: String::new(), harness: None });
                }
            });
        });
    }
    for (name, on) in toggles {
        form.toggle(&name, on);
    }
    let mut remove = None;
    for (index, new) in form.added.iter_mut().enumerate() {
        ui.add_space(Space::SM);
        ui.horizontal(|ui| {
            let harness = new.harness.map_or("lead's agent", AgentKind::display_name);
            ui.label(Type::Caption.rich(format!("New \u{b7} {harness}")).color(theme.accent));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(Button::plain("Remove").size(ButtonSize::Sm)).clicked() {
                    remove = Some(index);
                }
            });
        });
        text_field(ui, &mut new.name, "name");
        text_field(ui, &mut new.description, "What it does, for the lead");
    }
    if let Some(index) = remove {
        form.added.remove(index);
    }
    ui.add_space(Space::SM);
    let mut add = None;
    ui.horizontal_wrapped(|ui| {
        for kind in &form.installed {
            if ui.add(Button::secondary(format!("+ {}", kind.display_name())).size(ButtonSize::Sm)).clicked() {
                add = Some((kind.ipc_name().to_string(), Some(*kind)));
            }
        }
        for (name, kind) in &form.running {
            let label = format!("+ {name} (running {})", kind.short_name());
            if ui.add(Button::secondary(label).size(ButtonSize::Sm)).clicked() {
                add = Some((name.clone(), Some(*kind)));
            }
        }
        if ui.add(Button::plain("New Agent\u{2026}").size(ButtonSize::Sm)).clicked() {
            *ask = Some(Ask::NewAgent);
        }
    });
    if let Some((base, kind)) = add {
        form.add(&base, kind);
    }
}

#[cfg(test)]
#[path = "crew_edit_tests.rs"]
mod tests;
