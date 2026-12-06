//! An agent's history: its backend events (state changes, tasks, merges)
//! and the turns of its transcript, with the tools each turn ran, flagged
//! loops and failures, and what each turn cost.
//!
//! A native window: the agents on a sidebar island, the picked agent's
//! summary and its Events, Files and Turns as panels that fold.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use boo_core::agents::timeline::{AgentTimeline, TimelineStore, Turn};
use boo_plugin::egui::{self, pos2, vec2, Rect, Sense, Stroke, Ui};
use boo_plugin::style::{Icon, IconSize, Radius, Segmented, Size, Space, Type};
use boo_plugin::{poll, ui, NativeFrame, NativeWindow, PluginContext, Poller, Theme, Window};

use crate::fetch;
use crate::model::{
    self, cost_fraction, format_cost, relative_time, timeline_subtitle, timeline_totals, turn_failures, turn_has_loop,
    turn_icon, turn_meta, visible_turns, AgentRow,
};
use crate::state::{Need, Shared};
use crate::widgets::{agent_row, badge, dim, now, state_color, tone_color};
use crate::TIMELINE_WINDOW;

type Loaded = Arc<Result<AgentTimeline, String>>;

/// The size the window opens at, and the smallest it gets.
const SIZE: [f32; 2] = [980.0, 700.0];
const MIN_SIZE: [f32; 2] = [700.0, 460.0];
/// The sidebar island with the agents.
const SIDEBAR_WIDTH: f32 = 260.0;
/// The column of event times.
const TIME_COLUMN: egui::Vec2 = vec2(64.0, 16.0);
/// A turn's share of the cost, as a bar.
const COST_BAR: egui::Vec2 = vec2(60.0, 4.0);
/// How many files the Files panel lists before "+N more".
const FILES_SHOWN: usize = 24;

pub struct TimelineWindow {
    shared: Shared,
    store: Arc<Mutex<TimelineStore>>,
    timeline: Poller<Loaded>,
    /// The tab of the agent shown.
    selected: Option<String>,
    problems_only: bool,
    expanded: HashSet<usize>,
}

impl TimelineWindow {
    pub fn new(shared: Shared) -> Self {
        TimelineWindow {
            shared,
            store: Arc::new(Mutex::new(TimelineStore::default())),
            timeline: Poller::new(Duration::from_secs(3)),
            selected: None,
            problems_only: false,
            expanded: HashSet::new(),
        }
    }

    /// The agents to pick from, the shown one highlighted.
    fn agent_list(&mut self, ui: &mut Ui, theme: &Theme, rows: &[AgentRow]) {
        egui::ScrollArea::vertical().id_salt("agents.timeline.agents").auto_shrink([false, false]).show(ui, |ui| {
            if !ui::collapsible(ui, theme, "agents.timeline.agents", "Agents", Some(rows.len())) {
                return;
            }
            if rows.is_empty() {
                ui::empty(ui, theme, "No agents are running.");
            }
            for row in rows {
                let selected = self.selected.as_ref() == Some(&row.item.tab_id);
                let response = ui.scope(|ui| agent_row(ui, theme, row)).inner;
                if selected {
                    let stroke = Stroke::new(1.5, theme.accent);
                    ui.painter().rect_stroke(response.rect, Radius::CONTROL, stroke, egui::StrokeKind::Inside);
                }
                if response.clicked() && !selected {
                    self.selected = Some(row.item.tab_id.clone());
                    self.expanded.clear();
                }
            }
        });
    }

    /// The header: what the agent did, its state and totals; the filter and
    /// Refresh on the right.
    fn header(&mut self, ui: &mut Ui, theme: &Theme, row: &AgentRow, timeline: Option<&AgentTimeline>) {
        let label = row.item.name();
        ui.horizontal(|ui| {
            ui.set_min_height(Size::CONTROL_LG);
            ui.spacing_mut().item_spacing.x = Space::SM;
            ui.label(Icon::Bot.rich(IconSize::STANDARD).color(state_color(theme, row.item.state)));
            let title = timeline.and_then(|timeline| timeline.title.clone()).unwrap_or_else(|| label.clone());
            ui.add(egui::Label::new(Type::Headline.rich(title).color(theme.text)).truncate());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::tool_button(ui, Icon::RefreshCw, "Refresh").clicked() {
                    self.timeline.refresh();
                }
                let filter =
                    Segmented::new(&mut self.problems_only).option(false, "All Turns").option(true, "Loops & Failures");
                ui.add(filter);
            });
        });
        let subtitle = match timeline {
            Some(timeline) => timeline_subtitle(timeline, &label, now()),
            None => row.item.state.label().to_string(),
        };
        ui.label(Type::Caption.rich(subtitle).color(theme.text_secondary));
        let Some(timeline) = timeline else { return };
        ui.add_space(Space::SM);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(Space::SM, Space::XS);
            ui.label(Type::ControlStrong.rich(timeline_totals(timeline)).color(theme.text));
            let turns = timeline.turns.len();
            badge(ui, &format!("{turns} turn{}", if turns == 1 { "" } else { "s" }), theme.text_secondary);
            badge(ui, &format!("{} tool calls", timeline.tool_count()), theme.text_secondary);
            let loops = timeline.loop_count();
            if loops > 0 {
                badge(ui, &format!("{loops} repeated call{}", if loops == 1 { "" } else { "s" }), theme.yellow);
            }
            if timeline.subagent_cost > 0.0 {
                let cost = format_cost(timeline.subagent_cost, timeline.cost_is_exact);
                badge(ui, &format!("subagents {cost}"), theme.text_secondary);
            }
        });
    }

    fn files(&self, ui: &mut Ui, theme: &Theme, timeline: &AgentTimeline) {
        if timeline.files.is_empty() {
            return;
        }
        ui.add_space(Space::SM);
        if !ui::collapsible(ui, theme, "agents.timeline.files", "Files Edited", Some(timeline.files.len())) {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(Space::XS, Space::XS);
            for (path, edits) in timeline.files.iter().take(FILES_SHOWN) {
                let (name, _) = model::split_path(path);
                let text = if *edits > 1 { format!("{name} \u{00D7}{edits}") } else { name.to_string() };
                badge(ui, &text, theme.blue).on_hover_text(path);
            }
            if timeline.files.len() > FILES_SHOWN {
                dim(ui, theme, &format!("+{} more", timeline.files.len() - FILES_SHOWN));
            }
        });
    }

    fn events(&self, ui: &mut Ui, theme: &Theme, tab_id: &str) {
        let shared = self.shared.borrow();
        let events: Vec<_> = shared.events.for_tab(tab_id).rev().take(30).collect();
        if events.is_empty() {
            return;
        }
        ui.add_space(Space::SM);
        if !ui::collapsible(ui, theme, "agents.timeline.events", "Events", Some(events.len())) {
            return;
        }
        let now = now();
        for event in events {
            ui.horizontal(|ui| {
                ui.add_space(Space::XS);
                ui.add_sized(
                    TIME_COLUMN,
                    egui::Label::new(Type::Caption.rich(relative_time(now, event.time)).color(theme.text_secondary)),
                );
                ui.label(Type::Body.rich(event.describe()).color(tone_color(theme, event.tone())));
            });
        }
        if shared.events.missed {
            dim(ui, theme, "Some older events were dropped.");
        }
    }

    fn turns(&mut self, ui: &mut Ui, theme: &Theme, timeline: &AgentTimeline) {
        let turns = visible_turns(timeline, self.problems_only);
        ui.add_space(Space::SM);
        if !ui::collapsible(ui, theme, "agents.timeline.turns", "Turns", Some(turns.len())) {
            return;
        }
        if turns.is_empty() {
            let text = if self.problems_only { "No loops or failures." } else { "No turns yet." };
            ui::empty(ui, theme, text);
        }
        for turn in turns {
            self.turn(ui, theme, timeline, turn);
        }
    }

    fn turn(&mut self, ui: &mut Ui, theme: &Theme, timeline: &AgentTimeline, turn: &Turn) {
        let looped = turn_has_loop(turn);
        let failures = turn_failures(turn);
        let fill = if looped { theme.yellow.gamma_multiply(0.08) } else { theme.raised };
        let stroke = Stroke::new(1.0 / ui.ctx().pixels_per_point(), theme.border);
        egui::Frame::new().fill(fill).stroke(stroke).corner_radius(Radius::CONTROL).inner_margin(Space::MD).show(
            ui,
            |ui| {
                ui.set_width(ui.available_width());
                let expanded = self.expanded.contains(&turn.id);
                ui.horizontal(|ui| {
                    ui.label(turn_icon(turn.kind).rich(IconSize::INLINE).color(theme.accent));
                    let prompt = if turn.prompt.is_empty() { "(no prompt)" } else { turn.prompt.as_str() };
                    let shown = if expanded { prompt.to_string() } else { first_line(prompt, 140) };
                    let response = ui.add(
                        egui::Label::new(Type::BodyStrong.rich(shown).color(theme.text))
                            .wrap()
                            .sense(egui::Sense::click()),
                    );
                    if response.on_hover_text("Click to expand").clicked() {
                        if expanded {
                            self.expanded.remove(&turn.id);
                        } else {
                            self.expanded.insert(turn.id);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    dim(ui, theme, &turn_meta(turn));
                    if turn.cost > 0.0 {
                        dim(ui, theme, &format!("\u{00B7} {}", format_cost(turn.cost, false)));
                        let fraction = cost_fraction(turn, timeline);
                        let (rect, _) = ui.allocate_exact_size(COST_BAR, egui::Sense::hover());
                        ui.painter().rect_filled(rect, Space::XXS, theme.border);
                        let mut bar = rect;
                        bar.set_width(rect.width() * fraction);
                        ui.painter().rect_filled(bar, Space::XXS, theme.accent);
                    }
                    if turn.interrupted {
                        badge(ui, "interrupted", theme.red);
                    }
                    if looped {
                        badge(ui, "loop", theme.yellow);
                    }
                    if failures > 0 {
                        badge(ui, &format!("{failures} failed"), theme.red);
                    }
                });
                let limit = if expanded { usize::MAX } else { 6 };
                for tool in turn.tools.iter().take(limit) {
                    ui.horizontal(|ui| {
                        ui.add_space(Space::XL);
                        let color = if tool.is_loop() { theme.yellow } else { theme.text_secondary };
                        ui.label(Type::MonoBody.rich(&tool.name).color(color));
                        if tool.count > 1 {
                            ui.label(Type::Body.rich(format!("\u{00D7}{}", tool.count)).color(color));
                        }
                        if tool.failures > 0 {
                            ui.label(Type::Body.rich(format!("{} failed", tool.failures)).color(theme.red));
                        }
                        ui.add(
                            egui::Label::new(
                                Type::Body.rich(first_line(&tool.summary, 120)).color(theme.text_secondary),
                            )
                            .truncate(),
                        );
                    });
                }
                if !expanded && turn.tools.len() > limit {
                    dim(ui, theme, &format!("    +{} more tools", turn.tools.len() - limit));
                }
                if let Some(reply) = &turn.reply {
                    ui.add_space(Space::XXS);
                    let text = if expanded { reply.clone() } else { first_line(reply, 200) };
                    ui.add(egui::Label::new(Type::Body.rich(text).color(theme.foreground)).wrap());
                }
            },
        );
        ui.add_space(Space::XS);
    }
}

/// The first line of `text`, cut at `limit` characters.
fn first_line(text: &str, limit: usize) -> String {
    let line = text.lines().find(|line| !line.trim().is_empty()).unwrap_or("").trim();
    let multiline = text.trim().lines().nth(1).is_some();
    if line.chars().count() > limit {
        format!("{}\u{2026}", line.chars().take(limit).collect::<String>())
    } else if multiline {
        format!("{line} \u{2026}")
    } else {
        line.to_string()
    }
}

impl Window for TimelineWindow {
    fn id(&self) -> &'static str {
        TIMELINE_WINDOW
    }

    fn title(&self) -> &'static str {
        "Agent Timeline"
    }

    fn command_title(&self) -> Option<&'static str> {
        Some("Agents: Show Timeline")
    }

    fn native(&self) -> Option<NativeWindow> {
        Some(NativeWindow::new(SIZE, MIN_SIZE))
    }

    fn island(&self) -> bool {
        true
    }

    fn icon(&self) -> &'static str {
        "clock"
    }

    fn opened(&mut self, _cx: &mut PluginContext) {
        self.shared.borrow_mut().invalidate();
        self.timeline.refresh();
    }

    fn show_native(&mut self, ui: &mut Ui, frame: NativeFrame, _open: &mut bool, cx: &mut PluginContext) {
        let rows = {
            let mut shared = self.shared.borrow_mut();
            shared.refresh(cx.host, Need::ALL);
            if let Some(focus) = shared.timeline_focus.take() {
                if self.selected.as_ref() != Some(&focus) {
                    self.expanded.clear();
                }
                self.selected = Some(focus);
            }
            shared.rows()
        };
        if self.selected.as_ref().is_none_or(|tab| !rows.iter().any(|row| &row.item.tab_id == tab)) {
            self.selected = rows.first().map(|row| row.item.tab_id.clone());
        }
        let row = rows.iter().find(|row| Some(&row.item.tab_id) == self.selected.as_ref()).cloned();
        match row.as_ref().and_then(|row| row.item.session_id.clone()) {
            Some(session) => {
                let store = self.store.clone();
                self.timeline.poll(&session, Some(poll::waker(ui.ctx())), move |session| {
                    Arc::new(fetch::load_timeline(&store, &session))
                });
            }
            None => self.timeline.reset(),
        }
        let loaded = self.timeline.value().cloned();
        let theme = cx.theme;

        let body = ui::native_backdrop(ui, frame, theme, self.title());
        let split = body.left() + SIDEBAR_WIDTH;
        let side = Rect::from_min_max(body.min, pos2(split, body.bottom()));
        let main = Rect::from_min_max(pos2(split + Space::GAP, body.top()), body.max);
        ui::island(ui, side, theme.surface.gamma_multiply(frame.island_alpha), theme);
        ui::island(ui, main, theme.surface, theme);
        ui::in_rect(ui, side.shrink(Space::SM), |ui| self.agent_list(ui, theme, &rows));

        ui::in_rect(ui, main.shrink(Space::CONTENT_INSET), |ui| {
            let Some(row) = row else {
                ui::empty(ui, theme, "Pick an agent to see what it did.");
                return;
            };
            let timeline = match loaded.as_deref() {
                Some(Ok(timeline)) => Some(timeline),
                _ => None,
            };
            self.header(ui, theme, &row, timeline);
            ui.add_space(Space::SM);
            separator(ui, theme);
            egui::ScrollArea::vertical().id_salt("agents.timeline.body").auto_shrink([false, false]).show(ui, |ui| {
                match loaded.as_deref() {
                    Some(Ok(timeline)) => {
                        self.events(ui, theme, &row.item.tab_id);
                        self.files(ui, theme, timeline);
                        self.turns(ui, theme, timeline);
                    }
                    Some(Err(error)) => {
                        ui.add_space(Space::SM);
                        ui::error(ui, theme, error);
                        self.events(ui, theme, &row.item.tab_id);
                    }
                    None if row.item.session_id.is_none() => {
                        ui.add_space(Space::SM);
                        ui::empty(ui, theme, "This agent reports no session, so there is no transcript to show.");
                        self.events(ui, theme, &row.item.tab_id);
                    }
                    None => {
                        ui.add_space(Space::SM);
                        ui::empty(ui, theme, "Reading the transcript\u{2026}");
                    }
                }
            });
        });
    }
}

/// A hairline across the content, under the header.
fn separator(ui: &mut Ui, theme: &Theme) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    let stroke = Stroke::new(1.0 / ui.ctx().pixels_per_point(), theme.separator);
    ui.painter().hline(rect.x_range(), rect.center().y, stroke);
}

#[cfg(test)]
mod tests {
    use super::first_line;

    #[test]
    fn first_line_cuts_and_marks_more() {
        assert_eq!(first_line("\n  fix the bug  \nthen test", 50), "fix the bug \u{2026}");
        assert_eq!(first_line("abcdef", 3), "abc\u{2026}");
        assert_eq!(first_line("one", 10), "one");
        assert_eq!(first_line("", 10), "");
    }
}
