//! The Agents sidebar tab, the one agents panel under the robot icon: every
//! agent in every window with its state and project (or an empty state that
//! starts one), then sections that fold: the crews of the terminal's project
//! and your global ones (a click starts one), the linked worktrees of the
//! project and the config files agents read there (folded at first). New
//! agents start from the header's New Task button.
//!
//! The crew comes from the shared state the other windows use. Crews, config
//! and worktrees come from a background [`scan`](crate::scan::scan), keyed
//! by the terminal's folder, so drawing never touches the disk or git.

use std::collections::HashMap;
use std::time::Duration;

use boo_core::agents::AgentKind;
use boo_plugin::egui::{self, Ui};
use boo_plugin::poll::{waker, Poller};
use boo_plugin::style::{Button, ButtonSize, Icon, IconSize, Radius, Size, Space, Type};
use boo_plugin::{ui, PluginContext, Theme};

use crate::crew_edit::Target;
use crate::model::{by_workspace, crew_summary, AgentRow, AgentState, CrewBoard, CrewRow};
use crate::scan::{scan, tilde, Scan};
use crate::state::{Need, Shared};
use crate::widgets::{agent_row, empty_state, mark_stack, person_row, row_fill, tone_color, Person, RowFills};
use crate::{show_review, show_timeline, NEW_TASK_WINDOW};

/// How often the folder is scanned again while the panel shows.
const SCAN_EVERY: Duration = Duration::from_secs(10);

/// What a row asked for this frame; carried out after drawing.
enum Intent {
    Jump(String),
    Timeline(String),
    Review(String),
    /// Approve (true) or deny a permission prompt, as of `updated_at`.
    Answer(String, bool, f64),
    NewTask,
    /// New Task with this crew picked.
    StartCrew(String),
    OpenWorktree(String),
    OpenFile(String),
    /// The agent editor on this file.
    EditAgent(String),
    /// The crew editor on this target.
    EditCrew(Target),
    /// Asks whether to trash this crew file.
    DeleteCrew(String),
    Reveal(String),
    Copy(String),
}

/// The panel's state: the scan of the terminal's folder.
pub struct Sidebar {
    shared: Shared,
    scan: Poller<Scan>,
    /// `Shared.catalog_rev` the scan last saw.
    rev: u64,
}

impl Sidebar {
    pub fn new(shared: Shared) -> Self {
        Sidebar { shared, scan: Poller::new(SCAN_EVERY), rev: 0 }
    }

    /// The headline with the crew count, and its actions: a new task and the
    /// Agents window.
    pub fn header(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        let mut intent = None;
        let rows = self.shared.borrow().rows();
        let summary = crew_summary(&rows);
        ui::Header::new("Agents").context(&summary, Some("Agents in every window")).show(ui, cx.theme, |actions| {
            if actions.button(Icon::Plus, "New agent task\u{2026}").clicked() {
                intent = Some(Intent::NewTask);
            }
        });
        if let Some(intent) = intent {
            self.run(intent, cx);
        }
    }

    pub fn body(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        self.draw(ui, cx, None);
    }

    /// Draws `part` alone, for its island: its rows without the fold.
    pub fn island(&mut self, part: Part, ui: &mut Ui, cx: &mut PluginContext) {
        self.draw(ui, cx, Some(part));
    }

    /// The panel, or only the part `only`.
    fn draw(&mut self, ui: &mut Ui, cx: &mut PluginContext, only: Option<Part>) {
        let theme = cx.theme;
        let home = crate::fetch::home();
        self.shared.borrow_mut().refresh(cx.host, Need { inbox: true, events: false, layout: true });
        let shows = |part: Part| only.is_none_or(|only| only == part);
        let mut intent = None;

        if shows(Part::Crew) {
            let (rows, workspaces) = {
                let shared = self.shared.borrow();
                let workspaces: HashMap<String, String> =
                    shared.tabs.iter().map(|tab| (tab.tab_id.clone(), tab.workspace_id.clone())).collect();
                (shared.rows(), workspaces)
            };
            if rows.is_empty() {
                if empty_state(ui, theme, "No agents running", "Start a task and its agent shows here.", only.is_none())
                {
                    intent = Some(Intent::NewTask);
                }
            } else {
                ui.add_space(Space::XS);
                // The focused tab's id, rendered once rather than per row.
                let focused = cx.terminal.tab.map(|tab| tab.to_string());
                // Grouped under their workspace's name, helpers under the
                // agent that started them.
                for (index, (name, group)) in by_workspace(&rows).into_iter().enumerate() {
                    if index > 0 {
                        ui.add_space(Space::XS);
                    }
                    workspace_heading(ui, theme, name.unwrap_or("Other"));
                    ui::rows(ui, |ui| {
                        let mut fills = RowFills::new(ui);
                        for row in group {
                            let workspace = workspaces.get(&row.item.tab_id).map(String::as_str);
                            if let Some(picked) = crew_row(ui, cx, &mut fills, row, workspace, focused.as_deref()) {
                                intent = Some(picked);
                            }
                        }
                        fills.paint(ui);
                    });
                }
            }
        }

        if shows(Part::Board) {
            let boards = self.shared.borrow().inbox().map(|inbox| inbox.boards.clone()).unwrap_or_default();
            if only.is_some() && boards.is_empty() {
                ui::EmptyState::new(Icon::LayoutGrid, "No crew board yet")
                    .body("Plan work for helpers with boo card add <title>.")
                    .show(ui, theme);
            }
            if !boards.is_empty() && only.is_none() {
                ui.add_space(Space::SM);
            }
            for board in &boards {
                if let Some(picked) = board_rows(ui, theme, board, only.is_some()) {
                    intent = Some(picked);
                }
            }
        }

        if !matches!(only, Some(Part::Crew | Part::Board)) {
            let cwd = cx.terminal.local_cwd.clone();
            let wake = waker(ui.ctx());
            let scan_home = home.clone();
            // A crew or agent file was saved: scan again now.
            let rev = self.shared.borrow().catalog_rev;
            if rev != self.rev {
                self.rev = rev;
                self.scan.refresh();
            }
            self.scan.poll(&cwd, Some(wake), move |cwd| scan(&cwd, scan_home.as_deref()));
            if only.is_none() {
                ui.add_space(Space::SM);
            }
            match self.scan.value() {
                None if self.scan.loading() => ui::loading(ui, theme, "Scanning\u{2026}"),
                None => {}
                Some(scan) => {
                    if shows(Part::Crews) {
                        let rows = &scan.crews;
                        let open =
                            only.is_some() || ui::collapsible(ui, theme, "agents.crews", "Crews", Some(rows.len()));
                        if open && !rows.is_empty() {
                            crew_file_rows(ui, cx, rows, &mut intent);
                        } else if open && no_crews_card(ui, theme, &scan.installed) {
                            intent = Some(Intent::EditCrew(Target::New));
                        }
                    }
                    if shows(Part::Worktrees) {
                        let count = Some(scan.worktrees.len());
                        let open = match only {
                            Some(_) => true,
                            None => {
                                !scan.worktrees.is_empty()
                                    && ui::collapsible(ui, theme, "agents.worktrees", "Worktrees", count)
                            }
                        };
                        if open && scan.worktrees.is_empty() {
                            if only.is_some() {
                                ui::EmptyState::new(Icon::GitBranch, "No linked worktrees")
                                    .body("Worktrees of this project show here.")
                                    .show(ui, theme);
                            } else {
                                ui::empty(ui, theme, "No linked worktrees in this project");
                            }
                        }
                        if open {
                            worktree_rows(ui, cx, scan, home.as_deref(), &mut intent);
                        }
                    }
                    if shows(Part::Config) {
                        let open = only.is_some()
                            || ui::collapsible_folded(ui, theme, "agents.config", "Config", Some(scan.config.len()));
                        if open && scan.config.is_empty() {
                            if only.is_some() {
                                ui::EmptyState::new(Icon::Settings, "No agent config")
                                    .body("Agent files and settings of this project show here.")
                                    .show(ui, theme);
                            } else {
                                ui::empty(ui, theme, "No agent config in this project");
                            }
                        }
                        if open {
                            config_rows(ui, cx, scan, home.as_deref(), &mut intent);
                        }
                    }
                }
            }
        }
        if only.is_none() {
            ui.add_space(Space::MD);
        }

        if let Some(intent) = intent {
            self.run(intent, cx);
        }
    }

    fn run(&mut self, intent: Intent, cx: &mut PluginContext) {
        match intent {
            Intent::Jump(tab) => {
                // Bound first: the borrow must end before the host call below.
                let jumped = self.shared.borrow_mut().jump(cx.host, Some(&tab));
                if let Err(error) = jumped {
                    cx.host.toast_kind(&error, boo_plugin::ToastKind::Error);
                }
            }
            Intent::Timeline(tab) => show_timeline(&self.shared, cx, &tab),
            Intent::Review(workspace) => show_review(&self.shared, cx, &workspace),
            Intent::Answer(tab, approve, updated_at) => {
                let answered = self.shared.borrow_mut().answer(cx.host, &tab, approve, updated_at);
                if let Err(error) = answered {
                    cx.host.toast_kind(&error, boo_plugin::ToastKind::Error);
                }
            }
            Intent::NewTask => cx.host.open_window(NEW_TASK_WINDOW),
            Intent::StartCrew(crew) => {
                self.shared.borrow_mut().crew_focus = Some(crew);
                cx.host.open_window(NEW_TASK_WINDOW);
            }
            Intent::OpenWorktree(path) => cx.host.new_tab(Some(&path), None),
            Intent::OpenFile(path) => cx.host.open_file(&path),
            Intent::EditCrew(target) => {
                self.shared.borrow_mut().crew_edit = Some(target);
                cx.host.open_window(crate::CREW_EDIT_WINDOW);
            }
            Intent::DeleteCrew(path) => crate::ask_delete_crew(&self.shared, cx, path.into()),
            Intent::EditAgent(path) => {
                self.shared.borrow_mut().agent_edit = Some(crate::agent_edit::Target::File(path.into()));
                cx.host.open_window(crate::AGENT_EDIT_WINDOW);
            }
            Intent::Reveal(path) => cx.host.reveal(&path),
            Intent::Copy(path) => cx.host.copy(&path),
        }
    }
}

/// A crew's board: a section titled with its lead (a heading in an island),
/// then a row per card, its icon colored by state. A click jumps to the
/// member that worked on the card, or to the lead.
fn board_rows(ui: &mut Ui, theme: &boo_plugin::Theme, board: &CrewBoard, island: bool) -> Option<Intent> {
    let title = board.title();
    if island {
        workspace_heading(ui, theme, &title);
    } else if !ui::collapsible(ui, theme, ("agents.board", &board.lead), &title, Some(board.cards.len())) {
        return None;
    }
    let mut intent = None;
    ui::rows(ui, |ui| {
        for card in &board.cards {
            let (icon, tone) = card.look();
            let label = format!("#{} {}", card.id, card.title);
            let response = ui::row_colored(ui, theme, icon, tone_color(theme, tone), &label, &card.detail(), false);
            let response = match &card.note {
                Some(note) => response.on_hover_text(note),
                None => response,
            };
            if response.clicked() {
                intent = Some(Intent::Jump(card.member.clone().unwrap_or_else(|| board.lead.clone())));
            }
        }
    });
    intent
}

/// A workspace's name over its agents: small and muted, in line with the
/// rows' icons.
fn workspace_heading(ui: &mut Ui, theme: &boo_plugin::Theme, name: &str) {
    let size = egui::vec2(ui.available_width(), Size::CONTROL_SM);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let galley = ui.painter().layout_no_wrap(name.to_string(), Type::Section.font(), theme.text_secondary);
    let at = egui::pos2(rect.left() + Space::SM, rect.center().y - galley.size().y / 2.0);
    ui.painter_at(rect).galley(at, galley, theme.text_secondary);
}

/// One agent: task and handle, then its state and last message; a click
/// jumps to it. Its fill, with the answer buttons of a blocked agent, goes
/// to `fills`. `focused` is the id of the focused tab.
fn crew_row(
    ui: &mut Ui,
    cx: &PluginContext,
    fills: &mut RowFills,
    row: &AgentRow,
    workspace: Option<&str>,
    focused: Option<&str>,
) -> Option<Intent> {
    let item = &row.item;
    let asks = item.state == AgentState::NeedsInput;
    let focused = focused == Some(item.tab_id.as_str());
    let response = agent_row(ui, cx.theme, row).on_hover_text(item.summary(false));
    let mut intent = response.clicked().then(|| Intent::Jump(item.tab_id.clone()));
    response.context_menu(|ui| {
        if ui.button("Jump to Tab").clicked() {
            intent = Some(Intent::Jump(item.tab_id.clone()));
            ui.close();
        }
        if ui.button("Timeline").clicked() {
            intent = Some(Intent::Timeline(item.tab_id.clone()));
            ui.close();
        }
        if let Some(workspace) = workspace {
            if ui.button("Review Task").clicked() {
                intent = Some(Intent::Review(workspace.to_string()));
                ui.close();
            }
        }
    });
    // A blocked agent fills the row and its answer buttons as one block.
    if asks {
        if let Some(answer) = answer_buttons(ui) {
            intent = Some(Intent::Answer(item.tab_id.clone(), answer, item.updated_at));
        }
    }
    if let Some(color) = row_fill(cx.theme, focused, item.attention, response.hovered()) {
        let bottom = if asks { ui.cursor().top() } else { response.rect.bottom() };
        fills.add(egui::Rect::from_min_max(response.rect.min, egui::pos2(response.rect.right(), bottom)), color);
    }
    intent
}

/// Approve and Deny under a blocked agent's row, lined up with its name:
/// answers its permission prompt without leaving the current tab.
fn answer_buttons(ui: &mut Ui) -> Option<bool> {
    let mut answer = None;
    ui.horizontal(|ui| {
        ui.add_space(Space::SM + IconSize::STANDARD + Space::ICON_GAP);
        let approve =
            Button::secondary("Approve").size(ButtonSize::Sm).tooltip("Answer the permission prompt with yes");
        if ui.add(approve).clicked() {
            answer = Some(true);
        }
        let deny = Button::destructive("Deny").size(ButtonSize::Sm).tooltip("Answer the permission prompt with no");
        if ui.add(deny).clicked() {
            answer = Some(false);
        }
    });
    ui.add_space(Space::SM);
    answer
}

/// How many member marks a crew row shows; a "+2" counts the rest.
const CREW_MARKS: usize = 3;
/// The discs of the empty Crews card.
const CARD_DISC: f32 = IconSize::HERO;

/// What the Crews section shows before the first crew: a card with the marks
/// of the agents that could join, what a crew does and the button that makes
/// one. Returns whether the button was clicked.
fn no_crews_card(ui: &mut Ui, theme: &Theme, installed: &[AgentKind]) -> bool {
    let mut marks: Vec<&str> = installed.iter().take(CREW_MARKS).map(|kind| kind.ipc_name()).collect();
    if marks.len() < 2 {
        marks = vec!["claude", "codex", "opencode"];
    }
    ui.add_space(Space::XS);
    egui::Frame::new()
        .fill(theme.subtle_fill)
        .stroke(egui::Stroke::new(Size::HAIRLINE, theme.separator))
        .corner_radius(Radius::ISLAND)
        .inner_margin(Space::margin(Space::LG))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            mark_stack(ui, theme, &marks, CARD_DISC);
            ui.add_space(Space::MD);
            ui.label(Type::ControlStrong.rich("Build your first crew").color(theme.text));
            ui.add_space(Space::XXS);
            let body = "One agent leads: it plans your goal and hands the work to the others.";
            ui.add(egui::Label::new(Type::Caption.rich(body).color(theme.text_secondary)).wrap());
            ui.add_space(Space::LG);
            ui.add(Button::secondary("New Crew\u{2026}").icon(Icon::Plus).size(ButtonSize::Sm)).clicked()
        })
        .inner
}

/// The crew files of the terminal's project and `~/.boo/crews`, then a
/// New Crew… row. A click on a crew opens New Task with it picked; one with a
/// missing agent file, or that hides a global crew, says so in the warning
/// color. Under the pointer the members' marks make room for Start and Edit.
/// The context menu also duplicates and deletes it.
fn crew_file_rows(ui: &mut Ui, cx: &PluginContext, rows: &[CrewRow], intent: &mut Option<Intent>) {
    let theme = cx.theme;
    ui::rows(ui, |ui| {
        for row in rows {
            let person = Person {
                mark: Some(row.marks.first().map_or("", String::as_str)),
                name: &row.name,
                detail: &row.line,
                detail_color: if row.warn { theme.warning } else { theme.text_secondary },
                hover: &row.hover,
            };
            let (response, ()) = person_row(ui, theme, &person, true, |ui, over| {
                if over {
                    let edit = Button::icon_only(Icon::Pencil).size(ButtonSize::Sm).tooltip("Edit crew");
                    if ui.add(edit).clicked() {
                        *intent = Some(Intent::EditCrew(Target::File(row.path.clone().into())));
                    }
                    let start = Button::icon_only(Icon::Play).size(ButtonSize::Sm).tooltip("Start crew");
                    if ui.add(start).clicked() {
                        *intent = Some(Intent::StartCrew(row.name.clone()));
                    }
                    return;
                }
                let members = row.marks.get(1..).unwrap_or_default();
                let shown: Vec<&str> = members.iter().take(CREW_MARKS).map(String::as_str).collect();
                if members.len() > shown.len() {
                    let more = format!("+{}", members.len() - shown.len());
                    ui.label(Type::Caption.rich(more).color(theme.text_tertiary));
                }
                if !shown.is_empty() {
                    mark_stack(ui, theme, &shown, Size::CONTROL_SM - Space::XS);
                }
            });
            if response.clicked() {
                *intent = Some(Intent::StartCrew(row.name.clone()));
            }
            response.context_menu(|ui| {
                if ui.button("Start Crew\u{2026}").clicked() {
                    *intent = Some(Intent::StartCrew(row.name.clone()));
                    ui.close();
                }
                if ui.button("Edit Crew\u{2026}").clicked() {
                    *intent = Some(Intent::EditCrew(Target::File(row.path.clone().into())));
                    ui.close();
                }
                if ui.button("Duplicate\u{2026}").clicked() {
                    *intent = Some(Intent::EditCrew(Target::Copy(row.path.clone().into())));
                    ui.close();
                }
                ui.separator();
                if ui.button("Open Crew File").clicked() {
                    *intent = Some(Intent::OpenFile(row.path.clone()));
                    ui.close();
                }
                if !row.files.is_empty() {
                    ui.menu_button("Edit Agent", |ui| {
                        for (name, path) in &row.files {
                            if ui.button(format!("{name}\u{2026}")).clicked() {
                                *intent = Some(Intent::EditAgent(path.clone()));
                                ui.close();
                            }
                        }
                    });
                    ui.menu_button("Open Agent File", |ui| {
                        for (name, path) in &row.files {
                            if ui.button(name).clicked() {
                                *intent = Some(Intent::OpenFile(path.clone()));
                                ui.close();
                            }
                        }
                    });
                }
                if ui.button("Reveal in Finder").clicked() {
                    *intent = Some(Intent::Reveal(row.path.clone()));
                    ui.close();
                }
                if ui.button("Copy Path").clicked() {
                    *intent = Some(Intent::Copy(row.path.clone()));
                    ui.close();
                }
                ui.separator();
                if ui.button("Delete\u{2026}").clicked() {
                    *intent = Some(Intent::DeleteCrew(row.path.clone()));
                    ui.close();
                }
            });
        }
        if ui::row(ui, theme, Icon::Plus, "New Crew\u{2026}", "", false).clicked() {
            *intent = Some(Intent::EditCrew(Target::New));
        }
    });
}

/// The linked worktrees of the terminal's project.
fn worktree_rows(ui: &mut Ui, cx: &PluginContext, scan: &Scan, home: Option<&str>, intent: &mut Option<Intent>) {
    ui::rows(ui, |ui| {
        for tree in &scan.worktrees {
            let response = ui::row(ui, cx.theme, Icon::GitBranch, tree.name(), &tree.branch, false)
                .on_hover_text(tilde(&tree.path, home));
            if response.clicked() {
                *intent = Some(Intent::OpenWorktree(tree.path.clone()));
            }
            response.context_menu(|ui| {
                if ui.button("Open in New Tab").clicked() {
                    *intent = Some(Intent::OpenWorktree(tree.path.clone()));
                    ui.close();
                }
                if ui.button("Reveal in Finder").clicked() {
                    *intent = Some(Intent::Reveal(tree.path.clone()));
                    ui.close();
                }
                if ui.button("Copy Path").clicked() {
                    *intent = Some(Intent::Copy(tree.path.clone()));
                    ui.close();
                }
            });
        }
    });
}

/// The config files agents read in the terminal's project.
fn config_rows(ui: &mut Ui, cx: &PluginContext, scan: &Scan, home: Option<&str>, intent: &mut Option<Intent>) {
    ui::rows(ui, |ui| {
        for file in &scan.config {
            let response = ui::row(ui, cx.theme, file.icon, &file.name, file.scope.label(), false)
                .on_hover_text(tilde(&file.path, home));
            if response.clicked() {
                *intent = Some(Intent::OpenFile(file.path.clone()));
            }
            response.context_menu(|ui| {
                if ui.button("Reveal in Finder").clicked() {
                    *intent = Some(Intent::Reveal(file.path.clone()));
                    ui.close();
                }
                if ui.button("Copy Path").clicked() {
                    *intent = Some(Intent::Copy(file.path.clone()));
                    ui.close();
                }
            });
        }
    });
}

/// A part of the panel a user can keep open as its own island.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Crew,
    Board,
    Crews,
    Worktrees,
    Config,
}

impl Part {
    pub const ALL: [Part; 5] = [Part::Crew, Part::Board, Part::Crews, Part::Worktrees, Part::Config];

    pub fn id(self) -> &'static str {
        match self {
            Part::Crew => "crew",
            Part::Board => "board",
            Part::Crews => "crews",
            Part::Worktrees => "worktrees",
            Part::Config => "config",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Part::Crew => "Crew",
            Part::Board => "Board",
            Part::Crews => "Crews",
            Part::Worktrees => "Worktrees",
            Part::Config => "Config",
        }
    }

    /// A Lucide name, for the island's header and tab.
    pub fn icon(self) -> &'static str {
        match self {
            Part::Crew => "users",
            Part::Board => "list-checks",
            Part::Crews => "network",
            Part::Worktrees => "git-branch",
            Part::Config => "settings",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|part| part.id() == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Agents;
    use boo_plugin::{RecordingHost, TerminalContext, Theme};

    #[test]
    fn crew_menu_items_open_the_crew_editor() {
        let shared = Agents::shared();
        let mut sidebar = Sidebar::new(shared.clone());
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(crate::ID, &terminal, &theme, &mut host);
        let path = std::path::PathBuf::from("/p/.boo/crews/app.md");
        for target in [Target::New, Target::File(path.clone()), Target::Copy(path)] {
            sidebar.run(Intent::EditCrew(target.clone()), &mut cx);
            assert_eq!(shared.borrow_mut().crew_edit.take(), Some(target));
        }
        let opened = format!("open_window {}", crate::CREW_EDIT_WINDOW);
        assert_eq!(host.calls.iter().filter(|call| **call == opened).count(), 3);
    }

    #[test]
    fn delete_asks_the_host_first() {
        let shared = Agents::shared();
        let mut sidebar = Sidebar::new(shared.clone());
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(crate::ID, &terminal, &theme, &mut host);
        sidebar.run(Intent::DeleteCrew("/p/.boo/crews/app.md".into()), &mut cx);
        assert_eq!(shared.borrow().crew_delete, Some(std::path::PathBuf::from("/p/.boo/crews/app.md")));
        assert_eq!(host.calls, vec![format!("confirm {}", crate::DELETE_CREW)]);
    }

    #[test]
    fn the_scan_sees_a_saved_crew() {
        let root = std::env::temp_dir().join(format!("boo-sidebar-crew-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let cwd = root.display().to_string();
        assert!(scan(&cwd, None).crews.iter().all(|row| row.name != "web"));
        let crew = boo_core::agents::catalog::CrewDef {
            name: "web".into(),
            description: String::new(),
            lead: "planner".into(),
            members: Vec::new(),
            max_members: None,
            body: String::new(),
            path: root.join(".boo/crews/web.md"),
            scope: boo_core::agents::catalog::Scope::Project,
        };
        crew.save(None).unwrap();
        assert!(scan(&cwd, None).crews.iter().any(|row| row.name == "web"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
