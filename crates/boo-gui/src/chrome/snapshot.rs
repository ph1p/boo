//! Offscreen snapshots of chrome parts, for looking at them without the app.
//!
//! [`Shot`] draws a closure into an egui context set up as the window sets
//! up its own (the system UI font, the icon font, a built-in theme's style
//! and tokens), renders it with wgpu at 2x and writes a PNG. The tests that
//! use it are `#[ignore]`d: they need a GPU adapter, which CI does not
//! have. Run them with
//!
//! ```sh
//! BOO_SNAPSHOT_DIR=/some/dir cargo test -p boo-gui snapshot -- --ignored
//! ```
//!
//! Without `BOO_SNAPSHOT_DIR` the PNGs go to `target/snapshots`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use eframe::egui::{self, Pos2, Vec2};
use egui_kittest::Harness;

use super::model::Model;
use super::{Cx, Tokens};
use crate::core::{GuiCore, Options};
use crate::visuals::Applied;

/// Where the PNGs go: `BOO_SNAPSHOT_DIR`, else `target/snapshots`.
pub fn out_dir() -> PathBuf {
    std::env::var_os("BOO_SNAPSHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/snapshots"))
}

/// One core for every snapshot: a private home in the temp dir, its own
/// socket, nothing saved. Parts only read settings from it.
pub fn core() -> &'static GuiCore {
    static CORE: OnceLock<GuiCore> = OnceLock::new();
    CORE.get_or_init(|| {
        let home = std::env::temp_dir().join(format!("boo-snapshot-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("snapshot home");
        let mut options = Options::new(boo_app::BooPaths::new(&home));
        options.socket = Some(home.join("boo.sock"));
        GuiCore::start(options).expect("snapshot core")
    })
}

/// A model with an empty workspace, for parts that read it.
pub fn model() -> Model {
    Model::new(crate::actions::new_workspace("/tmp"), "/tmp".into())
}

/// The style and tokens of a built-in theme (`Boo Dark`, `Boo Light`).
pub fn theme(name: &str) -> (Arc<Applied>, Tokens) {
    let applied = Arc::new(Applied::new(boo_app::themes::find(name).clone(), false));
    let tokens = Tokens::from_theme(&applied.plugin);
    (applied, tokens)
}

/// One picture: `size` points at 2x, in `theme`, the pointer at `pointer`.
pub struct Shot<'a> {
    pub name: &'a str,
    pub theme: &'a str,
    pub size: Vec2,
    pub pointer: Option<Pos2>,
}

impl Shot<'_> {
    /// Draws `draw` for a few frames (so hover fades settle) and writes
    /// `<out_dir>/<name>.png`. Returns its path.
    pub fn render(&self, model: &Model, mut draw: impl FnMut(&mut egui::Ui, &Cx)) -> PathBuf {
        // Parts that read the theme from the shared core (the plugin host
        // does, through `visuals::current`) must see this shot's theme, so
        // shots take turns and each puts its theme into the core first.
        static TURN: Mutex<()> = Mutex::new(());
        let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        core().write_settings(|s| {
            s.set_auto_theme(false);
            s.set_theme_name(self.theme);
        });
        let (applied, tokens) = theme(self.theme);
        let setup = applied.clone();
        let mut harness = Harness::builder()
            .with_size(self.size)
            .with_pixels_per_point(2.0)
            .with_step_dt(1.0 / 30.0)
            .allow_missing_glyphs()
            .with_context_setup(move |ctx| {
                crate::fonts::install_fallbacks(ctx);
                crate::visuals::apply_style(ctx, &setup.style);
                setup.plugin.install(ctx);
            })
            .wgpu()
            .build_ui(|ui| {
                let cx = Cx { model, tokens: &tokens, core: core(), discard: None };
                ui.painter().rect_filled(ui.max_rect(), 0.0, tokens.window);
                draw(ui, &cx);
            });
        if let Some(pointer) = self.pointer {
            harness.hover_at(pointer);
        }
        // Enough frames for a hover fade (Motion::HOVER) to finish.
        harness.run_steps(8);
        let image = harness.render().expect("wgpu render");
        let dir = out_dir();
        std::fs::create_dir_all(&dir).expect("snapshot dir");
        let path = dir.join(format!("{}.png", self.name));
        image.save(&path).expect("write png");
        path
    }

    /// Draws `draw` for `frames` frames, `dt` seconds apart, with `before`
    /// up to frame `switch` and `after` from then on, and writes
    /// `<out_dir>/<name>-NN.png` for every frame from `switch` on: a
    /// filmstrip of the animation the change sets off. Returns the paths.
    pub fn film(
        &self,
        before: &Model,
        after: &Model,
        switch: usize,
        frames: usize,
        dt: f32,
        mut draw: impl FnMut(&mut egui::Ui, &Cx),
    ) -> Vec<PathBuf> {
        static TURN: Mutex<()> = Mutex::new(());
        let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        core().write_settings(|s| {
            s.set_auto_theme(false);
            s.set_theme_name(self.theme);
        });
        let (applied, tokens) = theme(self.theme);
        let setup = applied.clone();
        let frame = std::cell::Cell::new(0usize);
        let mut harness = Harness::builder()
            .with_size(self.size)
            .with_pixels_per_point(2.0)
            .with_step_dt(dt)
            .allow_missing_glyphs()
            .with_context_setup(move |ctx| {
                crate::fonts::install_fallbacks(ctx);
                crate::visuals::apply_style(ctx, &setup.style);
                setup.plugin.install(ctx);
            })
            .wgpu()
            .build_ui(|ui| {
                // The harness turns animations off; the film is of one.
                let seconds = crate::visuals::native::ANIMATION_SECONDS;
                boo_plugin::style::Motion::sync(ui.ctx(), false, seconds);
                let model = if frame.get() < switch { before } else { after };
                let cx = Cx { model, tokens: &tokens, core: core(), discard: None };
                ui.painter().rect_filled(ui.max_rect(), 0.0, tokens.window);
                draw(ui, &cx);
            });
        if let Some(pointer) = self.pointer {
            harness.hover_at(pointer);
        }
        let dir = out_dir();
        std::fs::create_dir_all(&dir).expect("snapshot dir");
        let mut paths = Vec::new();
        for n in 0..frames {
            frame.set(n);
            harness.step();
            if n >= switch {
                let image = harness.render().expect("wgpu render");
                let path = dir.join(format!("{}-{:02}.png", self.name, n - switch));
                image.save(&path).expect("write png");
                paths.push(path);
            }
        }
        paths
    }
}
