use super::super::Catalog;
use super::*;

/// A project folder in a fresh temp folder, removed on drop.
struct Dir {
    root: PathBuf,
}

impl Dir {
    fn new(test: &str) -> Dir {
        let root = std::env::temp_dir().join(format!("boo-catalog-write-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Dir { root }
    }

    fn write(&self, rel: &str, text: &str) -> PathBuf {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn load(&self) -> Catalog {
        Catalog::load(&self.root, None)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn crew(dir: &Dir, name: &str) -> CrewDef {
    dir.load().crews.into_iter().find(|crew| crew.name == name).expect("crew")
}

fn agent(dir: &Dir, name: &str) -> AgentDef {
    dir.load().agents.into_iter().find(|agent| agent.name == name).expect("agent")
}

fn opened(path: &Path, name: &str) -> Opened {
    Opened::read(path, name).unwrap()
}

const CREW: &str = "---
# the app crew
name: app
description: Builds the app.
lead: planner
members:
  - coder
  - reviewer
---

House rules.
";

const CLAUDE_AGENT: &str = "---
name: reviewer
description: Reviews diffs.
tools: Read, Grep
model: sonnet
---
You review.
";

#[test]
fn a_save_without_changes_keeps_every_byte() {
    let dir = Dir::new("same");
    let path = dir.write(".boo/crews/app.md", CREW);
    let app = crew(&dir, "app");
    assert_eq!(app.to_file(Some(&opened(&path, "app"))), CREW);
    let agent_path = dir.write(".claude/agents/reviewer.md", CLAUDE_AGENT);
    let reviewer = agent(&dir, "reviewer");
    assert_eq!(reviewer.to_file(Some(&opened(&agent_path, "reviewer"))), CLAUDE_AGENT);
}

#[test]
fn a_changed_key_is_rewritten_where_it_stands() {
    let dir = Dir::new("changed");
    let path = dir.write(".boo/crews/app.md", CREW);
    let mut app = crew(&dir, "app");
    app.description = "Ships the app.".into();
    app.members.push("tester".into());
    let text = app.to_file(Some(&opened(&path, "app")));
    assert_eq!(
        text,
        "---
# the app crew
name: app
description: Ships the app.
lead: planner
members:
  - coder
  - reviewer
  - tester
---

House rules.
"
    );
}

#[test]
fn a_saved_crew_loads_back_the_same() {
    let dir = Dir::new("roundtrip");
    let path = dir.write(".boo/crews/app.md", CREW);
    let mut app = crew(&dir, "app");
    app.description = "Line one.\nLine two: with a colon.".into();
    app.max_members = Some(4);
    app.body = "New rules.\n\nTwo paragraphs.".into();
    app.save(Some(&opened(&path, "app"))).unwrap();
    assert_eq!(crew(&dir, "app"), app);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("description: |\n  Line one.\n  Line two: with a colon.\n"), "{text}");
    assert!(text.ends_with("---\nNew rules.\n\nTwo paragraphs.\n"), "{text}");
}

#[test]
fn a_claude_agent_gets_a_boo_block_and_keeps_its_own_keys() {
    let dir = Dir::new("claude");
    let path = dir.write(".claude/agents/reviewer.md", CLAUDE_AGENT);
    let mut reviewer = agent(&dir, "reviewer");
    reviewer.agent = Some("codex".into());
    reviewer.writes = vec!["docs/**".into()];
    reviewer.save(Some(&opened(&path, "reviewer"))).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        text,
        "---
name: reviewer
description: Reviews diffs.
tools: Read, Grep
model: sonnet
boo:
  agent: codex
  writes: [docs/**]
---
You review.
"
    );
    assert_eq!(agent(&dir, "reviewer"), reviewer);

    // Clearing Boo's keys drops the empty block again.
    reviewer.agent = None;
    reviewer.writes.clear();
    reviewer.save(Some(&opened(&path, "reviewer"))).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), CLAUDE_AGENT);
}

#[test]
fn a_new_key_goes_before_the_boo_block() {
    let text = "---\nname: coder\nboo:\n  agent: claude\n---\nBody\n";
    let patched = patch_front(text, &[("model", Some(FrontValue::Text("opus".into())))]);
    assert_eq!(patched, "---\nname: coder\nmodel: opus\nboo:\n  agent: claude\n---\nBody\n");
}

#[test]
fn a_list_keeps_its_style() {
    let block = "---\nmembers:\n  - a\n---\n";
    let inline = "---\nmembers: [a]\n---\n";
    let value = Some(FrontValue::List(vec!["a".into(), "b".into()]));
    assert_eq!(patch_front(block, &[("members", value.clone())]), "---\nmembers:\n  - a\n  - b\n---\n");
    assert_eq!(patch_front(inline, &[("members", value)]), "---\nmembers: [a, b]\n---\n");
}

#[test]
fn a_file_without_frontmatter_gets_one() {
    let patched = patch_front("Just a prompt.\n", &[("name", Some(FrontValue::Text("coder".into())))]);
    assert_eq!(patched, "---\nname: coder\n---\nJust a prompt.\n");
}

#[test]
fn special_values_are_quoted() {
    let value = |text: &str| patch_front("---\n---\n", &[("description", Some(FrontValue::Text(text.into())))]);
    assert_eq!(value("Plain text."), "---\ndescription: Plain text.\n---\n");
    assert_eq!(value("Note: this"), "---\ndescription: \"Note: this\"\n---\n");
    assert_eq!(value("yes"), "---\ndescription: \"yes\"\n---\n");
    assert_eq!(value("say \"hi\""), "---\ndescription: say \"hi\"\n---\n");
    assert_eq!(value("- \"hi\""), "---\ndescription: '- \"hi\"'\n---\n");
}

#[test]
fn a_new_crew_is_written_whole() {
    let dir = Dir::new("new");
    let path = crew_dir(Scope::Project, &dir.root, None).unwrap().join("web.md");
    let web = CrewDef {
        name: "web".into(),
        description: "Builds the site.".into(),
        lead: "planner".into(),
        members: vec!["coder".into()],
        max_members: None,
        body: "Rules.".into(),
        path: path.clone(),
        scope: Scope::Project,
    };
    assert_eq!(web.save(None).unwrap(), path);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "---\nname: web\ndescription: Builds the site.\nlead: planner\nmembers: [coder]\n---\nRules.\n"
    );
    assert_eq!(crew(&dir, "web"), web);
    // A second crew of that name does not overwrite it.
    let error = web.save(None).unwrap_err();
    assert!(error.ends_with("already exists"), "{error}");
}

#[test]
fn a_rename_moves_a_file_named_after_it() {
    let dir = Dir::new("rename");
    let path = dir.write(".boo/crews/app.md", CREW);
    let mut app = crew(&dir, "app");
    app.name = "web".into();
    let moved = app.save(Some(&opened(&path, "app"))).unwrap();
    assert_eq!(moved, dir.root.join(".boo/crews/web.md"));
    assert!(!path.exists());
    assert_eq!(crew(&dir, "web").path, moved);
}

#[test]
fn a_rename_keeps_the_path_of_other_files() {
    let dir = Dir::new("keep");
    // Its own file name.
    let path = dir.write(".boo/crews/main.md", CREW);
    let mut app = crew(&dir, "app");
    app.name = "web".into();
    assert_eq!(app.save(Some(&opened(&path, "app"))).unwrap(), path);
    // Another tool's folder.
    let claude = dir.write(".claude/agents/reviewer.md", CLAUDE_AGENT);
    let mut reviewer = agent(&dir, "reviewer");
    reviewer.name = "checker".into();
    assert_eq!(reviewer.save(Some(&opened(&claude, "reviewer"))).unwrap(), claude);
    assert_eq!(agent(&dir, "checker").path, claude);
}

#[test]
fn a_rename_refuses_a_taken_name() {
    let dir = Dir::new("taken");
    let path = dir.write(".boo/crews/app.md", CREW);
    dir.write(".boo/crews/web.md", "---\nlead: planner\n---\n");
    let mut app = crew(&dir, "app");
    app.name = "web".into();
    let error = app.save(Some(&opened(&path, "app"))).unwrap_err();
    assert!(error.ends_with("already exists"), "{error}");
    assert!(path.exists());
}

#[test]
fn save_refuses_a_file_changed_on_disk() {
    let dir = Dir::new("disk");
    let path = dir.write(".boo/crews/app.md", CREW);
    let read = opened(&path, "app");
    std::fs::write(&path, CREW.replace("Builds", "Makes")).unwrap();
    let app = crew(&dir, "app");
    assert_eq!(app.save(Some(&read)).unwrap_err(), CHANGED_ON_DISK);
}

#[test]
fn rename_member_patches_the_crews_that_name_it() {
    let dir = Dir::new("member");
    let app = dir.write(".boo/crews/app.md", CREW);
    let other = dir.write(".boo/crews/other.md", "---\nlead: coder\nmembers: [tester]\n---\n");
    let crews = dir.load().crews;
    let changed = rename_member(&crews, "reviewer", "checker").unwrap();
    assert_eq!(changed, vec![app.clone()]);
    assert_eq!(std::fs::read_to_string(&app).unwrap(), CREW.replace("  - reviewer", "  - checker"));
    let changed = rename_member(&dir.load().crews, "planner", "boss").unwrap();
    assert_eq!(changed, vec![app.clone()]);
    assert_eq!(crew(&dir, "app").lead, "boss");
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "---\nlead: coder\nmembers: [tester]\n---\n");
}

#[test]
fn names_are_lowercase_words() {
    for good in ["coder", "code-review", "agent2"] {
        assert!(check_name(good).is_ok(), "{good}");
    }
    for bad in ["", "Coder", "code review", "-x", "a/b", "ä"] {
        assert!(check_name(bad).is_err(), "{bad}");
    }
}

#[test]
fn folders_for_new_files() {
    let root = Path::new("/p");
    let boo = Path::new("/h/.boo");
    assert_eq!(crew_dir(Scope::Project, root, Some(boo)), Some(root.join(".boo/crews")));
    assert_eq!(crew_dir(Scope::Global, root, Some(boo)), Some(boo.join("crews")));
    assert_eq!(crew_dir(Scope::Global, root, None), None);
    assert_eq!(agent_dir(Scope::Project, root, None), Some(root.join(".boo/agents")));
    assert_eq!(agent_dir(Scope::Global, root, Some(boo)), Some(boo.join("agents")));
    assert_eq!(shared_with(Path::new("/p/.claude/agents/a.md")), Some("Claude Code"));
    assert_eq!(shared_with(Path::new("/p/.opencode/agent/a.md")), Some("OpenCode"));
    assert_eq!(shared_with(Path::new("/h/.config/opencode/agents/a.md")), Some("OpenCode"));
    assert_eq!(shared_with(Path::new("/p/.github/agents/a.agent.md")), Some("GitHub Copilot"));
    assert_eq!(shared_with(Path::new("/p/.boo/agents/a.md")), None);
}
