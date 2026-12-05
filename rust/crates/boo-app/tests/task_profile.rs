//! Agent tasks start with a profile: the `profile` argument of
//! `new_agent_task`, else the agents plugin's `taskProfile`. The task keeps
//! its own folder whatever the profile's `cwd` says.
#![cfg(unix)]

use boo_app::{AppHandler, AppState, BooPaths, HeadlessFrontend, LoadOptions};
use boo_core::pane::ProfileSource;
use boo_core::profile::{LaunchSpec, ProfileFile};
use boo_core::Id;
use boo_ipc::{Message, MessageExt};
use serde_json::{json, Value};

type Launches = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<Id, LaunchSpec>>>;

const PROFILES: &str = r#"{"profiles": [{"name": "Staging", "env": {"STAGE": "staging"}, "cwd": "/profile/cwd"}]}"#;

fn handler(setting: Option<&str>) -> (std::sync::Arc<AppHandler>, Launches) {
    let dir = std::env::temp_dir().join(format!("booapp-taskprofile-{}-{}", std::process::id(), Id::new()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut state = AppState::load(BooPaths::new(dir), &LoadOptions { save: false, session_file: None });
    state.profiles = ProfileFile::load(PROFILES).expect("profiles").0;
    if let Some(name) = setting {
        state.settings.set_plugin_setting("agents", "taskProfile", json!(name));
    }
    let frontend = HeadlessFrontend::new();
    let launches = frontend.launches();
    (AppHandler::new(state, Box::new(frontend)), launches)
}

fn helper(handler: &AppHandler, args: Value) -> Message {
    let Value::Object(mut message) = args else { panic!("not an object") };
    message.insert("prompt".into(), json!("review"));
    message.insert("worktree".into(), json!(false));
    message.insert("cwd".into(), json!("/tmp"));
    handler.control("new_agent_task", &message)
}

fn tab_profile(handler: &AppHandler, tab: &str) -> (Option<String>, Option<ProfileSource>) {
    let tab: Id = tab.parse().unwrap();
    handler.with_state(|state| {
        let at = state.locate_tab(tab).expect("tab");
        let state =
            &state.windows[at.window].workspaces[at.workspace].pane(at.pane).unwrap().tabs()[at.tab_index].state;
        (state.profile.clone(), state.profile_source.clone())
    })
}

#[test]
fn the_profile_argument_applies_and_the_task_keeps_its_folder() {
    let (handler, launches) = handler(None);
    let reply = helper(&handler, json!({"profile": "Staging"}));
    assert!(reply.bool("ok") == Some(true), "{reply:?}");
    let tab = reply.str("tab_id").unwrap();
    assert_eq!(tab_profile(&handler, tab), (Some("Staging".into()), Some(ProfileSource::Manual)));
    let launches = launches.lock().unwrap();
    let spec = launches.get(&tab.parse::<Id>().unwrap()).expect("launch prepared");
    assert_eq!(spec.env.get("STAGE").map(String::as_str), Some("staging"));
    assert_eq!(spec.cwd, None, "the profile's folder must not replace the task's");
}

#[test]
fn the_plugin_setting_is_the_default_and_the_argument_wins() {
    let (handler, _) = handler(Some("Staging"));
    let reply = helper(&handler, json!({}));
    assert_eq!(tab_profile(&handler, reply.str("tab_id").unwrap()).0.as_deref(), Some("Staging"));
    let reply = helper(&handler, json!({"profile": "Missing"}));
    assert_eq!(tab_profile(&handler, reply.str("tab_id").unwrap()).0, None, "an unknown name falls back to the rules");
}

#[test]
fn no_profile_means_normal_resolution() {
    let (handler, launches) = handler(None);
    let reply = helper(&handler, json!({}));
    let tab = reply.str("tab_id").unwrap();
    assert_eq!(tab_profile(&handler, tab), (None, None));
    assert!(launches.lock().unwrap().is_empty());
}
