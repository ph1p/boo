//! The asciicast player: replays a `CastPlayback` into a boo-term grid.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use boo_plugin::egui::{self, Event, FontId, Key, Sense, Ui, Vec2};
use boo_plugin::poll::{waker, Task};
use boo_plugin::style::{Button, ButtonSize, Icon, Space, Type};
use boo_plugin::{ui as kit, PluginContext, Theme};
use boo_term::{TermSize, Terminal};

use crate::cast::{format_time, CastPlayback, Event as CastEvent, DEFAULT_IDLE_LIMIT};
use crate::screen;

pub const SPEEDS: [f64; 6] = [0.25, 0.5, 1.0, 1.5, 2.0, 4.0];
/// The largest font the screen is scaled to (it shrinks to fit the pane).
const MAX_FONT: f32 = 14.0;
/// A unit-size font, measured to scale the screen to its pane.
const MEASURE_FONT: f32 = 1.0;
/// Room under the screen for the playback controls.
const CONTROLS_HEIGHT: f32 = 34.0;
/// The narrowest the seek slider gets.
const SLIDER_MIN_WIDTH: f32 = 60.0;

/// What a key press in the player asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    TogglePlay,
    SeekBy(f64),
    PreviousMarker,
    NextMarker,
    Slower,
    Faster,
    /// Jump to this fraction of the duration.
    Fraction(f64),
    End,
}

/// Maps typed text to a command; text (not key codes) keeps it layout-proof.
pub fn command_for_text(text: &str) -> Option<Command> {
    Some(match text {
        " " | "k" => Command::TogglePlay,
        "j" => Command::SeekBy(-10.0),
        "l" => Command::SeekBy(10.0),
        // QWERTZ puts the brackets behind Option; ö and ä sit where they are on QWERTY.
        "[" | "ö" => Command::PreviousMarker,
        "]" | "ä" => Command::NextMarker,
        "-" => Command::Slower,
        "+" | "=" => Command::Faster,
        "0" => Command::Fraction(0.0),
        d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
            Command::Fraction(f64::from(d.as_bytes()[0] - b'0') / 10.0)
        }
        _ => return None,
    })
}

pub struct Player {
    cast: Arc<CastPlayback>,
    term: Terminal,
    /// Next event to apply.
    index: usize,
    time: f64,
    playing: bool,
    speed: usize,
    last_tick: Option<Instant>,
}

impl Player {
    pub fn new(cast: Arc<CastPlayback>) -> Self {
        let term = Terminal::new(TermSize::new(cast.width, cast.height), 0);
        let mut player = Self { cast, term, index: 0, time: 0.0, playing: true, speed: 2, last_tick: None };
        player.advance();
        player
    }

    pub fn time(&self) -> f64 {
        self.time
    }

    pub fn speed(&self) -> f64 {
        SPEEDS[self.speed]
    }

    pub fn screen_text(&self) -> String {
        self.term.visible_text()
    }

    /// Applies events that are due at the current time.
    fn advance(&mut self) {
        let due = self.cast.due_index(self.time, self.index);
        let cast = Arc::clone(&self.cast);
        apply(&mut self.term, &cast.events[self.index..due]);
        self.index = due;
    }

    /// Moves playback by wall-clock time since the last frame.
    pub fn tick(&mut self, now: Instant) {
        let last = self.last_tick.replace(now);
        if !self.playing {
            return;
        }
        if let Some(last) = last {
            self.time = (self.time + now.duration_since(last).as_secs_f64() * self.speed()).min(self.cast.duration());
        }
        self.advance();
        if self.time >= self.cast.duration() {
            self.playing = false;
        }
    }

    /// Rebuilds the screen at `time` by replaying everything before it at once.
    pub fn seek(&mut self, time: f64) {
        self.time = time.clamp(0.0, self.cast.duration());
        self.term = Terminal::new(TermSize::new(self.cast.width, self.cast.height), 0);
        self.index = 0;
        self.advance();
    }

    pub fn toggle(&mut self) {
        if !self.playing && self.time >= self.cast.duration() {
            self.seek(0.0);
        }
        self.playing = !self.playing;
        self.last_tick = None;
    }

    pub fn run(&mut self, command: Command) {
        let duration = self.cast.duration();
        match command {
            Command::TogglePlay => self.toggle(),
            Command::SeekBy(delta) => self.seek(self.time + delta),
            Command::PreviousMarker => self.seek(self.cast.marker_before(self.time).map_or(0.0, |m| m.time)),
            Command::NextMarker => {
                if let Some(marker) = self.cast.marker_after(self.time) {
                    self.seek(marker.time);
                }
            }
            Command::Slower => self.speed = self.speed.saturating_sub(1),
            Command::Faster => self.speed = (self.speed + 1).min(SPEEDS.len() - 1),
            Command::Fraction(f) => self.seek(duration * f),
            Command::End => self.seek(duration),
        }
    }
}

/// Feeds `events` to `term`, joining output runs into one write.
fn apply(term: &mut Terminal, events: &[crate::cast::TimedEvent]) {
    let mut pending = Vec::new();
    for event in events {
        match &event.event {
            CastEvent::Output(text) => pending.extend_from_slice(text.as_bytes()),
            CastEvent::Resize { columns, rows } => {
                if !pending.is_empty() {
                    term.feed(&pending);
                    pending.clear();
                }
                term.resize(TermSize::new(*columns, *rows));
            }
        }
    }
    if !pending.is_empty() {
        term.feed(&pending);
    }
}

/// A cast tab: loads the file off-thread, then plays it.
pub struct CastTab {
    pub path: PathBuf,
    loading: Option<Task<Result<CastPlayback, String>>>,
    player: Option<Player>,
    error: Option<String>,
}

fn load(path: &Path) -> Result<CastPlayback, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    CastPlayback::parse(&text, None, DEFAULT_IDLE_LIMIT).map_err(|e| e.to_string())
}

impl CastTab {
    pub fn new(path: PathBuf) -> Self {
        Self { path, loading: None, player: None, error: None }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        let theme = cx.theme.clone();
        if self.player.is_none() && self.error.is_none() && self.loading.is_none() {
            let path = self.path.clone();
            self.loading = Some(Task::spawn(Some(waker(ui.ctx())), move || load(&path)));
        }
        if let Some(result) = self.loading.as_mut().and_then(Task::take) {
            self.loading = None;
            match result {
                Ok(cast) => self.player = Some(Player::new(Arc::new(cast))),
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(error) = &self.error {
            ui.add_space(Space::MD);
            kit::error(ui, &theme, error);
            return;
        }
        let Some(player) = self.player.as_mut() else {
            ui.add_space(Space::MD);
            kit::empty(ui, &theme, "Loading…");
            return;
        };
        player.tick(Instant::now());
        if player.playing {
            ui.ctx().request_repaint();
        }

        let space = ui.available_size() - Vec2::new(0.0, CONTROLS_HEIGHT);
        let (rect, response) = ui.allocate_exact_size(space.max(Vec2::ZERO), Sense::click());
        if response.clicked() {
            response.request_focus();
            player.toggle();
        }
        if response.hovered() || response.has_focus() {
            keys(ui, player);
        }
        let size = player.term.size();
        let unit = ui.fonts_mut(|f| {
            let font = FontId::monospace(MEASURE_FONT);
            Vec2::new(f.glyph_width(&font, 'M'), f.row_height(&font))
        });
        let font_size = screen::fit_font(rect.size(), size.cols, size.rows, unit, MAX_FONT);
        let cell = unit * font_size;
        let grid = Vec2::new(cell.x * f32::from(size.cols), cell.y * f32::from(size.rows));
        let origin = rect.center() - grid / 2.0;
        let painter = ui.painter_at(rect);
        screen::paint(&painter, &player.term, origin, cell, &FontId::monospace(font_size), &theme);
        controls(ui, player, &theme, cx, &self.path);
    }
}

fn keys(ui: &mut Ui, player: &mut Player) {
    let mut commands = Vec::new();
    ui.input_mut(|i| {
        let shift = i.modifiers.shift;
        let step = if shift { 1.0 } else { 5.0 };
        if i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft) || i.consume_key(egui::Modifiers::SHIFT, Key::ArrowLeft)
        {
            commands.push(Command::SeekBy(-step));
        }
        if i.consume_key(egui::Modifiers::NONE, Key::ArrowRight)
            || i.consume_key(egui::Modifiers::SHIFT, Key::ArrowRight)
        {
            commands.push(Command::SeekBy(step));
        }
        if i.consume_key(egui::Modifiers::NONE, Key::Home) {
            commands.push(Command::Fraction(0.0));
        }
        if i.consume_key(egui::Modifiers::NONE, Key::End) {
            commands.push(Command::End);
        }
        if i.modifiers.command || i.modifiers.ctrl {
            return;
        }
        for event in &i.events {
            if let Event::Text(text) = event {
                commands.extend(command_for_text(text));
            }
        }
    });
    for command in commands {
        player.run(command);
    }
}

fn controls(ui: &mut Ui, player: &mut Player, theme: &Theme, cx: &mut PluginContext, path: &Path) {
    let duration = player.cast.duration();
    ui.horizontal(|ui| {
        let icon = if player.playing { Icon::Pause } else { Icon::Play };
        if kit::tool_button(ui, icon, "Play/pause (Space)").clicked() {
            player.toggle();
        }
        if !player.cast.markers.is_empty() {
            if kit::tool_button(ui, Icon::SkipBack, "Previous marker ([)").clicked() {
                player.run(Command::PreviousMarker);
            }
            if kit::tool_button(ui, Icon::SkipForward, "Next marker (])").clicked() {
                player.run(Command::NextMarker);
            }
        }
        let label = format!("{} / {}", format_time(player.time()), format_time(duration));
        ui.label(Type::MonoBody.rich(label).color(theme.text_secondary));
        let speed_label = format!("{}\u{00d7}", player.speed());
        if ui.add(Button::plain(speed_label).size(ButtonSize::Sm).tooltip("Speed (- / +)")).clicked() {
            player.speed = (player.speed + 1) % SPEEDS.len();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let path = path.to_string_lossy();
            if kit::tool_button(ui, Icon::Copy, "Copy screen text").clicked() {
                cx.host.copy(&player.screen_text());
                cx.host.toast_kind("Copied", boo_plugin::ToastKind::Success);
            }
            if kit::tool_button(ui, Icon::Folder, "Reveal in file manager").clicked() {
                cx.host.reveal(&path);
            }
            let mut time = player.time;
            ui.spacing_mut().slider_width = (ui.available_width() - Space::MD).max(SLIDER_MIN_WIDTH);
            let slider = ui.add(egui::Slider::new(&mut time, 0.0..=duration.max(0.001)).show_value(false));
            if slider.changed() {
                player.seek(time);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cast() -> Arc<CastPlayback> {
        let text = "{\"version\":2,\"width\":20,\"height\":3}\n[0.1,\"o\",\"one \"]\n[1.0,\"m\",\"mid\"]\n[1.5,\"o\",\"two\"]\n[1.6,\"r\",\"30x4\"]\n[2.0,\"o\",\" three\"]";
        Arc::new(CastPlayback::parse(text, None, DEFAULT_IDLE_LIMIT).unwrap())
    }

    #[test]
    fn plays_seeks_and_resizes() {
        let mut player = Player::new(cast());
        assert_eq!(player.screen_text(), "");
        player.seek(1.5);
        assert_eq!(player.screen_text(), "one two");
        assert_eq!(player.term.size().cols, 20);
        player.run(Command::End);
        assert_eq!(player.screen_text(), "one two three");
        assert_eq!(player.term.size().cols, 30);
        player.seek(0.5);
        assert_eq!(player.screen_text(), "one");
        assert_eq!(player.term.size().cols, 20);
        player.run(Command::NextMarker);
        assert_eq!(player.time(), 1.0);
        player.run(Command::SeekBy(-10.0));
        assert_eq!(player.time(), 0.0);
    }

    #[test]
    fn ticking_follows_speed_and_stops_at_the_end() {
        let mut player = Player::new(cast());
        let start = Instant::now();
        player.tick(start);
        player.run(Command::Faster);
        player.run(Command::Faster);
        assert_eq!(player.speed(), 2.0);
        player.tick(start + std::time::Duration::from_millis(1000));
        assert_eq!(player.time(), 2.0);
        assert!(!player.playing);
        assert_eq!(player.screen_text(), "one two three");
        player.toggle();
        assert!(player.playing);
        assert_eq!(player.time(), 0.0);
        for _ in 0..10 {
            player.run(Command::Slower);
        }
        assert_eq!(player.speed(), 0.25);
    }

    #[test]
    fn keys_map_on_any_layout() {
        assert_eq!(command_for_text(" "), Some(Command::TogglePlay));
        assert_eq!(command_for_text("ä"), Some(Command::NextMarker));
        assert_eq!(command_for_text("5"), Some(Command::Fraction(0.5)));
        assert_eq!(command_for_text("0"), Some(Command::Fraction(0.0)));
        assert_eq!(command_for_text("x"), None);
    }
}
