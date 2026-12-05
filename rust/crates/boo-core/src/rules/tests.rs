use super::*;
use serde_json::json;

fn parse(text: &str) -> (RuleSet, Vec<String>) {
    RuleSet::parse(text).expect("parses")
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

fn ctx(process: &str) -> RuleContext {
    RuleContext { cwd: "/".into(), process: process.into(), ..RuleContext::default() }
}

#[test]
fn parses_profile_and_action_rules() {
    let (set, problems) = parse(
        r#"{"rules": [
          {"id": "prod", "when": {"host": "*.prod"}, "then": {"profile": "Production"}},
          {"id": "fail", "when": {"output": "FAIL (\\w+)"}, "then": [{"notify": "x"}, {"markTab": {}}],
           "cooldown": 2, "altScreen": true}
        ]}"#,
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(set.rules.len(), 2);
    assert_eq!(set.rules[0].then, RuleConsequence::Profile("Production".into()));
    assert_eq!(
        set.rules[1].then,
        RuleConsequence::Actions(vec![
            TriggerAction::Notify { title: None, body: Some("x".into()) },
            TriggerAction::MarkTab
        ])
    );
    assert_eq!(set.rules[1].cooldown, Some(2.0));
    assert!(set.rules[1].alt_screen);
    assert!(set.rules[1].output_matches("FAIL login"));
    assert!(!set.rules[1].output_matches("ok"));
    assert_eq!(set.context_rules().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["prod"]);
    assert_eq!(set.output_rules().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["fail"]);
}

#[test]
fn accepts_bare_array() {
    let (set, _) = parse(r#"[{"when": {"cwd": "~/x"}, "then": {"profile": "P"}}]"#);
    assert_eq!(set.rules[0].id, "rule-1");
}

#[test]
fn bad_rules_are_skipped_and_reported() {
    let (set, problems) = parse(
        r#"{"rules": [
          {"id": "a", "when": {}, "then": {"profile": "P"}},
          {"id": "b", "when": {"output": "("}, "then": [{"markTab": {}}]},
          {"id": "c", "when": {"output": "x"}, "then": {"profile": "P"}},
          {"id": "d", "when": {"host": "h"}, "then": [{"explode": 1}]},
          {"id": "e", "when": {"host": "h"}, "then": [], "cooldown": 1},
          {"id": "ok", "when": {"host": "h"}, "then": [{"run": "true"}]},
          {"id": "ok", "when": {"host": "h"}, "then": [{"run": "true"}]}
        ]}"#,
    );
    assert_eq!(set.rules.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["ok", "ok#6"]);
    assert_eq!(problems.len(), 6);
    assert!(problems[0].contains("no conditions"));
    assert!(problems[1].contains("regular expression"));
    assert!(problems[2].contains("can't switch profiles"));
    assert!(problems[3].contains("unknown action"));
    assert_eq!(problems[4], "rule \"e\": \"then\" has no actions");
    assert_eq!(problems[5], "rule \"ok\": duplicate id, renamed to \"ok#6\"");
}

#[test]
fn field_and_action_errors() {
    let (_, problems) = parse(
        r#"[3,
          {"id": "a"},
          {"id": "b", "when": {"host": ""}, "then": {"profile": "P"}},
          {"id": "c", "when": {"host": "h"}},
          {"id": "d", "when": {"host": "h"}, "then": [{"run": ""}]},
          {"id": "e", "when": {"host": "h"}, "then": [{"run": "x", "markTab": {}}]},
          {"id": "f", "when": {"host": "h"}, "then": {"profile": "P"}, "cooldown": -1}]"#,
    );
    assert_eq!(
        problems,
        [
            "rule #1: not an object",
            "rule \"a\": missing \"when\" object",
            "rule \"b\": \"when.host\" must be a non-empty string",
            "rule \"c\": missing \"then\" (a {\"profile\": …} object or a list of actions)",
            "rule \"d\": \"run\" needs a command string",
            "rule \"e\": each action must be an object with exactly one key",
            "rule \"f\": \"cooldown\" must not be negative",
        ]
    );
}

#[test]
fn single_action_object_and_notify_fields() {
    let (set, problems) =
        parse(r#"[{"when": {"host": "h"}, "then": {"notify": {"title": "T", "body": "B"}}, "enabled": 0}]"#);
    assert!(problems.is_empty());
    assert_eq!(
        set.rules[0].then,
        RuleConsequence::Actions(vec![TriggerAction::Notify { title: Some("T".into()), body: Some("B".into()) }])
    );
    assert!(!set.rules[0].enabled);
}

#[test]
fn not_json_errors() {
    assert_eq!(RuleSet::parse("nope").unwrap_err().message, "the file is not valid JSON");
    assert_eq!(RuleSet::parse("3").unwrap_err().message, "the file is not valid JSON");
    assert_eq!(RuleSet::parse(r#"{"x": 1}"#).unwrap_err().message, "expected a \"rules\" array");
}

#[test]
fn fingerprint_is_stable_and_text_sensitive() {
    let a = parse(r#"[{"id": "r", "when": {"host": "h"}, "then": [{"sendText": "y"}]}]"#).0.rules.remove(0);
    let b = parse(r#"[{"then": [{"sendText": "y"}], "id": "r", "when": {"host": "h"}}]"#).0.rules.remove(0);
    let c = parse(r#"[{"id": "r", "when": {"host": "h"}, "then": [{"sendText": "n"}]}]"#).0.rules.remove(0);
    assert_eq!(a.fingerprint, b.fingerprint);
    assert_ne!(a.fingerprint, c.fingerprint);
}

#[test]
fn fnv_hash_known_values() {
    assert_eq!(hash(""), "cbf29ce484222325");
    assert_eq!(hash("a"), "af63dc4c8601ec8c");
}

#[test]
fn disabled_rules_are_inactive() {
    let (set, _) = parse(r#"[{"when": {"host": "h"}, "then": {"profile": "P"}, "enabled": false}]"#);
    assert_eq!(set.context_rules().count(), 0);
}

#[test]
fn unknown_profiles_are_reported() {
    let (set, _) = parse(
        r#"[{"id": "a", "when": {"host": "h"}, "then": {"profile": "Gone"}},
            {"id": "b", "when": {"host": "h"}, "then": {"profile": "Here"}}]"#,
    );
    let known: HashSet<String> = ["Here".to_string()].into();
    assert_eq!(
        set.unknown_profile_problems(&known),
        ["rule \"a\": profile \"Gone\" does not exist, the rule is skipped"]
    );
}

// MARK: Matching

#[test]
fn context_matching_is_and() {
    let cond = RuleCondition { host: Some("*.prod".into()), cwd: Some("~/work/**".into()), ..Default::default() };
    let home = home();
    let at = |host: &str, cwd: String| RuleContext { host: Some(host.into()), cwd, ..RuleContext::default() };
    assert!(context_matches(&cond, &at("db.prod", format!("{home}/work/a/b"))));
    assert!(!context_matches(&cond, &at("db.dev", format!("{home}/work/a"))));
    assert!(!context_matches(&cond, &at("db.prod", "/tmp".into())));
}

#[test]
fn host_matches_alias() {
    let cond = RuleCondition { host: Some("devbox".into()), ..Default::default() };
    let ctx =
        RuleContext { host: Some("10.0.0.5".into()), host_alias: Some("devbox".into()), ..RuleContext::default() };
    assert!(context_matches(&cond, &ctx));
}

#[test]
fn first_matching_profile_wins() {
    let (set, _) = parse(
        r#"[{"id": "x", "when": {"process": "vim"}, "then": {"profile": "A"}},
            {"when": {"process": "v*"}, "then": {"profile": "B"}},
            {"when": {"process": "v*"}, "then": [{"markTab": {}}]}]"#,
    );
    assert_eq!(profile(&ctx("vim"), &set).as_deref(), Some("A"));
    assert_eq!(
        profile_matches(&ctx("vim"), &set),
        [
            ProfileMatch { name: "A".into(), rule_id: "x".into() },
            ProfileMatch { name: "B".into(), rule_id: "rule-2".into() },
        ]
    );
    assert_eq!(matching_action_rules(&ctx("vi"), &set).len(), 1);
    assert_eq!(profile(&ctx(""), &set), None, "an empty process never matches");
}

#[test]
fn workspace_branch_user_and_time_conditions() {
    let (set, problems) = parse(
        r#"[{"id": "r", "when": {"workspace": "api*", "workspaceFolder": "~/work", "gitBranch": "release/*",
          "user": "root", "time": "22:00-06:00"}, "then": {"profile": "P"}}]"#,
    );
    assert!(problems.is_empty());
    assert!(set.uses_git_branch());
    assert!(set.uses_time());
    assert!(!set.uses_kube_context());
    let mut c = RuleContext {
        cwd: "/".into(),
        workspace: Some("API server".into()),
        workspace_folder: Some(format!("{}/work/api", home())),
        git_branch: Some("release/1.2".into()),
        user: Some("root".into()),
        minute_of_day: Some(23 * 60),
        ..RuleContext::default()
    };
    assert_eq!(profile(&c, &set).as_deref(), Some("P"));
    c.minute_of_day = Some(5 * 60 + 59);
    assert_eq!(profile(&c, &set).as_deref(), Some("P"), "the window crosses midnight");
    c.minute_of_day = Some(6 * 60);
    assert_eq!(profile(&c, &set), None, "the end is exclusive");
    c.minute_of_day = None;
    assert_eq!(profile(&c, &set), None);
    c.minute_of_day = Some(0);
    let changes: [fn(&mut RuleContext); 5] = [
        |c| c.workspace = Some("web".into()),
        |c| c.workspace_folder = Some("/tmp".into()),
        |c| c.git_branch = None,
        |c| c.git_branch = Some("main".into()),
        |c| c.user = Some("me".into()),
    ];
    for change in changes {
        let mut other = c.clone();
        change(&mut other);
        assert_eq!(profile(&other, &set), None);
    }
}

#[test]
fn time_range() {
    assert_eq!(TimeRange::parse("09:00-18:30"), Some(TimeRange { start: 540, end: 1110 }));
    assert_eq!(TimeRange::parse("9:00 - 18:30").map(|t| t.start), Some(540));
    assert!(TimeRange::parse("09:00-18:00").is_some_and(|t| t.contains(540)));
    assert!(TimeRange::parse("09:00-18:00").is_some_and(|t| !t.contains(1080)));
    for bad in ["", "09:00", "09:00-09:00", "24:00-01:00", "09:60-10:00", "9-18", "09:0-18:00", "a:b-c:d"] {
        assert_eq!(TimeRange::parse(bad), None, "{bad}");
    }
}

#[test]
fn unknown_condition_warns_and_bad_time_skips() {
    let (set, problems) = parse(
        r#"[{"id": "a", "when": {"host": "h", "hots": "x"}, "then": {"profile": "P"}},
            {"id": "b", "when": {"time": "soon"}, "then": {"profile": "P"}},
            {"id": "c", "when": {"hots": "x"}, "then": {"profile": "P"}}]"#,
    );
    assert_eq!(set.rules.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["a"]);
    assert_eq!(problems.len(), 3);
    assert!(problems[0].contains("unknown condition \"when.hots\""));
    assert!(problems[1].contains("09:00-18:00"));
    assert!(problems[2].contains("no conditions"));
}

// MARK: Glob

#[test]
fn glob_plain() {
    assert!(glob_matches("*.prod.example.com", "db.prod.example.com", false));
    assert!(glob_matches("web-?", "WEB-1", false));
    assert!(!glob_matches("web-?", "web-10", false));
    assert!(glob_matches("a.b", "a.b", false));
    assert!(!glob_matches("a.b", "axb", false));
}

#[test]
fn glob_paths() {
    assert!(glob_matches("/src/*", "/src/app", true));
    assert!(glob_matches("/src/*", "/src/app/deep", true), "a directory pattern covers its subtree");
    assert!(!glob_matches("/src/*/x", "/src/a/b/x", true));
    assert!(glob_matches("/src/**/x", "/src/a/b/x", true));
    assert!(glob_matches("~/code", &format!("{}/code/boo", home()), true));
    assert!(!glob_matches("/src", "/srcfoo", true));
    assert!(!glob_matches("/Src", "/src", true), "paths are case-sensitive");
    assert!(glob_matches("/src/", "/src/a", true));
}

#[test]
fn glob_regex_source() {
    assert_eq!(glob_to_regex("~/a/*", true, "/h"), "^/h/a/[^/]*(/.*)?$");
    assert_eq!(glob_to_regex("~/a/", true, "/h"), "^/h/a(/.*)?$");
    assert_eq!(glob_to_regex("~x*?", false, "/h"), "^~x.*.$");
    assert_eq!(glob_to_regex("a.b", false, ""), "^a\\.b$");
}

// MARK: Document

const SOURCE: &str = r#"{
  "version": 2,
  "rules": [
    {"id": "typer", "when": {"output": "ready", "future": "x"}, "then": [{"sendText": "go\n"}], "note": "keep"},
    {"id": "prod", "when": {"host": "*.prod"}, "then": {"profile": "Production", "extra": 1}},
    "stray"
  ]
}"#;

fn rules(text: &str) -> Vec<Rule> {
    RuleSet::parse(text).expect("parses").0.rules
}

#[test]
fn round_trip_keeps_unknown_keys_and_root_shape() {
    let doc = RulesDocument::new(SOURCE).expect("doc");
    let out = RulesDocument::new(&doc.text()).expect("doc");
    assert_eq!(out.items.len(), 3);
    assert_eq!(out.items[2], json!("stray"));
    assert_eq!(out.rule(0).and_then(|r| r.get("note")), Some(&json!("keep")));
    assert_eq!(out.rule(0).and_then(|r| r["when"].get("future")), Some(&json!("x")));
    let root: Value = serde_json::from_str(&doc.text()).expect("json");
    assert_eq!(root["version"], json!(2));

    let bare = RulesDocument::new(r#"[{"id": "a", "when": {"cwd": "~/x"}, "then": {"profile": "P"}}]"#).expect("doc");
    assert!(bare.text().starts_with('['));
    assert_eq!(RulesDocument::new("{ nope"), None);
    assert_eq!(RulesDocument::new(r#"{"rules": 3}"#), None);
    assert_eq!(RulesDocument::new("3"), None);
    assert_eq!(RulesDocument::new("").map(|d| d.text()).as_deref(), Some("{\n  \"rules\": []\n}\n"));
}

#[test]
fn writer_puts_known_keys_first() {
    let doc = RulesDocument::new(
        r#"[{"then": {"profile": "P"}, "altScreen": false, "zeta": 1, "when": {"cwd": "~/a/b"}, "id": "a"}]"#,
    )
    .expect("doc");
    let text = doc.text();
    let order: Vec<usize> = ["\"id\"", "\"when\"", "\"then\"", "\"altScreen\"", "\"zeta\""]
        .iter()
        .map(|key| text.find(key).expect("key present"))
        .collect();
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted);
    assert!(text.contains("\"~/a/b\""), "slashes are not escaped");
    assert_eq!(
        text,
        "[\n  {\n    \"id\": \"a\",\n    \"when\": {\n      \"cwd\": \"~/a/b\"\n    },\n    \"then\": {\n      \"profile\": \"P\"\n    },\n    \"altScreen\": false,\n    \"zeta\": 1\n  }\n]\n"
    );
}

#[test]
fn editing_one_rule_keeps_the_others_fingerprint() {
    let mut doc = RulesDocument::new(SOURCE).expect("doc");
    let before = rules(SOURCE);
    let mut draft = RuleDraft::new(doc.rule(1).expect("rule"));
    draft.conditions.insert("host".into(), "*.staging".into());
    draft.conditions.insert("gitBranch".into(), "main".into());
    let applied = draft.applied(doc.rule(1).expect("rule"));
    doc.replace(1, applied);
    doc.move_at(1, -1);

    let after = rules(&doc.text());
    assert_eq!(after.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["prod", "typer"]);
    assert_eq!(after[1].fingerprint, before[0].fingerprint);
    assert_ne!(after[0].fingerprint, before[1].fingerprint);
    assert_eq!(after[0].when.host.as_deref(), Some("*.staging"));
    assert_eq!(after[0].when.git_branch.as_deref(), Some("main"));
    assert_eq!(doc.rule(0).and_then(|r| r["then"].get("extra")), Some(&json!(1)));
}

#[test]
fn draft_round_trip_leaves_a_rule_as_written() {
    let doc = RulesDocument::new(
        r#"[{"id": "a", "when": {"output": "x"}, "then": {"notify": {"body": "b"}}, "cooldown": 2.5},
            {"id": "b", "when": {"output": "x"}, "then": [{"notify": "n"}, {"markTab": {}}, {"beep": 1}]},
            {"when": {"cwd": "~/x"}, "then": {"profile": "P"}, "enabled": true}]"#,
    )
    .expect("doc");
    for index in 0..3 {
        let rule = doc.rule(index).expect("rule");
        let draft = RuleDraft::new(rule);
        assert_eq!(draft, RuleDraft::new(rule));
        if index != 0 {
            assert_eq!(&draft.applied(rule), rule, "rule {index}");
        }
    }
    let first = doc.rule(0).expect("rule");
    let single = RuleDraft::new(first);
    assert_eq!(single.cooldown, "2.5");
    assert!(single.applied(first)["then"].is_object());
    let mixed = RuleDraft::new(doc.rule(1).expect("rule"));
    assert_eq!(
        mixed.actions.iter().map(|a| a.kind).collect::<Vec<_>>(),
        [Some(ActionKind::Notify), Some(ActionKind::MarkTab), None]
    );
}

#[test]
fn draft_builds_a_new_rule() {
    let mut draft = RuleDraft { id: " tests ".into(), kind: DraftKind::Actions, ..RuleDraft::default() };
    draft.conditions.insert("output".into(), "(\\d+) failed".into());
    let mut notify = DraftAction::new(ActionKind::Notify);
    notify.title = "Tests".into();
    notify.text = "$1 failing".into();
    draft.actions = vec![notify, DraftAction::new(ActionKind::MarkTab)];
    draft.cooldown = "10".into();
    draft.alt_screen = true;
    assert_eq!(draft.problem(), None);

    let rule = draft.applied(&Map::new());
    assert!(!rule.contains_key("enabled"), "defaults are not written into a new rule");
    assert_eq!(rule["cooldown"], json!(10));
    assert_eq!(RuleDraft::parse_problem(&rule), None);
    let parsed = RuleSet::parse_value(&json!([rule])).expect("parses").0.rules.remove(0);
    assert_eq!(parsed.id, "tests");
    assert_eq!(parsed.cooldown, Some(10.0));
    assert!(parsed.alt_screen);
    assert_eq!(
        parsed.then,
        RuleConsequence::Actions(vec![
            TriggerAction::Notify { title: Some("Tests".into()), body: Some("$1 failing".into()) },
            TriggerAction::MarkTab
        ])
    );

    draft.cooldown = "soon".into();
    assert!(draft.problem().is_some());
    let empty = RuleDraft { profile: "P".into(), ..RuleDraft::default() };
    assert!(RuleDraft::parse_problem(&empty.applied(&Map::new())).is_some(), "a rule needs a condition");
    assert_eq!(RuleDraft::summary(&rule), "output (\\d+) failed → notify, markTab");
    assert_eq!(RuleDraft::summary(&Map::new()), "no condition → nothing");
    assert_eq!(RuleDraft::default().problem(), Some("Choose a profile."));
}

#[test]
fn set_enabled_and_remove() {
    let mut doc = RulesDocument::new(SOURCE).expect("doc");
    doc.set_enabled(false, 1);
    doc.remove(2);
    doc.remove(9);
    doc.move_at(0, -1);
    let after = rules(&doc.text());
    assert_eq!(after.iter().map(|r| r.enabled).collect::<Vec<_>>(), [true, false]);
    assert_eq!(doc.ids(Some(0)), HashSet::from(["prod".to_string()]));
}
