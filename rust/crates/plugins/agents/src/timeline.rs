//! An agent's history: its backend events (state changes, tasks, merges)
//! and the turns of its transcript, with the tools each turn ran, flagged
//! loops and failures, and what each turn cost.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use boo_core::agents::timeline::{AgentTimeline, TimelineStore, Turn};
use boo_plugin::egui::{self, vec2, RichText, Ui};
use boo_plugin::style::{Icon, IconSize, Radius, Select, Space, Type};
use boo_plugin::{poll, ui, PluginContext, Poller, Theme, Window};

use crate::fetch;
use crate::model::{
    self, cost_fraction, format_cost, relative_time, timeline_subtitle, timeline_totals, turn_failures, turn_has_loop,
    turn_icon, turn_meta, visible_turns, AgentRow,
};
use crate::state::{Need, Shared};
use crate::widgets::{badge, dim, dot, now, state_color, tone_color};
use crate::TIMELINE_WINDOW;

type Loaded = Arc<Result<AgentTimeline, String>>;

/// Width of the agent picker.
const PICKER_WIDTH: f32 = 360.0;
/// The column of event times.
const TIME_COLUMN: egui::Vec2 = vec2(64.0, 16.0);
/// A turn's share of the cost, as a bar.
const COST_BAR: egui::Vec2 = vec2(60.0, 4.0);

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

    fn picker(&mut self, ui: &mut Ui, rows: &[AgentRow]) {
        let mut selected = self.selected.clone();
        let options = rows.iter().map(|row| (Some(row.item.tab_id.clone()), row.label()));
        let select = Select::new("agents.timeline.agent", &mut selected)
            .options(options)
            .placeholder("Choose an agent")
            .width(PICKER_WIDTH);
        if ui.add(select).changed() {
            self.selected = selected;
            self.expanded.clear();
        }
    }

    fn events(&self, ui: &mut Ui, theme: &Theme, tab_id: &str) {
        let shared = self.shared.borrow();
        let events: Vec<_> = shared.events.for_tab(tab_id).rev().take(30).collect();
        if events.is_empty() {
            return;
        }
        ui::section(ui, theme, "Events");
        let now = now();
        for event in events {
            ui.horizontal(|ui| {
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

    fn summary(&self, ui: &mut Ui, theme: &Theme, timeline: &AgentTimeline, label: &str) {
        ui.label(Type::Title.rich(timeline.title.clone().unwrap_or_else(|| label.to_string())).color(theme.foreground));
        dim(ui, theme, &timeline_subtitle(timeline, label, now()));
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(timeline_totals(timeline)).color(theme.foreground));
            let turns = timeline.turns.len();
            dim(ui, theme, &format!("\u{00B7} {turns} turn{}", if turns == 1 { "" } else { "s" }));
            dim(ui, theme, &format!("\u{00B7} {} tool calls", timeline.tool_count()));
            let loops = timeline.loop_count();
            if loops > 0 {
                ui.label(
                    RichText::new(format!("\u{00B7} {loops} repeated call{}", if loops == 1 { "" } else { "s" }))
                        .color(theme.yellow),
                );
            }
            if timeline.subagent_cost > 0.0 {
                dim(
                    ui,
                    theme,
                    &format!("\u{00B7} subagents {}", format_cost(timeline.subagent_cost, timeline.cost_is_exact)),
                );
            }
        });
        if !timeline.files.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (path, edits) in timeline.files.iter().take(24) {
                    let (name, _) = model::split_path(path);
                    let text = if *edits > 1 { format!("{name} \u{00D7}{edits}") } else { name.to_string() };
                    badge(ui, &text, theme.blue);
                }
                if timeline.files.len() > 24 {
                    dim(ui, theme, &format!("+{} more", timeline.files.len() - 24));
                }
            });
        }
    }

    fn turn(&mut self, ui: &mut Ui, theme: &Theme, timeline: &AgentTimeline, turn: &Turn) {
        let looped = turn_has_loop(turn);
        let failures = turn_failures(turn);
        let fill = if looped { theme.yellow.gamma_multiply(0.08) } else { theme.surface };
        egui::Frame::new().fill(fill).corner_radius(Radius::CONTROL).inner_margin(Space::MD).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let expanded = self.expanded.contains(&turn.id);
            ui.horizontal(|ui| {
                ui.label(turn_icon(turn.kind).rich(IconSize::INLINE).color(theme.accent));
                let prompt = if turn.prompt.is_empty() { "(no prompt)" } else { turn.prompt.as_str() };
                let shown = if expanded { prompt.to_string() } else { first_line(prompt, 140) };
                let response = ui.add(
                    egui::Label::new(RichText::new(shown).color(theme.foreground)).wrap().sense(egui::Sense::click()),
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
                        egui::Label::new(Type::Body.rich(first_line(&tool.summary, 120)).color(theme.text_secondary))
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
        });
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

    fn opened(&mut self, _cx: &mut PluginContext) {
        self.shared.borrow_mut().invalidate();
        self.timeline.refresh();
    }

    fn show(&mut self, ctx: &egui::Context, open: &mut bool, cx: &mut PluginContext) {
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
        if self.selected.is_none() {
            self.selected = rows.first().map(|row| row.item.tab_id.clone());
        }
        let row = rows.iter().find(|row| Some(&row.item.tab_id) == self.selected.as_ref()).cloned();
        match row.as_ref().and_then(|row| row.item.session_id.clone()) {
            Some(session) => {
                let store = self.store.clone();
                self.timeline.poll(&session, Some(poll::waker(ctx)), move |session| {
                    Arc::new(fetch::load_timeline(&store, &session))
                });
            }
            None => self.timeline.reset(),
        }
        let loaded = self.timeline.value().cloned();
        let theme = cx.theme;
        egui::Window::new("Agent Timeline").open(open).default_size([760.0, 680.0]).show(ctx, |ui| {
            ui.horizontal(|ui| {
                self.picker(ui, &rows);
                if let Some(row) = &row {
                    dot(ui, state_color(theme, row.item.state));
                    dim(ui, theme, row.item.state.label());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui::tool_button(ui, Icon::RefreshCw, "Refresh").clicked() {
                        self.timeline.refresh();
                    }
                    ui.checkbox(&mut self.problems_only, "Loops & failures only");
                });
            });
            ui.separator();
            let Some(row) = row else {
                ui::empty(ui, theme, "No agents.");
                return;
            };
            egui::ScrollArea::vertical().id_salt("agents.timeline.body").auto_shrink([false, false]).show(ui, |ui| {
                match loaded.as_deref() {
                    Some(Ok(timeline)) => {
                        self.summary(ui, theme, timeline, &row.item.name());
                        self.events(ui, theme, &row.item.tab_id);
                        ui::section(ui, theme, "Turns");
                        let turns = visible_turns(timeline, self.problems_only);
                        if turns.is_empty() {
                            ui::empty(
                                ui,
                                theme,
                                if self.problems_only { "No loops or failures." } else { "No turns yet." },
                            );
                        }
                        for turn in turns {
                            self.turn(ui, theme, timeline, turn);
                        }
                    }
                    Some(Err(error)) => {
                        ui::error(ui, theme, error);
                        self.events(ui, theme, &row.item.tab_id);
                    }
                    None if row.item.session_id.is_none() => {
                        ui::empty(ui, theme, "This agent reports no session, so there is no transcript to show.");
                        self.events(ui, theme, &row.item.tab_id);
                    }
                    None => ui::empty(ui, theme, "Reading the transcript\u{2026}"),
                }
            });
        });
    }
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
