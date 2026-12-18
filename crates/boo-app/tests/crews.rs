//! The `crews` command lists the crews and agent files of a folder, with
//! the global ones of `~/.boo`.
#![cfg(unix)]

use boo_app::{AppHandler, AppState, BooPaths, HeadlessFrontend, LoadOptions};
use boo_core::Id;
use boo_ipc::{Message, MessageExt};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn message(args: Value) -> Message {
    let Value::Object(message) = args else { panic!("not an object") };
    message
}

#[test]
fn crews_lists_project_and_global_files() {
    let home = std::env::temp_dir().join(format!("booapp-crews-{}-{}", std::process::id(), Id::new()));
    let project = home.join("project");
    write(&project.join(".boo/crews/app.md"), "---\nlead: po\nmembers: [backend]\n---\nShip it.\n");
    write(&project.join(".claude/agents/po.md"), "---\ndescription: plans\n---\nYou plan.\n");
    write(&home.join(".boo/agents/backend.md"), "---\ndescription: builds\n---\nYou build.\n");
    write(&home.join(".boo/crews/app.md"), "---\nlead: po\n---\nHidden.\n");
    let state = AppState::load(BooPaths::new(&home), &LoadOptions { save: false, session_file: None });
    let handler = AppHandler::new(state, Box::new(HeadlessFrontend::new()));

    let reply = handler.control("crews", &message(json!({ "cwd": project.display().to_string() })));
    assert_eq!(reply.bool("ok"), Some(true), "{reply:?}");
    assert_eq!(reply["folder"], json!(project.display().to_string()));
    let crews = reply["crews"].as_array().expect("crews");
    assert_eq!(crews.len(), 1, "{reply:?}");
    assert_eq!(crews[0]["name"], "app");
    assert_eq!(crews[0]["scope"], "project");
    assert_eq!(crews[0]["missing"], json!([]));
    let agents: Vec<_> =
        reply["agents"].as_array().unwrap().iter().map(|a| (a["name"].clone(), a["scope"].clone())).collect();
    assert_eq!(agents, [(json!("po"), json!("project")), (json!("backend"), json!("global"))]);
    assert_eq!(reply["shadowed"][0]["name"], "app");

    // No caller and no cwd: the folder of the active workspace.
    let without = handler.control("crews", &Message::new());
    assert_eq!(without.bool("ok"), Some(true), "{without:?}");
    assert_eq!(without["folder"], json!(home.display().to_string()));
    fs::remove_dir_all(&home).ok();
}

#[test]
fn a_crew_starts_its_lead_in_a_new_tab_with_a_board() {
    let home = std::env::temp_dir().join(format!("booapp-crewstart-{}-{}", std::process::id(), Id::new()));
    let project = home.join("project");
    write(&project.join(".boo/crews/app.md"), "---\nlead: po\nmembers: [backend]\nmax_members: 2\n---\nShip it.\n");
    write(&project.join(".boo/agents/po.md"), "---\ndescription: plans\nmodel: opus\n---\nYou plan.\n");
    let state = AppState::load(BooPaths::new(&home), &LoadOptions { save: false, session_file: None });
    let handler = AppHandler::new(state, Box::new(HeadlessFrontend::new()));
    let cwd = project.display().to_string();
    let (pane, tabs_before) = handler.with_state(|state| {
        let window = state.window().expect("a window");
        let workspace = &window.workspaces[window.active_workspace.expect("a workspace")];
        let pane = workspace.active_pane_id();
        (pane, workspace.pane(pane).unwrap().tabs().len())
    });

    let start = json!({ "crew": "app", "prompt": "add a filter", "cwd": cwd });
    let reply = handler.control("new_agent_task", &message(start));
    assert_eq!(reply.bool("ok"), Some(true), "{reply:?}");
    assert_eq!(reply["crew"], "app");
    assert_eq!(reply["name"], "po");
    let lead: Id = reply.str("tab_id").unwrap().parse().unwrap();
    let (lead_pane, tabs, active) = handler.with_state(|state| {
        let at = state.locate_tab(lead).expect("the lead's tab");
        let pane = state.windows[at.window].workspaces[at.workspace].pane(at.pane).unwrap();
        (at.pane, pane.tabs().len(), pane.active_tab().map(|tab| tab.id))
    });
    assert_eq!((lead_pane, tabs, active), (pane, tabs_before + 1, Some(lead)), "a shown tab beside the others");

    let board = handler.control("card", &message(json!({ "op": "list", "pane_id": pane.to_string() })));
    assert_eq!(board["board"]["crew"], "app", "{board:?}");
    assert_eq!(board["board"]["max_members"], 2);

    let unknown = handler.control("new_agent_task", &message(json!({ "crew": "web", "cwd": cwd })));
    assert_eq!(unknown.str("error"), Some("no crew web; the crews are app"), "{unknown:?}");
    fs::remove_dir_all(&home).ok();
}

#[test]
fn a_member_starts_with_the_harness_and_model_of_its_agent_file() {
    let home = std::env::temp_dir().join(format!("booapp-crewmember-{}-{}", std::process::id(), Id::new()));
    let project = home.join("project");
    write(&project.join(".boo/crews/app.md"), "---\nlead: po\nmembers: [backend, qa]\n---\nShip it.\n");
    write(&project.join(".boo/agents/po.md"), "---\ndescription: plans\n---\nYou plan.\n");
    write(&project.join(".boo/agents/qa.md"), "---\nmodel: gpt-5\nboo:\n  agent: codex\n---\nYou test.\n");
    let backend = "---\ndescription: builds\nmodel: gpt-5\nboo:\n  agent: codex\n  writes: [src/**]\n---\nYou build.\n";
    write(&project.join(".boo/agents/backend.md"), backend);
    let state = AppState::load(BooPaths::new(&home), &LoadOptions { save: false, session_file: None });
    let handler = AppHandler::new(state, Box::new(HeadlessFrontend::new()));
    let start = json!({ "crew": "app", "prompt": "add a filter", "cwd": project.display().to_string() });
    let reply = handler.control("new_agent_task", &message(start));
    assert_eq!(reply.bool("ok"), Some(true), "{reply:?}");
    let lead = reply.str("tab_id").unwrap().to_string();
    let card = |args: Value| {
        let mut args = args;
        args["tab_id"] = json!(lead);
        handler.control("card", &message(args))
    };
    let member_screen = |id: u32| {
        handler.tick();
        let shown = card(json!({ "op": "show", "id": id }));
        let member = shown["card"]["member"].as_str().unwrap_or_else(|| panic!("no member: {shown:?}")).to_string();
        let screen = handler.control("get_screen", &message(json!({ "tab_id": member })));
        screen.str("text").unwrap_or_default().to_string()
    };

    let stranger = card(json!({ "op": "add", "title": "ui", "owner": "designer" }));
    assert_eq!(stranger.str("error"), Some("designer is not in crew app; the members are backend, qa"), "{stranger:?}");

    assert_eq!(card(json!({ "op": "add", "title": "api", "owner": "backend" })).bool("ok"), Some(true));
    let screen = member_screen(1);
    assert!(screen.starts_with("codex --model "), "the file's harness: {screen}");
    assert!(screen.contains("gpt-5"), "the file's model: {screen}");
    assert!(screen.contains("You are backend: read .boo/agents/backend.md"), "{screen}");
    assert!(screen.contains("Edit only: src/**."), "{screen}");

    let add = json!({ "op": "add", "title": "tests", "owner": "qa", "agent": "claude", "model": "haiku" });
    assert_eq!(card(add).bool("ok"), Some(true));
    let screen = member_screen(2);
    assert!(screen.starts_with("claude --model ") && screen.contains("haiku"), "the card wins: {screen}");
    fs::remove_dir_all(&home).ok();
}
