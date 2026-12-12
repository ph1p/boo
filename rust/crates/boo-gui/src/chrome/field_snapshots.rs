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
