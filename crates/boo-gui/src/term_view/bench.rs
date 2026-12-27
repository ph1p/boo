//! Frame building for a full 200x60 screen: what one frame of a terminal
//! costs when nothing changed, when one row changed (typing), when the screen
//! scrolled by a line, and when every row is new (`cat` of a large file).
//! Runs headless: egui's pass plus tessellation, no GPU.
//!
//! The timed numbers are printed by the ignored test:
//! `cargo test -p boo-gui --profile profiling frame_bench -- --ignored --nocapture`.
//! The plain test guards the cache: an unchanged frame must stay far
//! cheaper than a frame of new rows.

use std::time::{Duration, Instant};

use boo_term::{TermSize, Terminal};
use eframe::egui::{self, FontId};

use super::{paint_terminal, TermStyle};
use crate::layout::CellMetrics;
use crate::palette::Palette;

const COLS: u16 = 200;
const ROWS: u16 = 60;
/// The terminal font size, in points.
const FONT_SIZE: f32 = 13.0;

struct Bench {
    ctx: egui::Context,
    style: TermStyle,
    rect: egui::Rect,
}

impl Bench {
    fn new() -> Self {
        let ctx = egui::Context::default();
        // Fonts load on the first pass.
        let mut output =
            ctx.run_ui(input(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), |_| {});
        // No GPU takes the font atlas; egui asserts it was handled.
        output.textures_delta.clear();
        let font = FontId::monospace(FONT_SIZE);
        let (advance, row) = ctx.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        let cell = CellMetrics::snapped(advance, row, 1.0);
        let style = TermStyle {
            font,
            bold: None,
            cell,
            palette: Palette::dark(),
            text_dy: ((cell.height - row) / 2.0).round(),
            pixel: 1.0,
            letter_spacing: cell.width - advance,
            background_alpha: 1.0,
            cursor_shape: boo_core::settings::CursorStyle::Block,
            cursor_blink: false,
        };
        let rect = egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(cell.width * f32::from(COLS), cell.height * f32::from(ROWS)),
        );
        Bench { ctx, style, rect }
    }

    /// One frame: egui's pass drawing the terminal, then tessellation, as
    /// eframe does before handing the meshes to the GPU.
    fn frame(&self, term: &mut Terminal) -> Duration {
        let start = Instant::now();
        let mut output = self.ctx.run_ui(input(self.rect), |ui| {
            paint_terminal(ui.painter(), self.rect, term, &self.style, true);
        });
        output.textures_delta.clear();
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        std::hint::black_box(primitives);
        start.elapsed()
    }
}

fn input(rect: egui::Rect) -> egui::RawInput {
    egui::RawInput { screen_rect: Some(rect.expand(1.0)), ..egui::RawInput::default() }
}

/// A 200-column line of colored, partly bold words that differs per `seed`.
fn line(seed: usize) -> String {
    let mut out = String::new();
    let mut col = 0;
    let mut word = seed as u64;
    while col < usize::from(COLS) - 12 {
        word = word.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let color = 31 + (word >> 33) % 7;
        let bold = if (word >> 40).is_multiple_of(5) { "1;" } else { "" };
        let len = 3 + (word >> 45) as usize % 8;
        let text: String = (0..len).map(|i| (b'a' + ((word >> (i * 3)) % 26) as u8) as char).collect();
        out.push_str(&format!("\x1b[{bold}{color}m{text}\x1b[0m "));
        col += len + 1;
    }
    out
}

fn full_screen(term: &mut Terminal, seed: usize) {
    term.feed(b"\x1b[H");
    for row in 0..usize::from(ROWS) {
        let sep = if row + 1 < usize::from(ROWS) { "\r\n" } else { "" };
        term.feed(format!("\x1b[2K{}{sep}", line(seed * 1000 + row)).as_bytes());
    }
}

/// Average frame time of `frames` frames, `change` run before each.
fn measure(
    bench: &Bench,
    term: &mut Terminal,
    frames: usize,
    mut change: impl FnMut(&mut Terminal, usize),
) -> Duration {
    // Warm up: the glyph atlas and caches fill, as after the first frames.
    for i in 0..5 {
        change(term, i);
        bench.frame(term);
    }
    let mut total = Duration::ZERO;
    for i in 0..frames {
        change(term, 1000 + i);
        total += bench.frame(term);
    }
    total / frames as u32
}

struct Numbers {
    unchanged: Duration,
    one_row: Duration,
    scroll: Duration,
    all_new: Duration,
}

fn run(frames: usize) -> Numbers {
    let bench = Bench::new();
    let mut term = Terminal::new(TermSize::new(COLS, ROWS), 1000);
    full_screen(&mut term, 0);
    let unchanged = measure(&bench, &mut term, frames, |_, _| {});
    let one_row = measure(&bench, &mut term, frames, |t, i| {
        t.feed(format!("\x1b[30;1H{}", (b'a' + (i % 26) as u8) as char).as_bytes());
    });
    let scroll = measure(&bench, &mut term, frames, |t, i| {
        t.feed(format!("\x1b[{ROWS};1H\r\n{}", line(i)).as_bytes());
    });
    let all_new = measure(&bench, &mut term, frames, |t, i| full_screen(t, i + 1));
    Numbers { unchanged, one_row, scroll, all_new }
}

#[test]
#[ignore = "timing: run with --ignored --nocapture, ideally in --profile profiling"]
fn frame_bench() {
    let n = run(200);
    println!(
        "frame_bench {COLS}x{ROWS}: unchanged {:?}  one row {:?}  scroll {:?}  all new {:?}",
        n.unchanged, n.one_row, n.scroll, n.all_new
    );
}

#[test]
fn unchanged_frames_are_cheap() {
    let n = run(20);
    assert!(
        n.unchanged * 3 < n.all_new,
        "an unchanged frame ({:?}) should cost a fraction of a new screen ({:?})",
        n.unchanged,
        n.all_new
    );
}

/// A window edge drag: the screen width swings between 800 and 1400 points
/// every frame. Compares resizing the terminal on every frame (what the app
/// did) with holding it until the size settles (what it does now), then
/// checks the settled terminal has the final size.
#[test]
#[ignore = "timing: run with --ignored --nocapture, ideally in --profile profiling"]
fn resize_storm_bench() {
    const STORM: usize = 120;
    const SETTLE: usize = 10;
    let bench = Bench::new();
    let cell = bench.style.cell;
    let width = |i: usize| 800.0 + 600.0 * ((i as f32 * 0.35).sin() * 0.5 + 0.5);
    let grid = |w: f32| crate::layout::grid_size(w, 600.0, cell);
    let frame = |bench: &Bench, term: &mut Terminal, w: f32| {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, 600.0));
        let start = Instant::now();
        let mut output = bench.ctx.run_ui(input(rect), |ui| {
            paint_terminal(ui.painter(), rect, term, &bench.style, true);
        });
        output.textures_delta.clear();
        std::hint::black_box(bench.ctx.tessellate(output.shapes, output.pixels_per_point));
        start.elapsed()
    };

    for (name, held) in [("resize every frame", false), ("held until settled", true)] {
        let mut term = Terminal::new(TermSize::new(COLS, ROWS), 1000);
        for seed in 0..3 {
            full_screen(&mut term, seed);
        }
        let mut times = Vec::new();
        for i in 0..STORM + SETTLE {
            let w = if i < STORM { width(i) } else { width(STORM - 1) };
            let start = Instant::now();
            // Held: only the first settled frame fits, as the debounce does.
            if !held || i == STORM + 1 {
                term.resize(grid(w));
            }
            let resize = start.elapsed();
            times.push(resize + frame(&bench, &mut term, w));
        }
        let storm: Duration = times[..STORM].iter().sum::<Duration>() / STORM as u32;
        let worst = times.iter().max().copied().unwrap_or_default();
        println!("resize_storm_bench {name}: storm avg {storm:?}  worst {worst:?}");
        let last = grid(width(STORM - 1));
        assert_eq!(term.size().cols, last.cols, "terminal not fitted to the final width after settle");
        assert_eq!(term.size().rows, last.rows);
    }
}
