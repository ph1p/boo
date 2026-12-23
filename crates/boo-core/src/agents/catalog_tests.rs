use super::*;

/// A project folder and a `~/.boo` in a fresh temp folder, removed on drop.
struct Dirs {
    root: PathBuf,
}

impl Dirs {
    fn new(test: &str) -> Dirs {
        let root = std::env::temp_dir().join(format!("boo-catalog-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Dirs { root }
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn boo(&self) -> PathBuf {
        self.root.join("home/.boo")
    }

    fn write(&self, path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn load(&self) -> Catalog {
        Catalog::load(&self.project(), Some(&self.boo()))
    }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const CREW: &str = "---
name: app
description: Builds small features.
lead: po
members: [designer, developer, reviewer]
max_members: 3
---
One checkout, no branches.
";

const DEVELOPER: &str = "---
name: developer
description: Builds the feature.
tools: Read, Edit
model: sonnet
boo:
  agent: claude
  writes: [\"src/**\", 'tests/**']
---
You are the developer.
";

#[test]
fn crew_and_agent_files_parse() {
    let dirs = Dirs::new("parse");
    dirs.write(dirs.project().join(".boo/crews/app.md"), CREW);
    dirs.write(dirs.project().join(".boo/agents/developer.md"), DEVELOPER);
    let catalog = dirs.load();
    let crew = catalog.crew("app").expect("crew");
    assert_eq!(crew.lead, "po");
    assert_eq!(crew.members, ["designer", "developer", "reviewer"]);
    assert_eq!(crew.max_members, Some(3));
    assert_eq!(crew.body, "One checkout, no branches.");
    assert_eq!(crew.scope, Scope::Project);
    let developer = catalog.agent("developer").expect("agent");
    assert_eq!(developer.agent.as_deref(), Some("claude"));
    assert_eq!(developer.model.as_deref(), Some("sonnet"));
    assert_eq!(developer.writes, ["src/**", "tests/**"]);
    assert_eq!(developer.body, "You are the developer.");
    assert_eq!(catalog.missing(crew), ["po", "designer", "reviewer"]);
}

#[test]
fn block_lists_and_the_file_name_work_too() {
    let dirs = Dirs::new("block");
    dirs.write(
        dirs.project().join(".boo/crews/docs.md"),
        "---\nlead: writer\nmembers:\n  - writer\n  - editor\nboo:\n  note: ignored\n---\n",
    );
    dirs.write(
        dirs.project().join(".claude/agents/writer.md"),
        "---\ndescription: Writes.\nboo:\n  writes:\n    - docs/**\n---\nWrite.",
    );
    let catalog = dirs.load();
    let crew = catalog.crew("docs").expect("named after the file");
    assert_eq!(crew.members, ["editor"], "the lead is not its own member");
    assert_eq!(catalog.agent("writer").unwrap().writes, ["docs/**"]);
}

#[test]
fn text_blocks_keep_their_lines() {
    let text = "---
name: reviewer
description: |
  Reviews the change.

  Use it after every step.
summary: >-
  One line
  folded.

  Next paragraph.
boo:
  agent: codex
model: opus
---
Review.";
    let (front, body) = split(text).unwrap();
    assert_eq!(front.text("description").as_deref(), Some("Reviews the change.\n\nUse it after every step."));
    assert_eq!(front.text("summary").as_deref(), Some("One line folded.\nNext paragraph."));
    assert_eq!(front.text("boo.agent").as_deref(), Some("codex"), "the block ends at the next key");
    assert_eq!(front.text("model").as_deref(), Some("opus"));
    assert_eq!(body, "Review.");
}

#[test]
fn the_project_wins_and_the_hidden_file_is_listed() {
    let dirs = Dirs::new("shadow");
    dirs.write(dirs.boo().join("crews/app.md"), "---\nname: app\nlead: global-lead\n---\n");
    dirs.write(dirs.boo().join("crews/ops.md"), "---\nlead: sre\n---\n");
    dirs.write(dirs.project().join(".boo/crews/app.md"), CREW);
    dirs.write(dirs.project().join(".claude/agents/developer.md"), "---\nname: developer\nmodel: opus\n---\n");
    dirs.write(dirs.project().join(".boo/agents/developer.md"), DEVELOPER);
    dirs.write(dirs.boo().join("agents/sre.md"), "---\nname: sre\n---\nKeep it up.");
    let catalog = dirs.load();
    assert_eq!(catalog.crews.iter().map(|crew| crew.name.as_str()).collect::<Vec<_>>(), ["app", "ops"]);
    assert_eq!(catalog.crew("app").unwrap().lead, "po");
    assert_eq!(catalog.crew("ops").unwrap().scope, Scope::Global);
    assert_eq!(catalog.agent("developer").unwrap().model.as_deref(), Some("sonnet"), ".boo before .claude");
    assert_eq!(catalog.agent("sre").unwrap().scope, Scope::Global);
    let hidden: Vec<(&str, &str)> = catalog.shadowed.iter().map(|shadow| (shadow.kind, shadow.name.as_str())).collect();
    assert_eq!(hidden, [("crew", "app"), ("agent", "developer")]);
    assert_eq!(catalog.shadowed[1].by, dirs.project().join(".boo/agents/developer.md"));
}

#[test]
fn broken_files_are_problems_not_errors() {
    let dirs = Dirs::new("broken");
    dirs.write(dirs.project().join(".boo/crews/nolead.md"), "---\nname: nolead\n---\n");
    dirs.write(dirs.project().join(".boo/crews/open.md"), "---\nlead: po\n");
    dirs.write(dirs.project().join(".boo/crews/bare.md"), "just text");
    dirs.write(dirs.project().join(".boo/crews/count.md"), "---\nlead: po\nmax_members: many\n---\n");
    dirs.write(dirs.project().join(".boo/crews/notes.txt"), "not markdown");
    let catalog = dirs.load();
    assert!(catalog.crews.is_empty());
    let errors: Vec<String> = catalog.problems.iter().map(|(_, error)| error.clone()).collect();
    assert_eq!(errors.len(), 4, "{errors:?}");
    assert!(errors.iter().any(|error| error.contains("no lead")));
    assert!(errors.iter().any(|error| error.contains("max_members")));
}

#[test]
fn no_folders_is_an_empty_catalog() {
    let dirs = Dirs::new("empty");
    assert_eq!(dirs.load(), Catalog::default());
    assert_eq!(Catalog::load(&dirs.project(), None), Catalog::default());
}

#[test]
fn the_reply_lists_crews_agents_and_shadows() {
    let dirs = Dirs::new("json");
    dirs.write(dirs.project().join(".boo/crews/app.md"), CREW);
    dirs.write(dirs.project().join(".boo/agents/developer.md"), DEVELOPER);
    let reply = dirs.load().to_json();
    assert_eq!(reply["crews"][0]["name"], "app");
    assert_eq!(reply["crews"][0]["scope"], "project");
    assert_eq!(reply["crews"][0]["missing"], json!(["po", "designer", "reviewer"]));
    assert_eq!(reply["agents"][0]["agent"], "claude");
    assert_eq!(reply["shadowed"], json!([]));
}

#[test]
fn the_lead_prompt_holds_role_rules_members_and_goal() {
    let dirs = Dirs::new("lead-prompt");
    dirs.write(dirs.project().join(".boo/crews/app.md"), CREW);
    dirs.write(dirs.project().join(".boo/agents/po.md"), "---\ndescription: Plans.\n---\nYou are the product owner.\n");
    dirs.write(dirs.project().join(".boo/agents/developer.md"), DEVELOPER);
    dirs.write(dirs.project().join(".claude/agents/reviewer.md"), "---\ndescription: |\n  Reviews.\n  Strict.\n---\n");
    let catalog = dirs.load();
    let crew = catalog.crew("app").unwrap();

    let prompt = catalog.lead_prompt(crew, 3, Some("Add a priority filter")).unwrap();
    assert!(prompt.starts_with("You lead the crew app in Boo"), "{prompt}");
    assert!(prompt.contains("## Your role (po)\n\nYou are the product owner."), "{prompt}");
    assert!(prompt.contains("## The crew\n\nOne checkout, no branches."), "{prompt}");
    assert!(prompt.contains("- developer: Builds the feature. Runs on claude, sonnet. Cards: `--owner developer`."));
    assert!(prompt.contains("- designer: has no agent file yet"), "{prompt}");
    assert!(prompt.contains("- reviewer: Reviews. Strict. Cards:"), "a text block stays on one line: {prompt}");
    assert!(prompt.contains("at most 3 at a time"), "{prompt}");
    assert!(prompt.ends_with("## Goal\n\nAdd a priority filter"), "{prompt}");

    let without = catalog.lead_prompt(crew, 3, Some("  ")).unwrap();
    assert!(without.ends_with("Ask the user for the goal, then plan it."), "{without}");
}

#[test]
fn a_lead_without_an_agent_file_is_an_error() {
    let dirs = Dirs::new("lead-missing");
    dirs.write(dirs.project().join(".boo/crews/app.md"), CREW);
    let catalog = dirs.load();
    let error = catalog.lead_prompt(catalog.crew("app").unwrap(), 3, None).unwrap_err();
    assert_eq!(error, "crew app: the lead po has no agent file (add .boo/agents/po.md)");
}

#[test]
fn the_project_root_is_the_nearest_folder_with_a_marker() {
    let dirs = Dirs::new("root");
    let project = dirs.project();
    dirs.write(project.join("CLAUDE.md"), "x");
    std::fs::create_dir_all(project.join("src/deep")).unwrap();
    let root = project.to_string_lossy().into_owned();
    assert_eq!(project_root(&project.join("src/deep").to_string_lossy()), root);
    assert_eq!(project_root(&root), root);
}

#[test]
fn agent_files_of_other_tools_in_the_home_folder_are_global() {
    let dirs = Dirs::new("home-tools");
    let home = dirs.root.join("home");
    dirs.write(dirs.project().join(".github/agents/docs.agent.md"), "---\nname: Docs Writer\n---\nWrite.");
    dirs.write(dirs.boo().join("agents/qa.md"), "---\nname: qa\n---\nTest.");
    dirs.write(home.join(".claude/agents/qa.md"), "---\nname: qa\n---\nHidden.");
    dirs.write(home.join(".claude/agents/review.md"), "---\nname: review\nmodel: opus\n---\nReview.");
    dirs.write(home.join(".claude/agents/plan.md"), "---\nname: plan\nmodel: inherit\n---\nPlan.");
    dirs.write(home.join(".claude/agents/README.md"), "Not an agent.");
    dirs.write(home.join(".config/opencode/agents/scout.md"), "---\ndescription: Looks.\n---\nLook.");
    let catalog = dirs.load();
    let names: Vec<(&str, Scope)> = catalog.agents.iter().map(|agent| (agent.name.as_str(), agent.scope)).collect();
    let global = |name| (name, Scope::Global);
    let expected = [("docs", Scope::Project), global("qa"), global("plan"), global("review"), global("scout")];
    assert_eq!(names, expected);
    assert_eq!(catalog.shadowed.len(), 1, "~/.boo wins: {:?}", catalog.shadowed);
    assert_eq!(catalog.problems, []);

    // A model belongs to the tool that owns the file.
    let runs = |name: &str| catalog.agent(name).map(|agent| (agent.harness(), agent.run_model())).unwrap();
    assert_eq!(runs("review"), (Some("claude"), Some("opus")));
    assert_eq!(runs("plan"), (None, None));
    assert_eq!(runs("scout"), (None, None));
}

#[test]
fn the_home_folder_as_the_project_does_not_hide_its_own_files() {
    let dirs = Dirs::new("home-project");
    let home = dirs.root.join("home");
    dirs.write(dirs.boo().join("crews/app.md"), CREW);
    dirs.write(dirs.boo().join("agents/po.md"), "---\nname: po\n---\nPlan.");
    dirs.write(home.join(".claude/agents/developer.md"), DEVELOPER);
    let catalog = Catalog::load(&home, Some(&dirs.boo()));
    assert_eq!(catalog.shadowed, []);
    assert_eq!((catalog.crews.len(), catalog.agents.len()), (1, 2));
    assert!(catalog.agents.iter().all(|agent| agent.scope == Scope::Global));
}
