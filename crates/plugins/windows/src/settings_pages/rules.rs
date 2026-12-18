//! The Rules page: `~/.boo/rules.json` as a list with a menu per rule, a
//! form for the conditions and the profile a rule switches to, and a regex
//! tester for output rules. Actions are rows with a kind and its fields.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use boo_core::profile::ProfileFile;
use boo_core::rules::{ActionKind, DraftAction, DraftKind, RuleCondition, RuleDraft, RuleSet, RulesDocument};
use boo_plugin::egui::Ui;
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::serde_json::{Map, Value};
use boo_plugin::style::{Button, ButtonSize, Icon, Select};
use boo_plugin::{Host, Theme};

use super::{boo_dir, button_bar, mono_field, problems, status, text_field, FIELD_WIDTH};
use crate::form;

/// `~/.boo/rules.json` under `home`.
pub fn file(home: &Path) -> PathBuf {
    boo_dir(home).join("rules.json")
}

/// The sendText approvals file, as `boo_app::rules_runtime` writes it.
pub const APPROVALS_FILE: &str = "rule-approvals.json";

/// What a condition key matches, for the form's help text.
pub fn condition_help(key: &str) -> &'static str {
    match key {
        "host" => "SSH host, glob (*.prod).",
        "cwd" => "Folder, glob (~/work/**).",
        "container" => "Docker container name.",
        "kubeContext" => "Current kubectl context.",
        "process" => "Foreground process name.",
        "workspace" => "Workspace name.",
        "workspaceFolder" => "Workspace folder, glob.",
        "gitBranch" => "Branch name, glob.",
        "user" => "Remote user name.",
        "time" => "HH:MM-HH:MM.",
        "output" => "Regex on terminal output; makes it an action rule.",
        _ => "",
    }
}

/// What the regex tester shows for `pattern` against `sample`.
#[derive(Clone, Debug, PartialEq)]
pub enum TestResult {
    Empty,
    Invalid(String),
    NoMatch,
    /// The whole match and the captures ($1...).
    Match(Vec<String>),
}

pub fn test_regex(pattern: &str, sample: &str) -> TestResult {
    if pattern.is_empty() {
        return TestResult::Empty;
    }
    let regex = match regex::Regex::new(pattern) {
        Ok(regex) => regex,
        Err(error) => return TestResult::Invalid(error.to_string().lines().last().unwrap_or_default().to_string()),
    };
    match regex.captures(sample) {
        None => TestResult::NoMatch,
        Some(caps) => {
            TestResult::Match(caps.iter().map(|m| m.map(|m| m.as_str().to_string()).unwrap_or_default()).collect())
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Action {
    Edit(usize),
    Toggle(usize),
    Move(usize, isize),
    Delete(usize),
}

fn menu_owner() -> boo_plugin::egui::Id {
    boo_plugin::egui::Id::unique("boo.windows.settings.rules.menu")
}

#[derive(Default)]
pub struct Page {
    path: PathBuf,
    document: Option<RulesDocument>,
    problems: Vec<String>,
    profiles: Vec<String>,
    /// The rule being edited: its index (None for a new rule) and the form.
    draft: Option<(Option<usize>, RuleDraft)>,
    deleting: Option<usize>,
    error: Option<String>,
    pattern: String,
    sample: String,
}

impl Page {
    pub fn load(&mut self, home: &Path) {
        self.path = file(home);
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        self.document = RulesDocument::new(&text);
        self.profiles = std::fs::read_to_string(boo_dir(home).join("profiles.json"))
            .ok()
            .and_then(|t| ProfileFile::parse(&t).ok())
            .map(|(list, _)| list.into_iter().map(|p| p.name).collect())
            .unwrap_or_default();
        self.problems = Self::check(&text, &self.profiles);
        if self.document.is_none() {
            self.problems.insert(0, "rules.json is not a rules file; edit it by hand.".into());
        }
    }

    fn check(text: &str, profiles: &[String]) -> Vec<String> {
        if text.trim().is_empty() {
            return Vec::new();
        }
        match RuleSet::parse(text) {
            Ok((set, mut problems)) => {
                let known: HashSet<String> = profiles.iter().cloned().collect();
                problems.extend(set.unknown_profile_problems(&known));
                problems
            }
            Err(error) => vec![error.to_string()],
        }
    }

    /// Where the sendText approvals live, beside rules.json.
    fn approvals(&self) -> PathBuf {
        self.path.with_file_name(APPROVALS_FILE)
    }

    /// Forgets every sendText approval; the running app reads the change.
    pub fn reset_approvals(&mut self) {
        let _ = std::fs::remove_file(self.approvals());
    }

    fn confirmations(&mut self, ui: &mut Ui, theme: &Theme) {
        let any = self.approvals().exists();
        let mut reset = false;
        form::group(ui, theme, "Confirmations", |g| {
            g.row(
                "sendText",
                "Each sendText rule asks once before it types into a terminal. Reset to be asked again.",
                |ui| {
                    reset = ui.add(Button::secondary("Reset Approvals").size(ButtonSize::Sm).enabled(any)).clicked();
                },
            );
        });
        if reset {
            self.reset_approvals();
        }
    }

    pub fn rules(&self) -> &[Value] {
        self.document.as_ref().map_or(&[], |d| d.items.as_slice())
    }

    fn write(&mut self) -> Result<(), String> {
        let Some(document) = &self.document else { return Err("rules.json can't be edited here.".into()) };
        let text = document.text();
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&self.path, &text).map_err(|e| e.to_string())?;
        self.problems = Self::check(&text, &self.profiles);
        Ok(())
    }

    fn run(&mut self, action: Action) -> Result<(), String> {
        let Some(document) = self.document.as_mut() else { return Ok(()) };
        match action {
            Action::Edit(index) => {
                if let Some(rule) = document.rule(index) {
                    self.draft = Some((Some(index), RuleDraft::new(rule)));
                    self.error = None;
                }
                return Ok(());
            }
            Action::Toggle(index) => {
                let on = document.rule(index).map(RuleDraft::new).is_some_and(|d| d.enabled);
                document.set_enabled(!on, index);
            }
            Action::Move(index, offset) => document.move_at(index, offset),
            Action::Delete(index) => {
                self.deleting = Some(index);
                return Ok(());
            }
        }
        self.draft = None;
        self.write()
    }

    /// Opens a form for a new rule.
    pub fn add(&mut self) {
        let id = super::unique_name("rule", |n| self.document.as_ref().is_some_and(|d| d.ids(None).contains(n)));
        self.draft = Some((None, RuleDraft { id, ..RuleDraft::default() }));
        self.error = None;
    }

    /// Writes the open form into the document.
    pub fn save(&mut self) -> Result<(), String> {
        let Some((index, draft)) = self.draft.clone() else { return Ok(()) };
        if let Some(problem) = draft.problem() {
            return Err(problem.into());
        }
        let Some(document) = self.document.as_mut() else { return Err("rules.json can't be edited here.".into()) };
        let id = draft.id.trim();
        if !id.is_empty() && document.ids(index).contains(id) {
            return Err(format!("A rule named \u{201c}{id}\u{201d} already exists."));
        }
        let base = index.and_then(|i| document.rule(i).cloned()).unwrap_or_default();
        let rule = draft.applied(&base);
        if let Some(problem) = RuleDraft::parse_problem(&rule) {
            return Err(problem);
        }
        match index {
            Some(i) => document.replace(i, rule),
            None => document.append(rule),
        }
        self.write()?;
        self.draft = None;
        Ok(())
    }

    pub fn delete(&mut self, index: usize) -> Result<(), String> {
        if let Some(document) = self.document.as_mut() {
            document.remove(index);
        }
        self.deleting = None;
        if self.draft.as_ref().is_some_and(|(i, _)| *i == Some(index)) {
            self.draft = None;
        }
        self.write()
    }

    pub fn show(&mut self, ui: &mut Ui, theme: &Theme, host: &mut dyn Host) {
        if let Some(action) = ActionMenu::<Action>::take(ui.ctx(), menu_owner()) {
            if let Err(error) = self.run(action) {
                self.error = Some(error);
            }
        }
        form::description(
            ui,
            theme,
            "Rules switch profiles by context (host, folder, container, Kubernetes context, process, workspace, \
             branch, user, time) and run actions on terminal output. Output regex captures are available as \
             $0\u{2026}$9 and BOO_MATCH_0\u{2026}9.",
        );
        problems(ui, theme, &self.problems);

        let mut chosen = None;
        let mut confirmed = None;
        let mut opened = None;
        let editing = self.draft.as_ref().and_then(|(i, _)| *i);
        let count = self.rules().len();
        form::group(ui, theme, "Rules", |g| {
            if count == 0 {
                g.note("No rules yet.");
            }
            for (index, item) in self.rules().iter().enumerate() {
                let Some(rule) = item.as_object() else {
                    g.item(Some(Icon::TriangleAlert), "Not a rule", "Edit rules.json by hand.", false);
                    continue;
                };
                if self.deleting == Some(index) {
                    let name = title(rule, index);
                    g.row(&format!("Delete \u{201c}{name}\u{201d}?"), "", |ui| {
                        if ui.add(Button::destructive("Delete").size(ButtonSize::Sm)).clicked() {
                            confirmed = Some(Some(index));
                        }
                        if ui.add(Button::secondary("Cancel").size(ButtonSize::Sm)).clicked() {
                            confirmed = Some(None);
                        }
                    });
                    continue;
                }
                let draft = RuleDraft::new(rule);
                let mut detail = RuleDraft::summary(rule);
                if !draft.enabled {
                    detail = format!("Off \u{b7} {detail}");
                }
                let icon = if draft.has_output() { Icon::Zap } else { Icon::ListChecks };
                let response = g.item(Some(icon), &title(rule, index), &detail, editing == Some(index));
                if response.double_clicked() {
                    chosen = None;
                    opened = Some((index, draft));
                } else if response.clicked() || response.secondary_clicked() {
                    chosen = Some((index, draft.enabled));
                }
            }
            if let Some(error) = self.error.as_ref().filter(|_| self.draft.is_none()) {
                g.note(error);
            }
            button_bar(g, |ui| {
                if ui.add(Button::secondary("Open rules.json").size(ButtonSize::Sm)).clicked() {
                    if !self.path.exists() && self.document.is_some() {
                        let _ = self.write();
                    }
                    host.open_in_editor(&self.path.to_string_lossy());
                }
                let can_add = self.document.is_some();
                if ui
                    .add(Button::secondary("Add Rule").size(ButtonSize::Sm).icon(Icon::Plus).enabled(can_add))
                    .clicked()
                {
                    self.add();
                }
            });
        });
        if let Some((index, draft)) = opened {
            self.draft = Some((Some(index), draft));
            self.error = None;
        }
        match confirmed {
            Some(Some(index)) => {
                if let Err(error) = self.delete(index) {
                    self.error = Some(error);
                }
            }
            Some(None) => self.deleting = None,
            None => {}
        }
        if let Some((index, enabled)) = chosen {
            rule_menu(index, count, enabled).show(ui.ctx(), menu_owner());
        }

        if self.draft.is_some() {
            self.editor(ui, theme);
        }
        self.tester(ui, theme);
        self.confirmations(ui, theme);
    }

    fn editor(&mut self, ui: &mut Ui, theme: &Theme) {
        let profiles = self.profiles.clone();
        let error = self.error.clone();
        let Some((index, draft)) = self.draft.as_mut() else { return };
        let mut action = None;
        let title = if index.is_none() { "New Rule" } else { "Edit Rule" };
        form::group(ui, theme, title, |g| {
            g.row("Name", "", |ui| text_field(ui, "Name", &mut draft.id, "prod-ssh", FIELD_WIDTH));
            g.row("Enabled", "", |ui| form::switch(ui, &mut draft.enabled, "Enabled"));
            for key in RuleCondition::ORDERED_KEYS {
                let value = draft.conditions.entry(key.to_string()).or_default();
                g.row(key, condition_help(key), |ui| mono_field(ui, key, value, "", FIELD_WIDTH));
            }
            g.row("Then", "", |ui| {
                let mut kind = draft.kind;
                let options = [DraftKind::Profile, DraftKind::Actions].map(|k| (k, k.title().to_string()));
                if ui.add(Select::new("boo.settings.rules.kind", &mut kind).options(options).width(180.0)).changed() {
                    draft.kind = kind;
                }
            });
            match draft.kind {
                DraftKind::Profile => {
                    g.row("Profile", "", |ui| {
                        let mut current = draft.profile.clone();
                        let mut options: Vec<(String, String)> = vec![(String::new(), "Choose\u{2026}".into())];
                        options.extend(profiles.iter().map(|p| (p.clone(), p.clone())));
                        if !current.is_empty() && !profiles.contains(&current) {
                            options.push((current.clone(), current.clone()));
                        }
                        let select =
                            Select::new("boo.settings.rules.profile", &mut current).options(options).width(180.0);
                        if ui.add(select).changed() {
                            draft.profile = current;
                        }
                    });
                }
                DraftKind::Actions => {
                    actions_editor(g, draft, theme);
                    g.row("Cooldown", "Seconds between two runs.", |ui| {
                        text_field(ui, "Cooldown", &mut draft.cooldown, "", 80.0)
                    });
                    g.row("Full-screen apps", "Also match output of vim, less and the like.", |ui| {
                        form::switch(ui, &mut draft.alt_screen, "Full-screen apps")
                    });
                }
            }
            if let Some(error) = &error {
                g.block(|ui| ui.label(form::SECONDARY.rich(error.as_str()).color(theme.error)));
            }
            button_bar(g, |ui| {
                if ui.add(Button::primary("Save").size(ButtonSize::Sm)).clicked() {
                    action = Some(true);
                }
                if ui.add(Button::secondary("Cancel").size(ButtonSize::Sm)).clicked() {
                    action = Some(false);
                }
            });
        });
        match action {
            Some(true) => {
                if let Err(error) = self.save() {
                    self.error = Some(error);
                }
            }
            Some(false) => {
                self.draft = None;
                self.error = None;
            }
            None => {}
        }
    }

    fn tester(&mut self, ui: &mut Ui, theme: &Theme) {
        let result = test_regex(&self.pattern, &self.sample);
        form::group(ui, theme, "Regex Tester", |g| {
            g.row("Pattern", "", |ui| mono_field(ui, "Pattern", &mut self.pattern, "error: (\\w+)", FIELD_WIDTH));
            g.row("Sample", "", |ui| mono_field(ui, "Sample", &mut self.sample, "error: timeout", FIELD_WIDTH));
            match &result {
                TestResult::Empty => {}
                TestResult::Invalid(error) => g.row("Result", "", |ui| status(ui, theme, false, error)),
                TestResult::NoMatch => g.row("Result", "", |ui| status(ui, theme, false, "No match")),
                TestResult::Match(groups) => {
                    for (i, group) in groups.iter().enumerate() {
                        g.row(&format!("${i}"), "", |ui| {
                            ui.label(form::SECONDARY.rich(group.as_str()).color(theme.text));
                        });
                    }
                }
            }
        });
    }
}

/// The label the kind picker shows.
fn action_label(kind: ActionKind) -> &'static str {
    match kind {
        ActionKind::Notify => "Notify",
        ActionKind::MarkTab => "Mark Tab",
        ActionKind::Run => "Run Command",
        ActionKind::SendText => "Send Text",
        ActionKind::OpenLink => "Open Link",
    }
}

/// Moves the action at `index` by `delta` places; false when it cannot move.
fn move_action(actions: &mut [DraftAction], index: usize, delta: isize) -> bool {
    let Some(target) = index.checked_add_signed(delta).filter(|t| *t < actions.len() && index < actions.len()) else {
        return false;
    };
    actions.swap(index, target);
    true
}

/// One block of rows per action, then an "Add Action" button.
fn actions_editor(g: &mut form::Group, draft: &mut RuleDraft, theme: &Theme) {
    let count = draft.actions.len();
    let mut remove = None;
    let mut shift = None;
    for (i, action) in draft.actions.iter_mut().enumerate() {
        g.row(&format!("Action {}", i + 1), "", |ui| {
            ui.horizontal(|ui| {
                match action.kind {
                    Some(mut kind) => {
                        let options = ActionKind::ALL.map(|k| (k, action_label(k).to_string()));
                        let select =
                            Select::new(("boo.settings.rules.action", i), &mut kind).options(options).width(150.0);
                        if ui.add(select).changed() {
                            action.kind = Some(kind);
                        }
                    }
                    None => {
                        ui.label(form::SECONDARY.rich("Custom action").color(theme.text_secondary));
                    }
                }
                let up = Button::icon_only(Icon::ArrowUp).size(ButtonSize::Sm).tooltip("Move Up").enabled(i > 0);
                if ui.add(up).clicked() {
                    shift = Some((i, -1));
                }
                let down =
                    Button::icon_only(Icon::ArrowDown).size(ButtonSize::Sm).tooltip("Move Down").enabled(i + 1 < count);
                if ui.add(down).clicked() {
                    shift = Some((i, 1));
                }
                if ui.add(Button::icon_only(Icon::Trash).size(ButtonSize::Sm).tooltip("Remove")).clicked() {
                    remove = Some(i);
                }
            });
        });
        match action.kind {
            Some(ActionKind::Notify) => {
                g.row("Title", "", |ui| {
                    text_field(ui, &format!("Action {} title", i + 1), &mut action.title, "", FIELD_WIDTH)
                });
                g.row("Body", "", |ui| {
                    text_field(ui, &format!("Action {} body", i + 1), &mut action.text, "", FIELD_WIDTH)
                });
            }
            Some(kind @ (ActionKind::Run | ActionKind::SendText | ActionKind::OpenLink)) => {
                let (label, hint) = match kind {
                    ActionKind::Run => ("Command", "make test"),
                    ActionKind::SendText => ("Text", "yes"),
                    _ => ("Link", "https://"),
                };
                g.row(label, "", |ui| {
                    mono_field(ui, &format!("Action {} {label}", i + 1), &mut action.text, hint, FIELD_WIDTH)
                });
            }
            Some(ActionKind::MarkTab) | None => {}
        }
    }
    if let Some((i, delta)) = shift {
        move_action(&mut draft.actions, i, delta);
    }
    if let Some(i) = remove {
        draft.actions.remove(i);
    }
    g.block(|ui| {
        if ui.add(Button::secondary("Add Action").size(ButtonSize::Sm).icon(Icon::Plus)).clicked() {
            draft.actions.push(DraftAction::new(ActionKind::Notify));
        }
    });
}

/// The rule's id, else its place in the file.
fn title(rule: &Map<String, Value>, index: usize) -> String {
    rule.get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("Rule {}", index + 1), str::to_string)
}

fn rule_menu(index: usize, count: usize, enabled: bool) -> ActionMenu<Action> {
    let item = |label: &str, icon: Icon| MenuItem::new("", label).icon(icon);
    let mut menu = ActionMenu::new();
    menu.add(item("Edit\u{2026}", Icon::Pencil), Action::Edit(index));
    menu.add(item(if enabled { "Turn Off" } else { "Turn On" }, Icon::CircleCheck), Action::Toggle(index));
    if index > 0 {
        menu.add(item("Move Up", Icon::ArrowUp), Action::Move(index, -1));
    }
    if index + 1 < count {
        menu.add(item("Move Down", Icon::ArrowDown), Action::Move(index, 1));
    }
    menu.separator();
    menu.add(item("Delete\u{2026}", Icon::Trash).destructive(), Action::Delete(index));
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("boo-rules-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(boo_dir(&home)).unwrap();
        home
    }

    #[test]
    fn reset_approvals_deletes_the_approvals_file() {
        let home = home("approvals");
        let mut page = Page::default();
        page.load(&home);
        let approvals = boo_dir(&home).join(APPROVALS_FILE);
        std::fs::write(&approvals, "[\"abc\"]").unwrap();
        page.reset_approvals();
        assert!(!approvals.exists());
        page.reset_approvals();
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn actions_move_within_bounds() {
        let mut actions: Vec<DraftAction> =
            [ActionKind::Notify, ActionKind::Run, ActionKind::MarkTab].map(DraftAction::new).into();
        assert!(!move_action(&mut actions, 0, -1));
        assert!(!move_action(&mut actions, 2, 1));
        assert!(!move_action(&mut actions, 5, -1));
        assert!(move_action(&mut actions, 0, 1));
        let kinds: Vec<_> = actions.iter().map(|a| a.kind).collect();
        assert_eq!(kinds, [Some(ActionKind::Run), Some(ActionKind::Notify), Some(ActionKind::MarkTab)]);
    }

    #[test]
    fn regex_tester_reports_captures() {
        assert_eq!(test_regex("", "x"), TestResult::Empty);
        assert_eq!(test_regex("a(b", "x").clone(), test_regex("a(b", "y"));
        assert!(matches!(test_regex("a(b", "x"), TestResult::Invalid(_)));
        assert_eq!(test_regex("z", "abc"), TestResult::NoMatch);
        assert_eq!(
            test_regex("error: (\\w+)", "error: timeout"),
            TestResult::Match(vec!["error: timeout".into(), "timeout".into()])
        );
    }

    #[test]
    fn rules_are_added_moved_toggled_and_deleted() {
        let home = home("edit");
        std::fs::write(boo_dir(&home).join("profiles.json"), r#"{"profiles":[{"name":"Prod"}]}"#).unwrap();
        let mut page = Page::default();
        page.load(&home);
        assert!(page.rules().is_empty());
        page.add();
        if let Some((_, draft)) = page.draft.as_mut() {
            draft.conditions.insert("host".into(), "*.prod".into());
        }
        assert_eq!(page.save(), Err("Choose a profile.".into()));
        page.draft.as_mut().unwrap().1.profile = "Prod".into();
        page.save().unwrap();
        page.add();
        page.draft.as_mut().unwrap().1.profile = "Prod".into();
        page.draft.as_mut().unwrap().1.conditions.insert("cwd".into(), "~/w".into());
        page.save().unwrap();
        assert_eq!(page.rules().len(), 2);
        assert_eq!(page.rules()[1]["id"], "rule 2");

        page.run(Action::Move(1, -1)).unwrap();
        page.run(Action::Toggle(0)).unwrap();
        let mut reloaded = Page::default();
        reloaded.load(&home);
        assert_eq!(reloaded.rules()[0]["id"], "rule 2");
        assert_eq!(reloaded.rules()[0]["enabled"], false);
        assert!(reloaded.problems.is_empty(), "{:?}", reloaded.problems);

        reloaded.delete(0).unwrap();
        assert_eq!(reloaded.rules().len(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn duplicate_names_and_unknown_profiles_are_reported() {
        let home = home("problems");
        std::fs::write(file(&home), r#"{"rules":[{"id":"a","when":{"host":"x"},"then":{"profile":"Gone"}}]}"#).unwrap();
        let mut page = Page::default();
        page.load(&home);
        assert_eq!(page.problems.len(), 1);
        page.add();
        page.draft.as_mut().unwrap().1.id = "a".into();
        page.draft.as_mut().unwrap().1.profile = "Gone".into();
        assert!(page.save().unwrap_err().contains("already exists"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn menus_offer_only_possible_moves() {
        let (_, actions) = rule_menu(0, 1, true).finish();
        assert!(!actions.iter().any(|a| matches!(a, Action::Move(..))));
        let (_, actions) = rule_menu(1, 3, false).finish();
        assert!(actions.contains(&Action::Move(1, -1)) && actions.contains(&Action::Move(1, 1)));
    }
}
