use super::*;
use boo_plugin::serde_json::json;
use boo_plugin::RecordingHost;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[test]
fn search_titles_carry_section_and_group() {
    let hits = search("blink");
    let titles: Vec<String> = hits.iter().map(Hit::title).collect();
    assert!(titles.contains(&"Terminal \u{203A} Look".to_string()), "{titles:?}");
    assert!(titles.contains(&"Editor \u{203A} Cursor".to_string()), "{titles:?}");
    assert!(search("  ").is_empty());
    let icon = search("app icon");
    assert!(icon.iter().any(|h| h.title() == "Theme"), "untitled groups show the section only");
}

#[test]
fn app_labels_are_unique() {
    let mut seen = HashSet::new();
    for f in all_fields() {
        assert!(f.scope != Scope::App || seen.insert(f.label), "duplicate label {:?}", f.label);
    }
}

#[test]
fn modified_compares_to_the_default() {
    let size = field("fontSize");
    assert!(!size.is_modified(&json!(13.0)));
    assert!(size.is_modified(&json!(14.0)));
    assert!(!field("debugLogging").is_modified(&json!(false)));
    assert!(field("debugLogging").is_modified(&json!(true)));
    assert!(!field("tmuxMode").is_modified(&json!("ask")));
    assert!(!field("undoCloseSeconds").is_modified(&json!(10)));
}

#[test]
fn paths_and_patterns_are_checked() {
    let home = std::env::temp_dir();
    let folder = field("defaultFolder");
    assert_eq!(folder.problem("", &home), None);
    assert_eq!(folder.problem("~", &home), None);
    assert!(folder.problem("/definitely/not/here", &home).is_some());
    let pattern = field("historyIgnorePattern");
    assert_eq!(pattern.problem("^ls", &home), None);
    assert!(pattern.problem("(unclosed", &home).is_some());
    let default = pattern.default_value();
    assert_eq!(pattern.problem(default.as_str().unwrap(), &home), None);
    assert_eq!(expand_home("~/x", Path::new("/h")), PathBuf::from("/h/x"));
    assert_eq!(expand_home("/x", Path::new("/h")), PathBuf::from("/x"));
}

#[test]
fn moved_settings_live_on_their_new_pages() {
    let on = |section: Section, key: &str| section.groups().iter().flat_map(|g| g.fields).any(|f| f.key == key);
    assert!(on(Section::Agents, "agentRecovery"));
    assert!(!on(Section::Terminal, "agentRecovery"));
    assert!(on(Section::General, "secureKeyboardEntry"));
    assert!(on(Section::General, "confirmMultilinePaste"));
    assert!(on(Section::General, "redactSecrets"));
    assert!(on(Section::Terminal, "commandHeader"));
    assert!(on(Section::Layout, "sidebarTabBarPosition"));
    assert!(on(Section::Layout, "sidebarDockColumn"));
    assert!(on(Section::Shortcuts, "digitKeysSelect"));
    assert_eq!(field("digitKeysSelect").default_value(), json!("auto"));
    assert_eq!(field("bookmarkDigitShortcuts").default_value(), json!(true));
    // Persistent terminals exist only on Unix.
    let persistent = cfg!(unix).then_some("persistentTerminals");
    for key in ["remoteControlPort", "windowMaterial"].into_iter().chain(persistent) {
        assert!(field(key).restart, "{key}");
    }
}

fn field(key: &str) -> &'static Field {
    all_fields().find(|f| f.key == key).unwrap()
}

#[test]
fn keys_are_unique_per_scope() {
    let mut seen = HashSet::new();
    for f in all_fields() {
        assert!(seen.insert((format!("{:?}", f.scope), f.key)), "duplicate {}", f.key);
    }
}

#[test]
fn defaults_match_app_settings() {
    assert_eq!(field("sidebarPosition").default_value(), json!(1));
    assert_eq!(field("fontSize").default_value(), json!(13.0));
    assert_eq!(field("undoCloseSeconds").default_value(), json!(10));
    assert_eq!(field("keepClosedMinutes").default_value(), json!(10));
    assert_eq!(field("browserHomePage").default_value(), json!("https://google.com"));
    assert_eq!(field("editorRenderWhitespace").default_value(), json!("selection"));
    assert_eq!(field("historyRetentionDays").default_value(), json!(365));
    assert_eq!(field("tmuxMode").default_value(), json!("ask"));
    assert_eq!(field("interfaceSize").default_value(), json!("medium"));
}

#[test]
fn every_choice_default_is_an_option() {
    for f in all_fields() {
        match f.kind {
            Kind::IntChoice { default, options } => {
                assert!(options.iter().any(|(o, _)| *o == default), "{}", f.key)
            }
            Kind::StrChoice { default, options } => {
                assert!(options.iter().any(|(o, _)| *o == default), "{}", f.key)
            }
            _ => {}
        }
    }
}

#[test]
fn resolves_stored_values_like_app_settings() {
    let tab = field("editorTabSize");
    assert_eq!(tab.resolve(Some(&json!(8))), json!(8));
    assert_eq!(tab.resolve(Some(&json!(3))), json!(4), "unknown choice");
    assert_eq!(tab.resolve(None), json!(4));
    assert_eq!(field("fontSize").resolve(Some(&json!(0))), json!(13.0), "0 reads as unset");
    assert_eq!(field("fontSize").resolve(Some(&json!(40.0))), json!(28.0), "clamped");
    assert_eq!(field("debugLogging").resolve(Some(&json!(1))), json!(true));
    assert_eq!(field("statusBarBranchMaxLength").resolve(Some(&json!(0))), json!(20));
    assert_eq!(field("statusBarBranchMaxLength").resolve(Some(&json!(200))), json!(80));
    assert_eq!(field("historyRetentionDays").resolve(Some(&json!(0))), json!(0), "0 keeps forever");
    assert_eq!(field("tmuxMode").resolve(Some(&json!("bogus"))), json!("ask"));
    assert_eq!(field("interfaceSize").resolve(Some(&json!("huge"))), json!("medium"));
    assert_eq!(field("interfaceSize").resolve(Some(&json!("large"))), json!("large"));
    assert_eq!(field("fontName").resolve(Some(&Value::Null)), json!("SF Mono"));
}

#[test]
fn reads_and_writes_through_the_host() {
    let mut host = RecordingHost::new();
    let f = field("editorWordWrap");
    assert_eq!(f.read(&host), json!(false));
    f.write(&mut host, json!(true));
    assert_eq!(host.app_settings.get("editorWordWrap"), Some(&json!(true)));
    assert_eq!(f.read(&host), json!(true));

    let branch = all_fields().find(|f| f.key == "showBranch").unwrap();
    assert_eq!(branch.read(&host), json!(true));
    branch.write(&mut host, json!(false));
    assert_eq!(host.plugin_setting(GIT_PANEL, "showBranch"), Some(json!(false)));
}

#[test]
fn search_matches_labels_and_keys() {
    assert!(matches(field("editorWordWrap"), "wrap"));
    assert!(matches(field("editorWordWrap"), "editorwordwrap"));
    assert!(matches(field("editorWordWrap"), ""));
    assert!(!matches(field("editorWordWrap"), "tmux"));
}
