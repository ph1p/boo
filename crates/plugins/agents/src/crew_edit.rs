//! New Crew… / Edit Crew…: the form over one crew file. The team is picked
//! from what Boo finds: agent files, the agent CLIs on PATH and the agents
//! running in this project. The first one picked leads. A CLI or a running
//! agent becomes a new agent file on Save, so every member has one (the lead
//! reads them). The fields are drawn in `crew_edit_view.rs`.

use std::path::{Path, PathBuf};

use boo_core::agents::catalog::{
    agent_dir, check_name, crew_dir, owner, read_crew, AgentDef, Catalog, CrewDef, Opened, Scope, Shadow,
};
use boo_core::agents::AgentKind;
use boo_plugin::egui;
use boo_plugin::style::{Icon, Space, Type};
use boo_plugin::ui::{Dialog, Outcome};
use boo_plugin::{NativeFrame, NativeWindow, PluginContext, ToastKind, Window};

use crate::agent_edit::{place, scope_of, shown_path};
use crate::state::Shared;

#[path = "crew_edit_view.rs"]
mod view;

pub const NEW_TITLE: &str = "New Crew";
pub const EDIT_TITLE: &str = "Edit Crew";
const WIDTH: f32 = 480.0;
const OPEN_HEIGHT: f32 = 680.0;
/// The form scrolls past this height.
const BODY_HEIGHT: f32 = 480.0;
/// A tooltip cuts an agent's description after this many characters.
const HOVER_CHARS: usize = 240;

/// The crew the crew editor opens next.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    New,
    File(PathBuf),
    /// New Crew filled from this crew file; nothing is written until Save.
    Copy(PathBuf),
}

/// A member Save creates an agent file for.
#[derive(Clone, Debug, PartialEq)]
struct NewMember {
    name: String,
    description: String,
    /// None: the lead's harness.
    harness: Option<AgentKind>,
    /// It leads the crew.
    lead: bool,
}

/// Someone in the team.
#[derive(Clone, Debug, PartialEq)]
enum Member {
    /// One with an agent file, or one the crew file names that has none.
    Named(String),
    /// The index in `Form.added`.
    New(usize),
}

/// The tooltip of someone without an agent file.
const NEW_HINT: &str = "Save writes an agent file for it";

/// Someone who can join the team.
#[derive(Clone, Debug, PartialEq)]
struct Candidate {
    name: String,
    detail: String,
    /// The folder of an agent file in another tool's folder; empty: none to
    /// show.
    source: &'static str,
    hover: String,
    /// The harness, as [`crate::marks`] knows it; empty: not set.
    mark: String,
    /// The name and harness of the agent file Save writes for it; None:
    /// `name` has a file.
    new: Option<(String, AgentKind)>,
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
    /// The lead, unless one of `added` leads.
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
    asking_delete: bool,
    /// The whole list of who can join shows.
    show_all: bool,
    /// Narrows the whole list by name, description and folder.
    filter: String,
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
            Target::File(path) | Target::Copy(path) => path,
        };
        match read_crew(path, scope_of(path, form.boo_dir.as_deref())) {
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
            if new.lead {
                self.lead = Some(new.name);
                continue;
            }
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
        if self.name.trim().is_empty() {
            return None;
        }
        let dir = crew_dir(self.scope?, self.root.as_deref().unwrap_or(Path::new("")), self.boo_dir.as_deref())?;
        Some(dir.join(format!("{}.md", self.name.trim())))
    }

    /// Every name in use: agent files, the team and new members.
    fn taken(&self, name: &str) -> bool {
        self.agents.iter().any(|agent| agent.name == name)
            || self.lead.as_deref() == Some(name)
            || self.members.iter().any(|member| member == name)
            || self.added.iter().any(|new| new.name == name)
    }

    /// `base`, else `base-2`, `base-3`, ... whichever is free.
    fn free_name(&self, base: &str) -> String {
        let base = if base.is_empty() { "agent" } else { base };
        (1..)
            .map(|n| if n == 1 { base.to_string() } else { format!("{base}-{n}") })
            .find(|name| !self.taken(name))
            .unwrap_or_default()
    }

    /// Adds a new member running on `harness`, named after `base`. The first
    /// one in the team leads.
    fn add(&mut self, base: &str, harness: Option<AgentKind>) {
        let name = self.free_name(base);
        let lead = self.lead_name().is_none();
        self.added.push(NewMember { name, description: String::new(), harness, lead });
    }

    /// Picks or drops the agent file member `name`. The first one in the team
    /// leads.
    fn toggle(&mut self, name: &str, on: bool) {
        self.members.retain(|member| member != name);
        if !on {
            return;
        }
        match self.lead_name() {
            None => self.lead = Some(name.to_string()),
            Some(lead) if lead != name => self.members.push(name.to_string()),
            Some(_) => {}
        }
    }

    fn lead_name(&self) -> Option<String> {
        match self.added.iter().find(|new| new.lead) {
            Some(new) => Some(new.name.trim().to_string()),
            None => self.lead.clone(),
        }
    }

    /// Everyone picked: the lead, then the members.
    fn team(&self) -> Vec<Member> {
        let new = |lead: bool| {
            let picked = self.added.iter().enumerate().filter(move |(_, new)| new.lead == lead);
            picked.map(|(index, _)| Member::New(index))
        };
        let lead = self.lead.iter().cloned().map(Member::Named);
        let members = self.members.iter().filter(|name| Some(*name) != self.lead.as_ref());
        lead.chain(new(true)).chain(members.cloned().map(Member::Named)).chain(new(false)).collect()
    }

    fn leads(&self, member: &Member) -> bool {
        match member {
            Member::Named(name) => self.lead.as_ref() == Some(name),
            Member::New(index) => self.added[*index].lead,
        }
    }

    /// Makes `member` the lead; the lead so far becomes a member.
    fn make_lead(&mut self, member: &Member) {
        for new in &mut self.added {
            new.lead = false;
        }
        if let Some(old) = self.lead.take() {
            if !self.members.contains(&old) {
                self.members.insert(0, old);
            }
        }
        match member {
            Member::Named(name) => {
                self.members.retain(|other| other != name);
                self.lead = Some(name.clone());
            }
            Member::New(index) => self.added[*index].lead = true,
        }
    }

    /// Drops `member` from the team. The next one leads when it was the lead.
    fn remove(&mut self, member: &Member) {
        let led = self.leads(member);
        match member {
            Member::Named(name) => {
                self.members.retain(|other| other != name);
                if led {
                    self.lead = None;
                }
            }
            Member::New(index) => {
                self.added.remove(*index);
            }
        }
        if led {
            if let Some(next) = self.team().first().cloned() {
                self.make_lead(&next);
            }
        }
    }

    /// Turns a member without an agent file into one Save writes a file for.
    fn create(&mut self, name: &str) {
        let lead = self.lead.as_deref() == Some(name);
        self.members.retain(|member| member != name);
        if lead {
            self.lead = None;
        }
        self.added.push(NewMember { name: name.to_string(), description: String::new(), harness: None, lead });
    }

    fn agent(&self, name: &str) -> Option<&AgentDef> {
        self.agents.iter().find(|agent| agent.name == name)
    }

    /// Who can still join: agent files, then the agents running here, then a
    /// new agent per installed CLI.
    fn candidates(&self) -> Vec<Candidate> {
        let team = self.team();
        let files = self.agents.iter().filter(|agent| !team.contains(&Member::Named(agent.name.clone())));
        let mut found: Vec<Candidate> = files
            .map(|agent| Candidate {
                name: agent.name.clone(),
                detail: about(agent),
                source: if owner(&agent.path).is_some() { source(agent) } else { "" },
                hover: format!("{}\n{}", brief(&about(agent)), self.shown(&agent.path)),
                mark: agent.harness().unwrap_or_default().to_string(),
                new: None,
            })
            .collect();
        for (name, kind) in &self.running {
            // Not one already picked, nor a second one on the same task.
            if !self.taken(name) && !found.iter().any(|other| other.name == *name) {
                found.push(Candidate {
                    name: name.clone(),
                    detail: format!("Running here \u{b7} {}", kind.display_name()),
                    source: "",
                    hover: NEW_HINT.to_string(),
                    mark: kind.ipc_name().to_string(),
                    new: Some((name.clone(), *kind)),
                });
            }
        }
        found.extend(self.installed.iter().map(|kind| Candidate {
            name: kind.display_name().to_string(),
            detail: "New agent".to_string(),
            source: "",
            hover: NEW_HINT.to_string(),
            mark: kind.ipc_name().to_string(),
            new: Some((kind.ipc_name().to_string(), *kind)),
        }));
        found
    }

    /// The candidates the filter leaves: every word of it in the name, the
    /// description or the folder.
    fn filtered(&self) -> Vec<Candidate> {
        let filter = self.filter.to_lowercase();
        let mut found = self.candidates();
        found.retain(|one| {
            let text = format!("{} {} {}", one.name, one.detail, one.source).to_lowercase();
            filter.split_whitespace().all(|word| text.contains(word))
        });
        found
    }

    /// `path` relative to the project, else with `~`.
    fn shown(&self, path: &Path) -> String {
        let home = self.boo_dir.as_deref().and_then(Path::parent).map(|home| home.display().to_string());
        shown_path(path, self.root.as_deref(), home.as_deref())
    }

    /// Takes `candidate` into the team.
    fn join(&mut self, candidate: &Candidate) {
        match &candidate.new {
            None => self.toggle(&candidate.name, true),
            Some((base, kind)) => self.add(base, Some(*kind)),
        }
    }

    /// The crew the form holds.
    fn crew(&self) -> Option<CrewDef> {
        let lead = self.lead_name()?;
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

    /// What is wrong with the agent file of the member `name`.
    fn problem(&self, name: &str) -> Option<String> {
        let Some(agent) = self.agent(name) else { return Some("No agent file".into()) };
        if self.scope == Some(Scope::Global) && agent.scope == Scope::Project {
            return Some("A file of this project: other projects lack it".into());
        }
        let shadow = self.shadowed.iter().find(|shadow| shadow.name == name)?;
        Some(format!("{} hides {}", self.shown(&shadow.by), self.shown(&shadow.hidden)))
    }

    /// Writes the new members' agent files, then the crew file.
    fn save(&mut self) -> Result<PathBuf, String> {
        if self.name.trim().is_empty() {
            return Err("Name the crew.".into());
        }
        let crew = self.crew().ok_or("Add an agent to lead the crew.")?;
        let scope = crew.scope;
        let dir = agent_dir(scope, self.root.as_deref().unwrap_or(Path::new("")), self.boo_dir.as_deref())
            .ok_or("No folder for the agent files.")?;
        for (index, new) in self.added.iter().enumerate() {
            let name = new.name.trim();
            check_name(name)?;
            if self.agents.iter().any(|agent| agent.name == name)
                || self.lead.as_deref() == Some(name)
                || self.members.iter().any(|member| member == name)
                || self.added[..index].iter().any(|other| other.name.trim() == name)
            {
                return Err(format!("An agent named {name} exists already: pick it from the list."));
            }
        }
        let written = self.added.iter().try_for_each(|new| {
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
            agent.save(None).map(drop)
        });
        // Also when the rest fails: the files written so far are agent files
        // now, and a second Save must not trip over them.
        self.read_agents();
        written?;
        crew.save(self.opened.as_ref())
    }
}

/// What an agent file says about its agent, on one line.
fn about(agent: &AgentDef) -> String {
    if !agent.description.is_empty() {
        return agent.description.clone();
    }
    let harness = agent.harness().unwrap_or("The lead's agent");
    let model = agent.run_model().map(|model| format!(" \u{b7} {model}")).unwrap_or_default();
    format!("{harness}{model} \u{b7} {}", source(agent))
}

/// `text` for a tooltip: some agent files describe themselves over pages.
fn brief(text: &str) -> String {
    match text.char_indices().nth(HOVER_CHARS) {
        Some((end, _)) => format!("{}\u{2026}", text[..end].trim_end()),
        None => text.to_string(),
    }
}

/// The folder an agent file comes from, as a short badge.
fn source(agent: &AgentDef) -> &'static str {
    match (agent.scope, owner(&agent.path)) {
        (Scope::Global, Some(AgentKind::ClaudeCode)) => "~/.claude",
        (Scope::Global, Some(AgentKind::OpenCode)) => "~/.config/opencode",
        (Scope::Global, Some(_)) => "~/.copilot",
        (Scope::Global, None) => "global",
        (_, Some(AgentKind::ClaudeCode)) => ".claude",
        (_, Some(AgentKind::OpenCode)) => ".opencode",
        (_, Some(_)) => ".github",
        (_, None) => ".boo",
    }
}

/// The longest name [`slug`] makes.
const SLUG_MAX: usize = 32;

/// `text` as an agent name: lowercase words joined by `-`, cut between words.
fn slug(text: &str) -> String {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let mut slug = String::new();
    for word in words {
        if !slug.is_empty() && slug.len() + 1 + word.len() > SLUG_MAX {
            break;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(word);
    }
    slug.truncate(SLUG_MAX);
    slug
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
    /// `Shared.catalog_rev` when the agent files were read.
    rev: u64,
}

impl CrewEditWindow {
    pub fn new(shared: Shared) -> Self {
        CrewEditWindow { shared, form: Form::default(), rev: 0 }
    }

    fn load(&mut self, cx: &PluginContext, target: &Target) {
        let (root, boo_dir, installed) = place(cx);
        let running = running_in(&self.shared, root.as_deref());
        self.form = Form::load(target, root, boo_dir, installed, running);
        self.rev = self.shared.borrow().catalog_rev;
    }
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
        } else if rev != self.rev {
            // An agent editor saved: show its file.
            self.rev = rev;
            self.form.read_agents();
        }
        let top = frame.title_bar;
        if self.form.asking_delete {
            self.ask_delete(ui, top, open, cx);
            return;
        }
        let form = &mut self.form;
        let home = crate::fetch::home();
        let path = form.path().map(|path| shown_path(&path, form.root.as_deref(), home.as_deref()));
        let mut ask = None;
        let outcome = Dialog::new("agents.crew_edit", form.title())
            .icon(Icon::Users)
            .width(WIDTH)
            .message("A lead that plans a goal and hands the work to its members.")
            .primary("Save")
            .alternate("Save & Start\u{2026}")
            .show_in(ui, top, |ui, theme| {
                egui::ScrollArea::vertical()
                    .id_salt("agents.crew_edit.body")
                    .max_height(BODY_HEIGHT)
                    .show(ui, |ui| view::body(ui, theme, form, path.as_deref(), cx, &mut ask));
                // Under the scrolled fields, so it is never out of sight.
                if let Some(error) = &form.error {
                    ui.add_space(Space::LG);
                    ui.label(Type::Body.rich(error).color(theme.error));
                }
            });
        if let Some(target) = ask {
            self.shared.borrow_mut().agent_edit = Some(target);
            cx.host.open_window(crate::AGENT_EDIT_WINDOW);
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
            Err(error) => {
                form.focus = form.name.trim().is_empty();
                form.error = Some(error);
            }
        }
    }
}

impl CrewEditWindow {
    /// The Delete Crew? alert; on yes the plugin trashes the file.
    fn ask_delete(&mut self, ui: &mut egui::Ui, top: f32, open: &mut bool, cx: &mut PluginContext) {
        let form = &mut self.form;
        let message =
            format!("Deletes the crew file of {}. Its agent files stay: other crews may use them.", form.name.trim());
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
                if let Some(opened) = &form.opened {
                    self.shared.borrow_mut().crew_delete = Some(opened.path.clone());
                    cx.host.run_command(crate::DELETE_CREW);
                    *open = false;
                }
            }
            _ => form.asking_delete = false,
        }
    }
}

#[cfg(test)]
#[path = "crew_edit_tests.rs"]
mod tests;
