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

    let without = handler.control("crews", &Message::new());
    assert_eq!(without.bool("ok"), Some(false), "no caller and no cwd: {without:?}");
    fs::remove_dir_all(&home).ok();
}
