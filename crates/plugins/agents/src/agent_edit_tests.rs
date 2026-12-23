use super::*;

/// A project folder and a `~/.boo` in a fresh temp folder, removed on drop.
struct Dir {
    root: PathBuf,
}

impl Dir {
    fn new(test: &str) -> Dir {
        let root = std::env::temp_dir().join(format!("boo-agent-edit-{test}-{}", std::process::id()));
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

    fn form(&self, target: &Target) -> Form {
        Form::load(target, Some(self.project()), Some(self.boo()), vec![AgentKind::ClaudeCode])
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const REVIEWER: &str = "---
name: reviewer
description: Reviews diffs.
tools: Read, Grep
boo:
  agent: codex
  writes: [docs/**]
---
You review.
";

#[test]
fn the_form_fills_from_a_file() {
    let dir = Dir::new("fill");
    let path = dir.write(dir.project().join(".claude/agents/reviewer.md"), REVIEWER);
    let form = dir.form(&Target::File(path.clone()));
    assert_eq!(form.error, None);
    assert_eq!(form.title(), EDIT_TITLE);
    assert_eq!((form.name.as_str(), form.description.as_str()), ("reviewer", "Reviews diffs."));
    assert_eq!(form.harness.as_deref(), Some("codex"));
    assert_eq!((form.writes.as_str(), form.prompt.as_str()), ("docs/**", "You review."));
    assert_eq!(form.scope, Some(Scope::Project));
    assert_eq!(form.path(), Some(path));
}

#[test]
fn save_rewrites_only_what_changed() {
    let dir = Dir::new("save");
    let path = dir.write(dir.project().join(".claude/agents/reviewer.md"), REVIEWER);
    let mut form = dir.form(&Target::File(path.clone()));
    form.model = "opus".into();
    form.writes = "docs/**, src/**".into();
    assert_eq!(form.save(false), Ok(Saved::Done(path.clone(), vec![])));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "---
name: reviewer
description: Reviews diffs.
tools: Read, Grep
model: opus
boo:
  agent: codex
  writes: [docs/**, src/**]
---
You review.
"
    );
}

#[test]
fn a_new_agent_goes_in_the_scope_folder() {
    let dir = Dir::new("scope");
    let mut form = dir.form(&Target::New);
    assert_eq!(form.title(), NEW_TITLE);
    form.name = "tester".into();
    form.harness = Some("claude".into());
    form.prompt = "You test.".into();
    let project = dir.project().join(".boo/agents/tester.md");
    assert_eq!(form.path(), Some(project.clone()));
    form.scope = Some(Scope::Global);
    let global = dir.boo().join("agents/tester.md");
    assert_eq!(form.save(false), Ok(Saved::Done(global.clone(), vec![])));
    assert_eq!(std::fs::read_to_string(&global).unwrap(), "---\nname: tester\nboo:\n  agent: claude\n---\nYou test.\n");
    assert!(!project.exists());
}

#[test]
fn a_taken_name_asks_first() {
    let dir = Dir::new("taken");
    let claude = dir.write(dir.project().join(".claude/agents/reviewer.md"), REVIEWER);
    let mut form = dir.form(&Target::New);
    form.name = "reviewer".into();
    assert_eq!(form.save(false), Ok(Saved::Taken(claude)));
    let path = dir.project().join(".boo/agents/reviewer.md");
    assert_eq!(form.save(true), Ok(Saved::Done(path.clone(), vec![])));
    assert!(path.exists());
}

#[test]
fn a_rename_follows_in_project_crews() {
    let dir = Dir::new("rename");
    let path = dir.write(dir.project().join(".boo/agents/qa.md"), "---\nname: qa\n---\nTest.\n");
    let crew = dir.write(dir.project().join(".boo/crews/app.md"), "---\nlead: po\nmembers: [qa]\n---\n");
    let mut form = dir.form(&Target::File(path));
    form.name = "tester".into();
    let moved = dir.project().join(".boo/agents/tester.md");
    assert_eq!(form.save(false), Ok(Saved::Done(moved, vec![crew.clone()])));
    assert_eq!(std::fs::read_to_string(&crew).unwrap(), "---\nlead: po\nmembers: [tester]\n---\n");
}

#[test]
fn harness_choices_keep_an_unknown_value() {
    let dir = Dir::new("harness");
    let mut form = dir.form(&Target::New);
    let options = form.harness_options();
    assert_eq!(options[0], (None, "Default (lead's)".to_string()));
    assert_eq!(options[1], (Some("claude".to_string()), "Claude Code".to_string()));
    assert!(options.iter().any(|(_, label)| label == "Codex (not installed)"), "{options:?}");
    assert_eq!(form.harness_warning(), None);
    form.harness = Some("claud".into());
    assert_eq!(form.harness_options().last(), Some(&(Some("claud".to_string()), "claud".to_string())));
    assert!(form.harness_warning().unwrap().starts_with("Boo knows no agent \"claud\""));
}

#[test]
fn a_remote_terminal_offers_global_only() {
    let form = Form::load(&Target::New, None, Some(PathBuf::from("/h/.boo")), vec![]);
    assert_eq!(form.scope, Some(Scope::Global));
}

#[test]
fn files_in_the_home_folders_of_other_tools_are_global() {
    let boo = Path::new("/h/.boo");
    for path in ["/h/.boo/agents/a.md", "/h/.claude/agents/a.md", "/h/.config/opencode/agent/a.md"] {
        assert_eq!(scope_of(Path::new(path), Some(boo)), Scope::Global, "{path}");
    }
    assert_eq!(scope_of(Path::new("/h/app/.claude/agents/a.md"), Some(boo)), Scope::Project);
}
