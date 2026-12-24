use super::*;

/// A project folder and a `~/.boo` in a fresh temp folder, removed on drop.
struct Dir {
    root: PathBuf,
}

impl Dir {
    fn new(test: &str) -> Dir {
        let root = std::env::temp_dir().join(format!("boo-crew-edit-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("project/.git")).unwrap();
        Dir { root }
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn boo(&self) -> PathBuf {
        self.root.join("home/.boo")
    }

    fn write(&self, path: PathBuf, text: &str) -> PathBuf {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn agent(&self, name: &str) -> PathBuf {
        let text = format!("---\nname: {name}\ndescription: The {name}.\n---\nYou are {name}.\n");
        self.write(self.project().join(format!(".boo/agents/{name}.md")), &text)
    }

    fn form(&self, target: &Target) -> Form {
        Form::load(target, Some(self.project()), Some(self.boo()), vec![AgentKind::ClaudeCode], Vec::new())
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const APP: &str = "---
name: app
description: Builds the app.
lead: planner
members: [planner, coder, tester]
max_members: 2
---
Keep it small.
";

#[test]
fn the_form_fills_from_a_crew_file() {
    let dir = Dir::new("fill");
    for name in ["planner", "coder"] {
        dir.agent(name);
    }
    let path = dir.write(dir.project().join(".boo/crews/app.md"), APP);
    let form = dir.form(&Target::File(path.clone()));
    assert_eq!(form.error, None);
    assert_eq!(form.title(), EDIT_TITLE);
    assert_eq!((form.name.as_str(), form.description.as_str()), ("app", "Builds the app."));
    assert_eq!(form.lead.as_deref(), Some("planner"));
    assert_eq!(form.members, ["coder", "tester"]);
    assert_eq!(form.max_members, Some(2));
    assert_eq!(form.rules, "Keep it small.");
    assert_eq!(form.path(), Some(path));
    assert_eq!(form.problem("tester").as_deref(), Some("No agent file"));
    assert_eq!(form.problem("coder"), None);
}

#[test]
fn a_copy_is_a_new_crew_under_another_name() {
    let dir = Dir::new("copy");
    let path = dir.write(dir.project().join(".boo/crews/app.md"), APP);
    let form = dir.form(&Target::Copy(path));
    assert_eq!(form.title(), NEW_TITLE);
    assert_eq!(form.name, "app-copy");
    assert_eq!(form.path(), Some(dir.project().join(".boo/crews/app-copy.md")));
}

#[test]
fn save_writes_the_lead_and_the_members() {
    let dir = Dir::new("save");
    for name in ["planner", "coder", "tester"] {
        dir.agent(name);
    }
    let mut form = dir.form(&Target::New);
    form.name = "web".into();
    assert_eq!(form.save(), Err("Add an agent to lead the crew.".into()));
    form.toggle("planner", true);
    form.toggle("coder", true);
    form.toggle("tester", true);
    form.toggle("tester", false);
    let path = form.save().unwrap();
    assert_eq!(path, dir.project().join(".boo/crews/web.md"));
    let (crew, _) = read_crew(&path, Scope::Project).unwrap();
    assert_eq!(crew.lead, "planner");
    // The lead is never listed twice.
    assert_eq!(crew.members, ["coder"]);
}

#[test]
fn an_installed_cli_becomes_an_agent_file_and_a_member() {
    let dir = Dir::new("harness");
    dir.agent("planner");
    dir.agent("claude");
    let mut form = dir.form(&Target::New);
    form.name = "web".into();
    form.lead = Some("planner".into());
    form.add("claude", Some(AgentKind::ClaudeCode));
    assert_eq!(form.added[0].name, "claude-2");
    form.add("claude", Some(AgentKind::ClaudeCode));
    assert_eq!(form.added[1].name, "claude-3");
    form.added.pop();
    form.save().unwrap();
    let agent = std::fs::read_to_string(dir.project().join(".boo/agents/claude-2.md")).unwrap();
    assert!(agent.contains("agent: claude"), "{agent}");
    let (crew, _) = read_crew(&dir.project().join(".boo/crews/web.md"), Scope::Project).unwrap();
    assert_eq!(crew.members, ["claude-2"]);

    // Its file exists now, so the new member is an agent file member.
    assert!(form.added.is_empty());
    assert_eq!(form.members, ["claude-2"]);
}

#[test]
fn a_new_member_must_not_take_a_name() {
    let dir = Dir::new("taken");
    dir.agent("planner");
    let mut form = dir.form(&Target::New);
    form.name = "web".into();
    form.lead = Some("planner".into());
    form.add("x", None);
    form.added[0].name = "planner".into();
    assert!(form.save().unwrap_err().contains("exists already"));
    form.added[0].name = "Bad Name".into();
    assert!(form.save().is_err());
    assert!(!dir.project().join(".boo/crews/web.md").exists());
}

#[test]
fn a_global_crew_warns_about_project_agents() {
    let dir = Dir::new("global");
    dir.agent("planner");
    let mut form = dir.form(&Target::New);
    form.name = "web".into();
    form.lead = Some("planner".into());
    form.scope = Some(Scope::Global);
    assert_eq!(form.path(), Some(dir.boo().join("crews/web.md")));
    assert!(form.problem("planner").unwrap().contains("other projects lack it"));
}

#[test]
fn running_agents_get_a_name_from_their_task() {
    assert_eq!(slug("Fix the Login bug!"), "fix-the-login-bug");
    assert_eq!(slug("  "), "");
    assert_eq!(slug("Car textures and track billboards for the night circuit"), "car-textures-and-track");
    assert_eq!(slug(&"a".repeat(50)).len(), SLUG_MAX);
}

#[test]
fn a_crew_without_a_name_has_no_file_yet() {
    let dir = Dir::new("nameless");
    let mut form = dir.form(&Target::New);
    assert_eq!(form.path(), None);
    assert_eq!(form.save(), Err("Name the crew.".into()));
}

#[test]
fn the_first_one_in_the_team_leads() {
    let dir = Dir::new("lead");
    for name in ["coder", "tester"] {
        dir.agent(name);
    }
    let mut form = dir.form(&Target::New);
    form.toggle("coder", true);
    form.toggle("tester", true);
    form.add("claude", Some(AgentKind::ClaudeCode));
    let (coder, tester) = (Member::Named("coder".into()), Member::Named("tester".into()));
    assert_eq!(form.team(), [coder.clone(), tester.clone(), Member::New(0)]);
    assert!(form.leads(&coder));

    // A new member can lead, and keeps leading under another name.
    form.make_lead(&Member::New(0));
    form.added[0].name = "boss".into();
    assert_eq!(form.lead_name().as_deref(), Some("boss"));
    assert_eq!(form.team(), [Member::New(0), coder.clone(), tester.clone()]);

    // The next one leads when the lead goes.
    form.remove(&Member::New(0));
    assert_eq!(form.team(), [coder.clone(), tester.clone()]);
    assert!(form.leads(&coder));
    form.remove(&coder);
    form.remove(&tester);
    assert_eq!((form.team(), form.lead_name()), (Vec::new(), None));
}

#[test]
fn a_new_lead_leads_the_saved_crew() {
    let dir = Dir::new("newlead");
    dir.agent("coder");
    let mut form = dir.form(&Target::New);
    form.name = "web".into();
    form.add("claude", Some(AgentKind::ClaudeCode));
    form.toggle("coder", true);
    let (crew, _) = read_crew(&form.save().unwrap(), Scope::Project).unwrap();
    assert_eq!((crew.lead.as_str(), crew.members), ("claude", vec!["coder".to_string()]));
    assert_eq!(form.team(), [Member::Named("claude".into()), Member::Named("coder".into())]);
}

#[test]
fn a_member_without_a_file_gets_one() {
    let dir = Dir::new("create");
    dir.agent("planner");
    let path = dir.write(dir.project().join(".boo/crews/app.md"), APP);
    let mut form = dir.form(&Target::File(path));
    form.create("tester");
    assert_eq!(form.added[0].name, "tester");
    form.save().unwrap();
    assert!(dir.project().join(".boo/agents/tester.md").exists());
    assert_eq!(form.problem("tester"), None);
}

#[test]
fn a_failed_save_can_be_tried_again() {
    let dir = Dir::new("again");
    let path = dir.write(dir.project().join(".boo/crews/web.md"), APP);
    let mut form = dir.form(&Target::New);
    form.name = "web".into();
    form.add("claude", Some(AgentKind::ClaudeCode));
    assert!(form.save().is_err(), "the crew file exists");
    std::fs::remove_file(path).unwrap();
    // The agent file from the first try is no obstacle.
    form.save().unwrap();
}

#[test]
fn everyone_who_can_join_is_listed_once() {
    let dir = Dir::new("candidates");
    dir.agent("coder");
    let mut form = dir.form(&Target::New);
    let running = |name: &str| (name.to_string(), AgentKind::Codex);
    form.running = vec![running("fix-login"), running("fix-login"), running("coder")];
    let names = |form: &Form| form.candidates().into_iter().map(|one| one.name).collect::<Vec<_>>();
    assert_eq!(names(&form), ["coder", "fix-login", "Claude Code"]);
    for candidate in form.candidates() {
        form.join(&candidate);
    }
    // A CLI can join again, as another new agent.
    assert_eq!(names(&form), ["Claude Code"]);
    assert_eq!(form.lead_name().as_deref(), Some("coder"));
    assert_eq!(form.added.iter().map(|new| new.name.as_str()).collect::<Vec<_>>(), ["fix-login", "claude"]);
}

#[test]
fn agent_files_of_other_tools_can_join() {
    let dir = Dir::new("home-agents");
    let home = dir.root.join("home");
    dir.agent("coder");
    dir.write(home.join(".claude/agents/reviewer.md"), "---\nname: reviewer\nmodel: opus\n---\nYou review.\n");
    dir.write(home.join(".claude/agents/coder.md"), "---\nname: coder\n---\nYou code.\n");
    dir.write(home.join(".config/opencode/agents/scout.md"), "---\ndescription: Looks around.\n---\nYou look.\n");
    let mut form = dir.form(&Target::New);
    form.scope = Some(Scope::Global);
    let found: Vec<_> = form.candidates().into_iter().map(|one| (one.name, one.source, one.mark)).collect();
    let row = |name: &str, source, mark: &str| (name.to_string(), source, mark.to_string());
    let expected = [
        row("coder", "", ""),
        row("reviewer", "~/.claude", "claude"),
        row("scout", "~/.config/opencode", ""),
        row("Claude Code", "", "claude"),
    ];
    assert_eq!(found, expected);
    assert_eq!(form.problem("reviewer"), None, "every project sees it");

    form.filter = "OPENCODE looks".into();
    assert_eq!(form.filtered().into_iter().map(|one| one.name).collect::<Vec<_>>(), ["scout"]);

    form.scope = Some(Scope::Project);
    // With the separators of the system the test runs on.
    let native = |parts: &[&str]| parts.iter().collect::<std::path::PathBuf>().display().to_string();
    let by = native(&[".boo", "agents", "coder.md"]);
    let hidden = native(&["~", ".claude", "agents", "coder.md"]);
    assert_eq!(form.problem("coder"), Some(format!("{by} hides {hidden}")));
}

#[test]
fn a_tooltip_cuts_a_long_description() {
    assert_eq!(brief("Reviews diffs."), "Reviews diffs.");
    let long = brief(&"\u{fc}ber ".repeat(500));
    assert!(long.chars().count() <= HOVER_CHARS + 1 && long.ends_with('\u{2026}'), "{long}");
}
