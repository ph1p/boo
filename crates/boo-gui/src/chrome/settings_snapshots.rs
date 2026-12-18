//! Pictures of the settings Theme page (the theme cards), following the
//! system and with a fixed theme, in Boo Dark and Boo Light. `#[ignore]`d
//! (they need a GPU); see [`super::snapshot`]:
//!
//! ```sh
//! BOO_SNAPSHOT_DIR=/some/dir cargo test -p boo-gui settings_snapshots -- --ignored
//! ```

use boo_plugin::serde_json::json;
use boo_plugin::{NativeFrame, PluginContext, RecordingHost, TerminalContext, Window};
use boo_plugin_windows::settings_model::Section;
use boo_plugin_windows::settings_window::{self, SettingsWindow};
use eframe::egui::vec2;

use super::snapshot::{self, Shot};

/// A host with every built-in theme's real preview colors and `settings`.
fn host(settings: &[(&str, boo_plugin::serde_json::Value)]) -> RecordingHost {
    let mut host = RecordingHost::new();
    host.commands = crate::app_commands::commands();
    for theme in boo_app::themes::builtin::all() {
        host.theme_previews.insert(theme.name.clone(), crate::visuals::theme_preview(theme));
    }
    for (key, value) in settings {
        host.app_settings.insert((*key).into(), value.clone());
    }
    host
}

fn shoot(name: &str, theme_name: &str, mut host: RecordingHost) -> std::path::PathBuf {
    let (applied, _) = snapshot::theme(theme_name);
    let theme = applied.plugin.clone();
    let terminal = TerminalContext::local("/tmp");
    let mut window = SettingsWindow::default();
    settings_window::open_at(&mut host, Section::Theme);
    window.opened(&mut PluginContext::new("windows", &terminal, &theme, &mut host));
    let shot = Shot { name, theme: theme_name, size: vec2(760.0, 1100.0), pointer: None };
    shot.render(&snapshot::model(), |ui, _| {
        let mut open = true;
        let mut cx = PluginContext::new("windows", &terminal, &theme, &mut host);
        window.show_native(ui, NativeFrame::default(), &mut open, &mut cx);
    })
}

#[test]
#[ignore = "needs a GPU adapter; run with --ignored"]
fn settings_theme_page() {
    for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
        let following = host(&[
            ("autoTheme", json!(true)),
            ("lightThemeName", json!("Boo Light")),
            ("darkThemeName", json!("Boo Dark")),
        ]);
        let path = shoot(&format!("settings-theme-follow-{suffix}"), theme, following);
        eprintln!("{}", path.display());
        let fixed = host(&[("autoTheme", json!(false)), ("themeName", json!(theme))]);
        let path = shoot(&format!("settings-theme-fixed-{suffix}"), theme, fixed);
        eprintln!("{}", path.display());
    }
}

/// A home with profiles, rules and two recordings for the pages that read
/// files.
fn sample_home() -> std::path::PathBuf {
    let home = std::env::temp_dir().join(format!("boo-settings-shots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let boo = home.join(".boo");
    std::fs::create_dir_all(boo.join("recordings")).unwrap();
    std::fs::write(
        boo.join("profiles.json"),
        r##"{"profiles":[{"name":"Production","theme":"Boo Dark","badge":"PROD","tabColor":"#E5534B"},
            {"name":"Work","basedOn":"Production","fontSize":14,"cwd":"~/work"}]}"##,
    )
    .unwrap();
    std::fs::write(
        boo.join("rules.json"),
        r#"{"rules":[{"id":"prod-ssh","when":{"host":"*.prod"},"then":{"profile":"Production"}},
            {"id":"build-errors","when":{"output":"error: (\\w+)"},"then":[{"notify":{"title":"Build failed"}},{"markTab":true}]},
            {"id":"old","enabled":false,"when":{"cwd":"~/legacy/**"},"then":{"profile":"Gone"}}]}"#,
    )
    .unwrap();
    for (name, seconds) in [("deploy.cast", 42.5), ("tests.cast", 7.0)] {
        let cast =
            format!("{{\"version\":2,\"width\":80,\"height\":24}}\n[0.1,\"o\",\"$ \"]\n[{seconds},\"o\",\"done\"]\n");
        std::fs::write(boo.join("recordings").join(name), cast).unwrap();
    }
    home
}

/// Every settings page, plus the profile, rule and theme editors open, in
/// Boo Dark and Boo Light.
#[test]
#[ignore = "needs a GPU adapter; run with --ignored"]
fn settings_every_page() {
    let home = sample_home();
    let custom = json!([{
        "name": "Harbor", "foreground": {"r": 220, "g": 223, "b": 228}, "background": {"r": 16, "g": 32, "b": 44},
        "cursor": {"r": 255, "g": 200, "b": 87}, "selectionHex": "#2B4A5E",
        "ansiColors": (0..16).map(|i| json!({"r": 40 + i * 12, "g": 90 + i * 8, "b": 200 - i * 9})).collect::<Vec<_>>(),
    }]);
    for (theme_name, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
        let pages = Section::ALL.into_iter().map(|s| (s, None)).chain([
            (Section::Profiles, Some("edit")),
            (Section::Rules, Some("edit")),
            (Section::Theme, Some("edit")),
        ]);
        for (section, editor) in pages {
            let mut host = host(&[
                ("autoTheme", json!(false)),
                ("themeName", json!(theme_name)),
                ("customThemesV2", custom.clone()),
                ("defaultProfile", json!("Work")),
            ]);
            let (applied, _) = snapshot::theme(theme_name);
            let theme = applied.plugin.clone();
            let terminal = TerminalContext::local("/tmp");
            let mut window = SettingsWindow::default();
            *window.pages_mut() = boo_plugin_windows::settings_pages::Pages::with_home(&home);
            settings_window::open_at(&mut host, section);
            window.opened(&mut PluginContext::new("windows", &terminal, &theme, &mut host));
            if editor.is_some() {
                let pages = window.pages_mut();
                match section {
                    Section::Profiles => pages.profiles.add(),
                    Section::Rules => pages.rules.add(),
                    _ => pages.themes.create(&host),
                }
            }
            let name = format!(
                "settings-{}{}-{suffix}",
                format!("{section:?}").to_lowercase(),
                editor.map(|e| format!("-{e}")).unwrap_or_default()
            );
            let shot = Shot { name: &name, theme: theme_name, size: vec2(760.0, 1300.0), pointer: None };
            let path = shot.render(&snapshot::model(), |ui, _| {
                let mut open = true;
                let mut cx = PluginContext::new("windows", &terminal, &theme, &mut host);
                window.show_native(ui, NativeFrame::default(), &mut open, &mut cx);
            });
            eprintln!("{}", path.display());
        }
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// The About window at its fixed size, under a macOS title band, in Boo Dark
/// and Boo Light.
#[test]
#[ignore = "needs a GPU adapter; run with --ignored"]
fn about_window() {
    use boo_plugin_windows::about::About;
    for (theme_name, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
        let mut host = host(&[]);
        let (applied, _) = snapshot::theme(theme_name);
        let theme = applied.plugin.clone();
        let terminal = TerminalContext::local("/tmp");
        let native = About.native().expect("a native window");
        let frame = NativeFrame { title_bar: 28.0, leading_inset: 72.0, ..NativeFrame::default() };
        let name = format!("about-{suffix}");
        let shot = Shot { name: &name, theme: theme_name, size: vec2(native.size[0], native.size[1]), pointer: None };
        let path = shot.render(&snapshot::model(), |ui, _| {
            let mut open = true;
            let mut cx = PluginContext::new("windows", &terminal, &theme, &mut host);
            About.show_native(ui, frame, &mut open, &mut cx);
        });
        eprintln!("{}", path.display());
    }
}
