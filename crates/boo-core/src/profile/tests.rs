use super::*;

fn env(pairs: &[(&str, &str)]) -> Option<BTreeMap<String, String>> {
    Some(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
}

#[test]
fn parses_and_reports_bad_entries() {
    let text = r##"{"profiles": [
      {"name": " Prod ", "theme": "Dracula", "fontSize": 14, "linkTarget": "external"},
      {"name": ""},
      {"name": "Prod"},
      {"name": "Huge", "fontSize": 900}
    ]}"##;
    let (profiles, problems) = ProfileFile::parse(text).expect("parses");
    assert_eq!(profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Prod"]);
    assert_eq!(profiles[0].link_target, Some(LinkTarget::External));
    assert_eq!(
        problems,
        [
            "profile #2: missing \"name\"",
            "profile \"Prod\": duplicate name, ignored",
            "profile \"Huge\": \"fontSize\" must be between 4 and 200",
        ]
    );
    assert!(ProfileFile::parse("nope").is_err());
    assert!(ProfileFile::parse(r#"{"profiles": [{"theme": "x"}]}"#).is_err(), "name is required");
}

#[test]
fn link_target_reads_monaco_as_editor() {
    let (profiles, _) = ProfileFile::parse(r#"{"profiles": [{"name": "a", "linkTarget": "monaco"}]}"#).expect("parses");
    assert_eq!(profiles[0].link_target, Some(LinkTarget::Editor));
}

#[test]
fn parse_drops_bad_look_fields_only() {
    let text = r##"{"profiles": [{"name": "p", "cursorStyle": "wobble", "tabColor": "red", "badge": "  ", "fontSize": 12},
                  {"name": "q", "cursorStyle": "Outline", "tabColor": "#00ff00", "badge": "Q"}]}"##;
    let (profiles, problems) = ProfileFile::parse(text).expect("parses");
    assert_eq!(profiles.len(), 2);
    assert_eq!(problems.len(), 2);
    assert_eq!(profiles[0].cursor_style, None);
    assert_eq!(profiles[0].tab_color, None);
    assert_eq!(profiles[0].badge, None);
    assert_eq!(profiles[0].font_size, Some(12.0));
    assert_eq!(
        CursorStyle::from_profile_value(profiles[1].cursor_style.as_deref().unwrap_or_default()),
        Some(CursorStyle::BlockOutline)
    );
    assert_eq!(profiles[1].badge.as_deref(), Some("Q"));
}

#[test]
fn padding_is_validated_and_inherited() {
    let text = r##"{"profiles": [
      {"name": "base", "padding": 12},
      {"name": "child", "basedOn": "base"},
      {"name": "bad", "padding": 99, "fontSize": 13}
    ]}"##;
    let (profiles, problems) = ProfileFile::parse(text).expect("parses");
    assert_eq!(problems, ["profile \"bad\": \"padding\" must be between 0 and 40, ignored"]);
    assert_eq!(profiles[2].padding, None);
    assert_eq!(profiles[2].font_size, Some(13.0));
    assert_eq!(ProfileFile::resolve(&profiles).0[1].padding, Some(12.0));
}

#[test]
fn based_on_fills_missing_fields() {
    let base = Profile {
        theme: Some("Boo Dark".into()),
        font_size: Some(14.0),
        env: env(&[("A", "1"), ("B", "1")]),
        cursor_style: Some("beam".into()),
        tab_color: Some("#FF0000".into()),
        badge: Some("BASE".into()),
        ..Profile::new("base")
    };
    let child = Profile {
        font_size: Some(18.0),
        env: env(&[("B", "2")]),
        badge: Some("KID".into()),
        based_on: Some("base".into()),
        ..Profile::new("child")
    };
    let grandchild =
        Profile { theme: Some("Boo Light".into()), based_on: Some("child".into()), ..Profile::new("grandchild") };
    let (resolved, problems) = ProfileFile::resolve(&[grandchild, child, base.clone()]);
    assert!(problems.is_empty());
    assert_eq!(resolved.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["grandchild", "child", "base"]);
    let kid = &resolved[1];
    assert_eq!(kid.theme.as_deref(), Some("Boo Dark"));
    assert_eq!(kid.font_size, Some(18.0));
    assert_eq!(kid.env, env(&[("A", "1"), ("B", "2")]));
    assert_eq!(kid.cursor_style.as_deref(), Some("beam"));
    assert_eq!(kid.tab_color.as_deref(), Some("#FF0000"));
    assert_eq!(kid.badge.as_deref(), Some("KID"));
    assert_eq!(kid.based_on.as_deref(), Some("base"));
    assert_eq!(resolved[0].theme.as_deref(), Some("Boo Light"));
    assert_eq!(resolved[0].font_size, Some(18.0));
    assert_eq!(resolved[2], base);
}

#[test]
fn based_on_loop_and_missing_parent_stay_unmerged() {
    let based = |name: &str, parent: &str| Profile { based_on: Some(parent.into()), ..Profile::new(name) };
    let a = Profile { theme: Some("Boo Dark".into()), ..based("a", "b") };
    let b = Profile { font_size: Some(20.0), ..based("b", "a") };
    let orphan = Profile { badge: Some("X".into()), ..based("d", "gone") };
    let all = vec![a, b, based("c", "a"), orphan, based("e", "e")];
    let (resolved, problems) = ProfileFile::resolve(&all);
    assert_eq!(resolved, all);
    assert_eq!(problems.len(), 5);
    assert_eq!(problems.iter().filter(|p| p.contains("loop")).count(), 4);
    assert!(problems.iter().any(|p| p.contains("\"d\"") && p.contains("\"gone\"")));
}

#[test]
fn launch_spec_merging() {
    let profile = Profile {
        shell: Some("/bin/zsh".into()),
        env: env(&[("A", "1"), ("B", "1")]),
        cwd: Some("~/x".into()),
        ..Profile::new("p")
    };
    let base =
        LaunchSpec { cwd: Some("/own".into()), env: env(&[("B", "2")]).unwrap_or_default(), ..LaunchSpec::default() };
    let spec = profile.launch_spec(Some(base), "/home/me").expect("spec");
    assert_eq!(spec.cwd.as_deref(), Some("/own"));
    assert_eq!(spec.program.as_deref(), Some("/bin/zsh"));
    assert_eq!(Some(spec.env), env(&[("A", "1"), ("B", "2")]));
    assert_eq!(profile.launch_spec(None, "/home/me").and_then(|s| s.cwd).as_deref(), Some("/home/me/x"));
    let plain = Profile { theme: Some("x".into()), ..Profile::new("q") };
    assert_eq!(plain.launch_spec(None, "/home/me"), None);
}

fn resolve_with(
    override_: Option<&str>,
    rules: &[(&str, &str)],
    workspace: Option<&str>,
    global: Option<&str>,
) -> Option<ProfileResolution> {
    let profiles: Vec<Profile> = ["manual", "ruleA", "ruleB", "workspace", "global"].map(Profile::new).to_vec();
    let matches: Vec<ProfileMatch> =
        rules.iter().map(|(name, id)| ProfileMatch { name: name.to_string(), rule_id: id.to_string() }).collect();
    resolve(override_, &matches, workspace, global, &profiles)
}

#[test]
fn resolver_order() {
    let rules = [("ruleA", "r1"), ("ruleB", "r2")];
    let all = resolve_with(Some("manual"), &rules, Some("workspace"), Some("global")).expect("hit");
    assert_eq!((all.profile.name.as_str(), all.source), ("manual", ProfileSource::Manual));
    let rule = resolve_with(None, &rules, Some("workspace"), Some("global")).expect("hit");
    assert_eq!((rule.profile.name.as_str(), rule.source), ("ruleA", ProfileSource::Rule("r1".into())));
    let workspace = resolve_with(None, &[], Some("workspace"), Some("global")).expect("hit");
    assert_eq!(workspace.source, ProfileSource::WorkspaceDefault);
    let global = resolve_with(None, &[], None, Some("global")).expect("hit");
    assert_eq!(global.source, ProfileSource::GlobalDefault);
    assert_eq!(resolve_with(None, &[], None, None), None);
}

#[test]
fn resolver_missing_names_fall_through() {
    let next = resolve_with(Some("gone"), &[("gone", "r1"), ("ruleB", "r2")], None, Some("global")).expect("hit");
    assert_eq!((next.profile.name.as_str(), next.source), ("ruleB", ProfileSource::Rule("r2".into())));
    let global = resolve_with(Some("gone"), &[("gone", "r1")], Some("gone"), Some("global")).expect("hit");
    assert_eq!(global.source, ProfileSource::GlobalDefault);
    assert_eq!(resolve_with(Some("gone"), &[("gone", "r1")], Some("gone"), Some("gone")), None);
}

#[test]
fn default_profile_warning() {
    let known: HashSet<String> = ["a".to_string()].into();
    assert!(default_profile_problems(Some("a"), &known).is_empty());
    assert!(default_profile_problems(None, &known).is_empty());
    assert_eq!(
        default_profile_problems(Some("b"), &known),
        ["default profile \"b\" does not exist, new tabs use the plain settings"]
    );
}

#[test]
fn file_text_round_trips() {
    let profiles = vec![Profile {
        font_size: Some(14.0),
        padding: Some(2.5),
        link_target: Some(LinkTarget::Editor),
        env: env(&[("Z", "1")]),
        ..Profile::new("a")
    }];
    let text = ProfileFile::to_text(&profiles);
    assert!(text.contains("\"fontSize\": 14,"), "{text}");
    assert!(text.contains("\"linkTarget\": \"editor\""));
    assert!(!text.contains("theme"), "unset fields are left out");
    assert!(text.find("\"env\"") < text.find("\"fontSize\""), "keys are sorted");
    assert_eq!(ProfileFile::parse(&text).expect("parses").0, profiles);
}

#[test]
fn load_parses_and_resolves() {
    let text = r##"{"profiles": [
        {"name": "Base", "theme": "Nord", "fontSize": 13, "env": {"A": "1"}},
        {"name": "Prod", "basedOn": "Base", "tabColor": "#ff0000"},
        {"name": "Lost", "basedOn": "Gone"}
    ]}"##;
    let (profiles, problems) = ProfileFile::load(text).unwrap();
    let prod = profiles.iter().find(|p| p.name == "Prod").unwrap();
    assert_eq!(prod.theme.as_deref(), Some("Nord"));
    assert_eq!(prod.font_size, Some(13.0));
    assert_eq!(prod.env, env(&[("A", "1")]));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Gone"));
    assert!(ProfileFile::load("nope").is_err());
}

#[test]
fn windows_brings_shell_profiles() {
    let names = |profiles: &[Profile]| profiles.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&windows_builtins(false)), ["PowerShell", "Command Prompt"]);
    let all = windows_builtins(true);
    assert_eq!(names(&all), ["PowerShell", "Command Prompt", "WSL"]);
    assert_eq!(all[0].launch_spec(None, "/home"), None, "PowerShell is the default shell");
    assert_eq!(all[2].launch_spec(None, "/home").and_then(|s| s.program).as_deref(), Some("wsl.exe ~"));
}

#[test]
fn builtins_never_replace_the_users_profiles() {
    let mine = Profile { shell: Some("pwsh -NoLogo".into()), ..Profile::new("PowerShell") };
    let all = with_builtins(vec![mine.clone()]);
    assert_eq!(all[0], mine);
    assert_eq!(all.iter().filter(|p| p.name == "PowerShell").count(), 1);
    if !cfg!(windows) {
        assert_eq!(all.len(), 1, "only Windows brings profiles");
    }
}
