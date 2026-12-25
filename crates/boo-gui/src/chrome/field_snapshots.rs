//! Pictures of text fields at rest and focused, in Boo Dark and Boo Light.
//! `#[ignore]`d (they need a GPU); see [`super::snapshot`]:
//!
//! ```sh
//! BOO_SNAPSHOT_DIR=/some/dir cargo test -p boo-gui field_snapshots -- --ignored
//! ```

use boo_plugin::style::{focus_ring, Space, Type};
use eframe::egui::{self, vec2};

use super::snapshot::{self, Shot};

#[test]
#[ignore = "needs a GPU; writes PNGs to BOO_SNAPSHOT_DIR"]
fn field_snapshots() {
    let model = snapshot::model();
    for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
        let shot = Shot { name: &format!("fields-{suffix}"), theme, size: vec2(420.0, 130.0), pointer: None };
        let (mut rest, mut focused) = (String::new(), String::from("feat/rust-port"));
        let path = shot.render(&model, |ui, _cx| {
            ui.add_space(Space::LG);
            ui.horizontal(|ui| {
                ui.add_space(Space::LG);
                ui.vertical(|ui| {
                    ui.set_width(380.0);
                    for (text, focus) in [(&mut rest, false), (&mut focused, true)] {
                        let field = ui.add(
                            egui::TextEdit::singleline(text)
                                .hint_text("Switch to or create a branch\u{2026}")
                                .font(Type::Body.font())
                                .margin(Space::margin_xy(Space::SM, Space::XS))
                                .desired_width(f32::INFINITY),
                        );
                        focus_ring(ui, &field);
                        if focus {
                            field.request_focus();
                        }
                        ui.add_space(Space::MD);
                    }
                });
            });
        });
        eprintln!("{}", path.display());
    }
}

/// The Markdown preview's find bar: empty, with matches, without, and in a
/// narrow pane.
#[test]
#[cfg(feature = "viewer-markdown")]
#[ignore = "needs a GPU; writes PNGs to BOO_SNAPSHOT_DIR"]
fn markdown_find_snapshots() {
    use boo_plugin::{ContentState, ContentType, ContentViewer, Id, PluginContext, RecordingHost, TerminalContext};
    use boo_plugin_viewer_markdown::{MarkdownViewer, FIND_PREFIX};

    let model = snapshot::model();
    let file = snapshot::out_dir().join("find.md");
    std::fs::create_dir_all(snapshot::out_dir()).expect("snapshot dir");
    std::fs::write(&file, "# Terminal\n\nA terminal for agents.\n\n```sh\nopen terminal\n```\n").expect("write");
    let state = ContentState::for_file(&file.to_string_lossy(), ContentType::MarkdownPreview).expect("markdown");
    for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
        for (name, query, width) in [
            ("empty", "", 700.0),
            ("hits", "terminal", 700.0),
            ("miss", "nothing", 700.0),
            ("narrow", "terminal", 320.0),
        ] {
            let shot = Shot { name: &format!("find-{name}-{suffix}"), theme, size: vec2(width, 240.0), pointer: None };
            let (mut viewer, id, mut frame) = (MarkdownViewer::default(), Id::new(), 0);
            let path = shot.render(&model, |ui, cx| {
                let (terminal, mut host) = (TerminalContext::default(), RecordingHost::new());
                let mut plugin = PluginContext::new("markdown", &terminal, &cx.tokens.theme, &mut host);
                // The file loads on a thread; open the bar once it is there.
                std::thread::sleep(std::time::Duration::from_millis(20));
                frame += 1;
                if frame == 4 {
                    viewer.run_command(&format!("{FIND_PREFIX}{id}"), &mut plugin);
                }
                if frame == 6 && !query.is_empty() {
                    ui.input_mut(|i| i.events.push(egui::Event::Text(query.into())));
                }
                viewer.show(ui, id, &state, &mut plugin);
            });
            eprintln!("{}", path.display());
        }
    }
}
