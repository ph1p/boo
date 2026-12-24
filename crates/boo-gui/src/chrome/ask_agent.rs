//! The "Ask agent" pill on a failed command block: hovering a block whose command failed shows it at
//! the pane's right edge, on the block's prompt line; a click hands the
//! command and its output to the nearest coding agent (`agent_handoff`).
//! Shown only while agents and `errorAgentButtonEnabled` are on.
//!
//! The click opens a menu under the pointer as in Swift: one item per agent
//! that can receive the block (nearest first, from `agent_handoff_targets`),
//! and "Fix with New Claude Code Agent" on a tab of the model. Parsed test
//! failures are not offered. A failed send beeps.

use boo_core::agents::handoff;
use boo_core::Id;
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{paint_icon, Icon, IconSize, Radius, Space, Type};
use boo_term::FailedBlock;
use eframe::egui::{self, pos2, vec2, Color32, Rect, Sense, Stroke};
use serde_json::{json, Value};

use super::Tokens;
use crate::core::GuiCore;
use crate::term_view::{color, TabView, TermStyle};

/// The pill's label (Swift: `failures?.summary ?? "Ask agent"`).
const LABEL: &str = "Ask agent";
const TOOLTIP: &str = "Send this failed command and its output to an agent";
/// The pill's height.
const HEIGHT: f32 = 20.0;

/// The block the pill belongs to and where it was, kept across frames so
/// moving onto the pill keeps it.
#[derive(Clone, Copy)]
struct Shown {
    prompt_row: usize,
    rect: Rect,
}

/// Shows the pill over terminal `tab` drawn in `inner` when the pointer is
/// on a failed block, and hands the block off on a click. `covered`: the
/// command header is on the first row.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ctx: &egui::Context,
    inner: Rect,
    covered: bool,
    tab: Id,
    view: &TabView,
    style: &TermStyle,
    core: &GuiCore,
    tokens: &Tokens,
) {
    let id = egui::Id::unique(("ask-agent", tab.to_string()));
    if let Some(choice) = ActionMenu::<Choice>::take(ctx, menu_owner(tab)) {
        run_choice(ctx, core, tab, choice);
    }
    let enabled = core.read_settings(|s| s.agents_enabled() && s.error_agent_button_enabled());
    let pointer = ctx.pointer_hover_pos().filter(|pos| inner.contains(*pos));
    let shown = ctx.data(|d| d.get_temp::<Shown>(id));
    let found = pointer.filter(|_| enabled).and_then(|pos| {
        // Not under a popup or another window (the pill's own layer is fine).
        let layer = ctx.layer_id_at(pos);
        if layer.is_some_and(|layer| layer.order != egui::Order::Background && layer.id != id) {
            return None;
        }
        let kept = shown.filter(|shown| shown.rect.expand(Space::XS).contains(pos));
        view.with_terminal(|t| {
            let row = match kept {
                Some(shown) => shown.prompt_row,
                None => t.viewport_top() + ((pos.y - inner.top()) / style.cell.height).max(0.0) as usize,
            };
            let block = t.failed_block_at(row)?;
            Some((block.prompt_row as f32 - t.viewport_top() as f32, block))
        })?
    });
    let Some((view_row, block)) = found else {
        ctx.data_mut(|d| d.remove::<Shown>(id));
        return;
    };
    let font = Type::CaptionStrong.font();
    let text_width = ctx.fonts_mut(|f| f.layout_no_wrap(LABEL.into(), font.clone(), Color32::WHITE).size().x);
    let rect = pill_rect(inner, style.cell.height, view_row.max(if covered { 1.0 } else { 0.0 }), text_width);
    ctx.data_mut(|d| d.insert_temp(id, Shown { prompt_row: block.prompt_row, rect }));
    let background = color(style.palette.background());
    let clicked = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            let response = ui.allocate_rect(Rect::from_min_size(rect.min, rect.size()), Sense::click());
            paint_pill(ui.painter(), rect, response.hovered(), background, tokens);
            response.on_hover_text(Type::Body.rich(TOOLTIP)).clicked()
        })
        .inner;
    if clicked {
        open_menu(ctx, core, tab, &block);
        ctx.data_mut(|d| d.remove::<Shown>(id));
        ctx.request_repaint();
    }
}

/// Where the pill goes: right-aligned in `inner`, centered on the prompt's
/// row `view_row` (clamped to the first row once it scrolled above).
fn pill_rect(inner: Rect, cell_height: f32, view_row: f32, text_width: f32) -> Rect {
    let width = IconSize::INLINE + Space::XS + text_width + 2.0 * Space::MD;
    let center_y = inner.top() + view_row.max(0.0) * cell_height + cell_height / 2.0;
    let right = inner.right() - Space::SM;
    Rect::from_min_size(pos2(right - width, center_y - HEIGHT / 2.0), vec2(width, HEIGHT))
}

/// A quiet chip on the terminal background: opaque so the text under it
/// does not show through, red only in the icon.
fn paint_pill(painter: &egui::Painter, rect: Rect, hovered: bool, background: Color32, tokens: &Tokens) {
    let fill = background.lerp_to_gamma(tokens.text_muted, if hovered { 0.24 } else { 0.14 });
    painter.rect(
        rect,
        Radius::corners(Radius::SM + 1.0),
        fill,
        Stroke::new(1.0, tokens.border_pane),
        egui::StrokeKind::Inside,
    );
    let icon_center = pos2(rect.left() + Space::MD + IconSize::INLINE / 2.0, rect.center().y);
    paint_icon(painter, icon_center, Icon::Sparkles, IconSize::INLINE - 4.0, tokens.error);
    let text = if hovered { tokens.text } else { tokens.text_dim };
    painter.text(
        pos2(icon_center.x + IconSize::INLINE / 2.0 + Space::XS, rect.center().y),
        egui::Align2::LEFT_CENTER,
        LABEL,
        Type::CaptionStrong.font(),
        text,
    );
}

/// What the menu can do.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Choice {
    /// Send to the agent in this tab (its id).
    Send(String),
    /// Start a new agent beside the tab, asking it to fix the failure.
    Fix,
}

/// An agent that can receive the block, as `agent_handoff_targets` lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    tab_id: String,
    label: String,
}

/// What the open menu acts on, kept until a choice comes back.
#[derive(Clone, Default)]
struct Pending {
    args: Value,
    /// The first message for a new agent (the composed block).
    fix_request: String,
}

fn menu_owner(tab: Id) -> egui::Id {
    egui::Id::unique(("ask-agent-menu", tab.to_string()))
}

/// Set while a handoff from `tab` succeeded, until [`take_sent`].
fn sent_id(tab: Id) -> egui::Id {
    egui::Id::unique(("ask-agent-sent", tab.to_string()))
}

/// True once a block of `tab` was sent to an agent since the last call, so a
/// window that floats over the agents (the quick terminal) can step aside.
pub fn take_sent(ctx: &egui::Context, tab: Id) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(sent_id(tab))).unwrap_or(false)
}

/// Asks the app which agents can receive `block` and opens the menu.
fn open_menu(ctx: &egui::Context, core: &GuiCore, tab: Id, block: &FailedBlock) {
    let reply = core.control("agent_handoff_targets", json!({"tab_id": tab.to_string()}));
    let targets = parse_targets(&reply);
    let known = reply.get("source_known").and_then(Value::as_bool) == Some(true);
    let args = handoff_args(block, tab);
    let composed = handoff::compose(
        args["text"].as_str().unwrap_or_default(),
        &handoff::Source::Output { command: block.command.clone(), exit_code: Some(block.exit_code) },
        None,
        core.read_settings(|s| s.redact_secrets()),
    );
    ctx.data_mut(|d| {
        d.insert_temp(menu_owner(tab), Pending { args, fix_request: handoff::fix_request(&composed) });
    });
    menu(&block.command, &targets, known && block.exit_code != 0).show(ctx, menu_owner(tab));
}

fn parse_targets(reply: &serde_json::Map<String, Value>) -> Vec<Target> {
    let text = |item: &Value, key: &str| item.get(key).and_then(Value::as_str).map(str::to_string);
    reply
        .get("targets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(Target { tab_id: text(item, "tab_id")?, label: text(item, "label").unwrap_or_default() })
        })
        .collect()
}

/// Longest command shown in the menu's header.
const HEADER_COMMAND: usize = 40;

/// The menu: a header, one item per agent, and
/// the fix item when `fix` (a real tab whose command failed).
fn menu(command: &str, targets: &[Target], fix: bool) -> ActionMenu<Choice> {
    let first = command.lines().next().unwrap_or_default().trim();
    let shown = if first.chars().count() > HEADER_COMMAND {
        format!("{}…", first.chars().take(HEADER_COMMAND).collect::<String>())
    } else {
        first.to_string()
    };
    let header = if shown.is_empty() { "Send to".to_string() } else { format!("Send “{shown}” to") };
    let mut menu = ActionMenu::new();
    // No action runs for the disabled rows; they never come back from `take`.
    menu.add(MenuItem::new("", header).enabled(false), Choice::Fix);
    if targets.is_empty() {
        menu.add(MenuItem::new("", "No agents running").enabled(false), Choice::Fix);
    }
    for target in targets {
        menu.action(target.label.clone(), Choice::Send(target.tab_id.clone()));
    }
    if fix {
        menu.separator();
        menu.add(MenuItem::new("", "Fix with New Claude Code Agent"), Choice::Fix);
    }
    menu
}

/// Runs what was picked in the menu of `tab`.
fn run_choice(ctx: &egui::Context, core: &GuiCore, tab: Id, choice: Choice) {
    let Some(pending) = ctx.data_mut(|d| d.remove_temp::<Pending>(menu_owner(tab))) else { return };
    let (command, mut args) = match choice {
        Choice::Send(to) => {
            let mut args = pending.args;
            args["to"] = json!(to);
            ("agent_handoff", args)
        }
        Choice::Fix => {
            ("new_agent_task", json!({"prompt": pending.fix_request, "agent": "claude", "tab_id": tab.to_string()}))
        }
    };
    let reply = core.control(command, std::mem::take(&mut args));
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        if command == "agent_handoff" {
            ctx.data_mut(|d| d.insert_temp(sent_id(tab), true));
        }
    } else {
        crate::native::beep::beep();
    }
    ctx.request_repaint();
}

/// The `agent_handoff` arguments for `block` of terminal `tab`.
fn handoff_args(block: &FailedBlock, tab: Id) -> Value {
    let text = if block.output.trim().is_empty() { &block.command } else { &block.output };
    json!({
        "text": text,
        "command": block.command,
        "exit_code": block.exit_code,
        "tab_id": tab.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(output: &str) -> FailedBlock {
        FailedBlock { prompt_row: 3, command: "make".into(), output: output.into(), exit_code: 2 }
    }

    #[test]
    fn the_handoff_sends_the_output_or_else_the_command() {
        let tab = Id::new();
        let args = handoff_args(&block("error: x"), tab);
        assert_eq!(args["text"], "error: x");
        assert_eq!(args["command"], "make");
        assert_eq!(args["exit_code"], 2);
        assert_eq!(args["tab_id"], tab.to_string());
        assert_eq!(handoff_args(&block("  "), tab)["text"], "make");
    }

    fn target(id: &str, label: &str) -> Target {
        Target { tab_id: id.into(), label: label.into() }
    }

    #[test]
    fn the_menu_lists_agents_and_offers_a_fix_only_when_asked() {
        use boo_plugin::menu::MenuEntry;
        let (menu, actions) = menu("make test", &[target("a", "Claude — boo"), target("b", "Codex")], true).finish();
        let labels: Vec<_> = menu
            .entries
            .iter()
            .filter_map(|e| match e {
                MenuEntry::Item(item) => Some((item.label.as_str(), item.enabled)),
                _ => None,
            })
            .collect();
        assert_eq!(labels[0], ("Send “make test” to", false));
        assert_eq!(labels[1], ("Claude — boo", true));
        assert_eq!(labels[3].0, "Fix with New Claude Code Agent");
        assert_eq!(actions[1], Choice::Send("a".into()));
        assert_eq!(actions[3], Choice::Fix);
        let (none, _) = super::menu("x", &[], false).finish();
        assert!(matches!(&none.entries[1], MenuEntry::Item(i) if i.label == "No agents running" && !i.enabled));
        assert_eq!(none.entries.len(), 2);
    }

    #[test]
    fn targets_parse_from_the_reply() {
        let reply = json!({"ok": true, "targets": [{"tab_id": "t1", "label": "Claude"}, {"label": "no id"}]});
        assert_eq!(parse_targets(reply.as_object().unwrap()), vec![target("t1", "Claude")]);
        assert!(parse_targets(json!({"ok": false}).as_object().unwrap()).is_empty());
    }

    #[test]
    fn the_pill_sits_on_the_prompt_row_at_the_right_edge() {
        let inner = Rect::from_min_size(pos2(10.0, 20.0), vec2(400.0, 300.0));
        let rect = pill_rect(inner, 16.0, 2.0, 50.0);
        assert_eq!(rect.right(), inner.right() - Space::SM);
        assert_eq!(rect.center().y, 20.0 + 2.0 * 16.0 + 8.0);
        assert_eq!(rect.height(), HEIGHT);
        // A prompt scrolled above the view pins the pill to the first row.
        assert_eq!(pill_rect(inner, 16.0, -5.0, 50.0).center().y, 28.0);
    }

    /// Pictures of the pill, idle and hovered, on the terminal background.
    #[test]
    #[ignore = "needs a GPU; writes PNGs"]
    fn ask_agent_pill_snapshots() {
        use super::super::snapshot::{self, Shot};
        for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
            let size = vec2(320.0, 64.0);
            let shot = Shot { name: &format!("ask-agent-{suffix}"), theme, size, pointer: Some(pos2(250.0, 48.0)) };
            let path = shot.render(&snapshot::model(), |ui, cx| {
                let applied = snapshot::theme(theme).0;
                let background = color(applied.palette.background());
                let full = ui.max_rect();
                ui.painter().rect_filled(full, 0.0, background);
                let width = ui
                    .fonts_mut(|f| f.layout_no_wrap(LABEL.into(), Type::CaptionStrong.font(), Color32::WHITE).size().x);
                let idle = Rect::from_min_size(full.min, vec2(full.width(), 32.0));
                let hover = Rect::from_min_size(pos2(full.left(), 32.0), vec2(full.width(), 32.0));
                for (inner, hovered) in [(idle, false), (hover, true)] {
                    let rect = pill_rect(inner, 32.0, 0.0, width);
                    paint_pill(ui.painter(), rect, hovered, background, cx.tokens);
                }
            });
            eprintln!("{}", path.display());
        }
    }
}
