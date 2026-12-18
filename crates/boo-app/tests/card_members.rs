//! A crew board starts a member for each ready card: a tab beside the lead,
//! linked to it under the card's owner, with the card's brief as its prompt.
#![cfg(unix)]

use boo_app::{AppHandler, AppState, BooPaths, HeadlessFrontend, LoadOptions};
use boo_core::Id;
use boo_ipc::{Message, MessageExt};
use serde_json::{json, Value};

fn handler() -> std::sync::Arc<AppHandler> {
    let dir = std::env::temp_dir().join(format!("booapp-cardmembers-{}-{}", std::process::id(), Id::new()));
    std::fs::create_dir_all(&dir).unwrap();
    let state = AppState::load(BooPaths::new(dir), &LoadOptions { save: false, session_file: None });
    AppHandler::new(state, Box::new(HeadlessFrontend::new()))
}

fn message(args: Value) -> Message {
    let Value::Object(message) = args else { panic!("not an object") };
    message
}

#[test]
fn a_ready_card_opens_its_member_beside_the_lead() {
    let handler = handler();
    let pane = handler.with_state(|state| {
        let window = state.window().expect("a window");
        window.workspaces[window.active_workspace.expect("a workspace")].active_pane_id()
    });
    let add = json!({ "op": "add", "title": "api", "owner": "backend", "pane_id": pane.to_string() });
    let reply = handler.control("card", &message(add));
    assert_eq!(reply.bool("ok"), Some(true), "{reply:?}");
    handler.tick();

    let shown = handler.control("card", &message(json!({ "op": "show", "id": 1, "pane_id": pane.to_string() })));
    let card = &shown["card"];
    assert_eq!(card["state"], json!("doing"), "{shown:?}");
    let member: Id = card["member"].as_str().expect("a member").parse().expect("an id");
    let (member_pane, tabs) = handler.with_state(|state| {
        let at = state.locate_tab(member).expect("the member's tab");
        (at.pane, state.windows[at.window].workspaces[at.workspace].pane(at.pane).unwrap().tabs().len())
    });
    assert_eq!((member_pane, tabs), (pane, 2), "the member opens in a tab beside the lead");
    assert_eq!(card["member_handle"], json!("t2"));

    handler.tick();
    let shown = handler.control("card", &message(json!({ "op": "list", "pane_id": pane.to_string() })));
    let tabs = handler.with_state(|state| {
        state.windows[0].workspaces.iter().map(|w| w.pane(pane).map_or(0, |p| p.tabs().len())).sum::<usize>()
    });
    assert_eq!(tabs, 2, "a starting member is not started twice: {shown:?}");
}
