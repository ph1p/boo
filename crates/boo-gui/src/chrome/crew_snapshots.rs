//! Pictures of the crew window and the Agents sidebar's Crews section, in
//! Boo Dark and Boo Light. `#[ignore]`d (they need a GPU); see
//! [`super::snapshot`]:
//!
//! ```sh
//! BOO_SNAPSHOT_DIR=/some/dir cargo test -p boo-gui crew_snapshots -- --ignored
//! ```
//!
//! The agent CLIs on this machine and your own global agent files show in them
//! too.

use std::path::{Path, PathBuf};

use boo_plugin::serde_json::json;
use boo_plugin::{NativeFrame, Plugin, PluginContext, RecordingHost, TerminalContext, Window};
use boo_plugin_agents::crew_edit::{CrewEditWindow, Target};
use boo_plugin_agents::state::Agents;
use boo_plugin_agents::AgentsPlugin;
use eframe::egui::{pos2, vec2, Pos2};

use super::snapshot::{self, Shot};

const THEMES: [(&str, &str); 2] = [("Boo Dark", "dark"), ("Boo Light", "light")];

/// A project folder, with two crews and their agents when `filled`.
fn project(name: &str, filled: bool) -> PathBuf {
    let root = std::env::temp_dir().join(format!("boo-crew-shots-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(".git")).unwrap();
    if filled {
        for (path, text) in [
            (".boo/crews/app.md", "---\ndescription: Builds small features end to end.\nlead: po\nmembers: [designer, developer, reviewer, tester]\nmax_members: 2\n---\nOne checkout, no branches.\n"),
            (".boo/crews/docs.md", "---\nlead: po\nmembers: [reviewer]\n---\n"),
            (".boo/agents/po.md", "---\ndescription: Plans the goal and decides what is done.\nboo:\n  agent: claude\n---\n"),
            (".boo/agents/designer.md", "---\ndescription: Turns a card into a layout that follows the design system, with every state drawn.\n---\n"),
            (".boo/agents/developer.md", "---\ndescription: Builds a card and keeps the tests green.\nboo:\n  agent: codex\n---\n"),
            (".boo/agents/reviewer.md", "---\nmodel: sonnet\nboo:\n  agent: opencode\n---\n"),
            (".claude/agents/translator.md", "---\ndescription: Translates the interface.\n---\n"),
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }
    root
}

/// Two agents run in `root`, one of them on a task with a long name.
fn host(root: &Path) -> RecordingHost {
    let mut host = RecordingHost::new();
    let item = |tab: &str, agent: &str, task: &str| {
        json!({"tab_id": tab, "agent": agent, "state": "working", "name": task, "updated_at": 1.0,
               "cwd": root.display().to_string()})
    };
    let items = [
        item("A", "claude", "Car textures and track billboards for the night circuit"),
        item("B", "codex", "Fix the login"),
    ];
    let reply = json!({"ok": true, "attention": 0, "items": items});
    host.replies.insert("agent_inbox".into(), reply.as_object().cloned().unwrap());
    host
}

/// A terminal at the root of the project.
fn terminal(root: &Path) -> TerminalContext {
    let cwd = root.display().to_string();
    TerminalContext { local_cwd: cwd.clone(), ..TerminalContext::local(cwd) }
}

/// The crew window on `target`, in a project with agent files when `filled`.
fn form(name: &str, target: impl Fn(&Path) -> Target, filled: bool) {
    let root = project(name, filled);
    for (theme_name, suffix) in THEMES {
        let theme = snapshot::theme(theme_name).0.plugin.clone();
        let terminal = terminal(&root);
        let mut host = host(&root);
        let shared = Agents::shared();
        let need = boo_plugin_agents::state::Need { inbox: true, ..Default::default() };
        shared.borrow_mut().refresh(&mut host, need);
        shared.borrow_mut().crew_edit = Some(target(&root));
        let mut window = CrewEditWindow::new(shared);
        window.opened(&mut PluginContext::new("agents", &terminal, &theme, &mut host));
        let size = window.native().unwrap().size;
        let shot = Shot { name: &format!("crew-{name}-{suffix}"), theme: theme_name, size: size.into(), pointer: None };
        let path = shot.render(&snapshot::model(), |ui, _| {
            let mut open = true;
            let mut cx = PluginContext::new("agents", &terminal, &theme, &mut host);
            window.show_native(ui, NativeFrame::default(), &mut open, &mut cx);
        });
        eprintln!("{}", path.display());
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore = "needs a GPU adapter; run with --ignored"]
fn crew_window() {
    form("new", |_| Target::New, false);
    form("edit", |root| Target::File(root.join(".boo/crews/app.md")), true);
    form("copy", |root| Target::Copy(root.join(".boo/crews/docs.md")), true);
}

#[test]
#[ignore = "needs a GPU adapter; run with --ignored"]
fn crew_sidebar() {
    let shots: [(&str, bool, Option<Pos2>); 3] =
        [("empty", false, None), ("rows", true, None), ("hover", true, Some(pos2(100.0, 225.0)))];
    for (name, filled, pointer) in shots {
        let root = project(&format!("sidebar-{name}"), filled);
        for (theme_name, suffix) in THEMES {
            let theme = snapshot::theme(theme_name).0.plugin.clone();
            let terminal = terminal(&root);
            let mut host = host(&root);
            let mut plugin = AgentsPlugin::new(Agents::shared());
            let name = format!("crew-sidebar-{name}-{suffix}");
            let shot = Shot { name: &name, theme: theme_name, size: vec2(280.0, 520.0), pointer };
            let path = shot.render(&snapshot::model(), |ui, _| {
                let mut cx = PluginContext::new("agents", &terminal, &theme, &mut host);
                plugin.sidebar(ui, &mut cx);
                // The folder is scanned in the background.
                std::thread::sleep(std::time::Duration::from_millis(40));
            });
            eprintln!("{}", path.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
