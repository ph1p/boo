//! The fields of the crew form: its name, the team, who can join it, and the
//! crew's settings.

use boo_core::agents::board::Board;
use boo_core::agents::catalog::Scope;
use boo_plugin::egui::{self, Stroke, Ui};
use boo_plugin::style::{Button, ButtonSize, Icon, Radius, Select, Size, Space, Type};
use boo_plugin::ui::{field_label, text_area, text_field};
use boo_plugin::{PluginContext, Theme};

use super::{about, brief, Candidate, Form, Member, NEW_HINT};
use crate::agent_edit;
use crate::widgets::{badge, person_row, Person};

const RULES_ROWS: usize = 3;
const MAX_CHOICES: u32 = 8;
/// More candidates than this wait behind a "Show all" row.
const SHOWN: usize = 3;
/// A list longer than this gets a filter field once it shows whole.
const FILTER_FROM: usize = 8;

/// The form's fields, inside the scroll area.
pub(super) fn body(
    ui: &mut Ui,
    theme: &Theme,
    form: &mut Form,
    path: Option<&str>,
    cx: &mut PluginContext,
    ask: &mut Option<agent_edit::Target>,
) {
    field_label(ui, theme, "Name");
    let name = text_field(ui, &mut form.name, "e.g. app");
    if form.focus {
        name.request_focus();
        form.focus = false;
    }
    if name.changed() {
        form.error = None;
    }
    if let Some(path) = path {
        ui.add_space(Space::XS);
        ui.add(egui::Label::new(Type::Caption.rich(path).color(theme.muted)).truncate());
    }
    ui.add_space(Space::LG);
    field_label(ui, theme, "Description (optional)");
    text_field(ui, &mut form.description, "What this crew is for");

    ui.add_space(Space::XL);
    field_label(ui, theme, "Team");
    team(ui, theme, form, ask);
    ui.add_space(Space::LG);
    field_label(ui, theme, "Add to the team");
    candidates(ui, theme, form, ask);

    ui.add_space(Space::XL);
    settings(ui, theme, form);
    if let Some(opened) = &form.opened {
        ui.add_space(Space::LG);
        ui.horizontal(|ui| {
            if ui.add(Button::secondary("Open File").size(ButtonSize::Sm)).clicked() {
                cx.host.open_file(&opened.path.display().to_string());
            }
            if ui.add(Button::destructive("Delete\u{2026}").size(ButtonSize::Sm)).clicked() {
                form.asking_delete = true;
            }
        });
    }
}

/// How many work at once, where the crew is saved, and the house rules.
fn settings(ui: &mut Ui, theme: &Theme, form: &mut Form) {
    let default = format!("Default ({})", Board::DEFAULT_MAX_MEMBERS);
    let choices = std::iter::once((None, default))
        .chain((1..=MAX_CHOICES).map(|n| (Some(n), format!("{n} member{}", if n == 1 { "" } else { "s" }))));
    let new = form.opened.is_none() && form.root.is_some();
    let gap = Space::LG;
    let width = if new { (ui.available_width() - gap) / 2.0 } else { ui.available_width() };
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.vertical(|ui| {
            ui.set_width(width);
            field_label(ui, theme, "Working at once");
            ui.add(Select::new("agents.crew_edit.max", &mut form.max_members).options(choices).width(width));
        });
        if new {
            ui.vertical(|ui| {
                ui.set_width(width);
                field_label(ui, theme, "Available in");
                let scopes = [(Some(Scope::Project), "This project"), (Some(Scope::Global), "Every project")];
                ui.add(Select::new("agents.crew_edit.scope", &mut form.scope).options(scopes).width(width));
            });
        }
    });
    ui.add_space(Space::LG);
    field_label(ui, theme, "House rules (optional)");
    text_area(ui, &mut form.rules, "What the lead should know about this project", RULES_ROWS);
}

/// A bordered list of rows, as wide as the form.
fn list<R>(ui: &mut Ui, theme: &Theme, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(theme.surface)
        .stroke(Stroke::new(Size::HAIRLINE, theme.border))
        .corner_radius(Radius::CONTROL)
        .inner_margin(Space::margin(Space::XS))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// What a click in the team list asked for.
enum Act {
    Lead(Member),
    Remove(Member),
    Create(String),
}

/// The team: the lead first, then the members, each with its agent's mark.
fn team(ui: &mut Ui, theme: &Theme, form: &mut Form, ask: &mut Option<agent_edit::Target>) {
    let mut act = None;
    list(ui, theme, |ui| {
        let team = form.team();
        if team.is_empty() {
            let detail = "It plans the goal and hands the work to the others.";
            let person = Person {
                mark: None,
                name: "The first agent you add leads",
                detail,
                detail_color: theme.text_secondary,
                hover: "",
            };
            person_row(ui, theme, &person, false, |_, _| {});
        }
        for member in team {
            let lead = form.leads(&member);
            match &member {
                Member::Named(name) => {
                    let agent = form.agent(name);
                    let problem = form.problem(name);
                    let detail = agent.map(about).unwrap_or_default();
                    let hover = problem.clone().unwrap_or_else(|| brief(&detail));
                    let mark = agent.and_then(|agent| agent.agent.as_deref()).unwrap_or_default();
                    let person = Person {
                        mark: Some(mark),
                        name,
                        detail: problem.as_deref().unwrap_or(&detail),
                        detail_color: if problem.is_some() { theme.warning } else { theme.text_secondary },
                        hover: &hover,
                    };
                    person_row(ui, theme, &person, false, |ui, _| {
                        controls(ui, theme, &member, lead, &mut act);
                        match agent {
                            Some(agent) => {
                                if ui.add(icon(Icon::Pencil, "Edit agent")).clicked() {
                                    *ask = Some(agent_edit::Target::File(agent.path.clone()));
                                }
                            }
                            None => {
                                if ui.add(Button::secondary("Create").size(ButtonSize::Sm)).clicked() {
                                    act = Some(Act::Create(name.clone()));
                                }
                            }
                        }
                    });
                }
                Member::New(index) => {
                    let new = &form.added[*index];
                    let harness = new.harness.map_or("the lead's agent", |kind| kind.display_name());
                    let detail = format!("New \u{b7} {harness}");
                    let person = Person {
                        mark: Some(new.harness.map_or("", |kind| kind.ipc_name())),
                        name: if new.name.trim().is_empty() { "New agent" } else { &new.name },
                        detail: &detail,
                        detail_color: theme.accent,
                        hover: NEW_HINT,
                    };
                    person_row(ui, theme, &person, false, |ui, _| controls(ui, theme, &member, lead, &mut act));
                    if new_fields(ui, form, *index) {
                        form.error = None;
                    }
                }
            }
        }
    });
    match act {
        Some(Act::Lead(member)) => form.make_lead(&member),
        Some(Act::Remove(member)) => form.remove(&member),
        Some(Act::Create(name)) => form.create(&name),
        None => return,
    }
    form.error = None;
}

fn icon(icon: Icon, tip: &str) -> Button {
    Button::icon_only(icon).tooltip(tip).size(ButtonSize::Sm)
}

/// Remove, then who leads: the lead's badge, or a button that hands it over.
/// Added right to left.
fn controls(ui: &mut Ui, theme: &Theme, member: &Member, lead: bool, act: &mut Option<Act>) {
    if ui.add(icon(Icon::X, "Remove from the team")).clicked() {
        *act = Some(Act::Remove(member.clone()));
    }
    if lead {
        // Its own layout: the row's would stretch the badge to its height.
        ui.horizontal(|ui| badge(ui, "Lead", theme.accent));
    } else if ui.add(icon(Icon::Crown, "Make lead")).clicked() {
        *act = Some(Act::Lead(member.clone()));
    }
}

/// The name and description of a new member, under its row.
fn new_fields(ui: &mut Ui, form: &mut Form, index: usize) -> bool {
    let new = &mut form.added[index];
    let width = ui.available_width() - 2.0 * Space::SM;
    let gap = Space::SM;
    let mut changed = false;
    ui.push_id(("new", index), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(Space::SM);
            for (text, hint, share) in
                [(&mut new.name, "Name", 0.4), (&mut new.description, "What it does, for the lead", 0.6)]
            {
                let size = egui::vec2((width - gap) * share, Size::CONTROL);
                changed |= ui.allocate_ui(size, |ui| text_field(ui, text, hint)).inner.changed();
                ui.add_space(gap);
            }
        });
    });
    ui.add_space(Space::SM);
    changed
}

/// Who can join, one row each: a click takes them into the team.
fn candidates(ui: &mut Ui, theme: &Theme, form: &mut Form, ask: &mut Option<agent_edit::Target>) {
    let count = form.candidates().len();
    let all = form.show_all || count <= SHOWN + 1;
    if form.show_all && count > FILTER_FROM {
        text_field(ui, &mut form.filter, "Filter by name, description or folder");
        ui.add_space(Space::SM);
    } else {
        form.filter.clear();
    }
    let found = form.filtered();
    let mut joins: Option<Candidate> = None;
    list(ui, theme, |ui| {
        if found.is_empty() && !form.filter.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(Space::SM);
                ui.label(Type::Caption.rich("No agent matches").color(theme.text_secondary));
            });
        }
        let shown = if all { found.len() } else { SHOWN };
        for candidate in &found[..shown] {
            let person = Person {
                mark: Some(&candidate.mark),
                name: &candidate.name,
                detail: &candidate.detail,
                detail_color: theme.text_secondary,
                hover: &candidate.hover,
            };
            let (row, plus) = person_row(ui, theme, &person, true, |ui, _| {
                let plus = ui.add(icon(Icon::Plus, "Add to the team")).clicked();
                if !candidate.source.is_empty() {
                    // Its own layout: the row's would stretch the badge to its height.
                    ui.horizontal(|ui| badge(ui, candidate.source, theme.text_secondary));
                }
                plus
            });
            if row.clicked() || plus {
                joins = Some(candidate.clone());
            }
        }
        ui.horizontal(|ui| {
            let new = Button::plain("New Agent\u{2026}").icon(Icon::Plus).size(ButtonSize::Sm);
            if ui.add(new).clicked() {
                *ask = Some(agent_edit::Target::New);
            }
            if !all {
                let more = Button::plain(format!("Show all {count}")).size(ButtonSize::Sm);
                form.show_all |= ui.add(more).clicked();
            }
        });
    });
    if let Some(candidate) = joins {
        form.join(&candidate);
        form.error = None;
    }
}
