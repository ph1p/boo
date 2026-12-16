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
    assert_eq!(form.problems(), ["tester has no agent file."]);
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
    assert_eq!(form.save(), Err("Pick a lead.".into()));
    form.lead = Some("planner".into());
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

    // Once its file exists, the new member is an agent file member.
    form.read_agents();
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
    assert_eq!(form.problems().len(), 1);
    assert!(form.problems()[0].contains("other projects lack it"));
}

#[test]
fn running_agents_get_a_name_from_their_task() {
    assert_eq!(slug("Fix the Login bug!"), "fix-the-login-bug");
    assert_eq!(slug("  "), "");
}
