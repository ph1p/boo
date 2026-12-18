//! The header's branch chip: the shown branch as a pill that opens a
//! switcher listing the local branches, most recently committed first. The
//! list is read and a switch runs on a worker thread, never in a frame; a
//! failed switch shows git's message in a toast.

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use boo_core::git_branches::{self, Branch};
use boo_plugin::style::{paint_icon, ButtonColors, ButtonState, ButtonVariant, Icon, IconSize, Motion, Radius};
use boo_plugin::style::{Size, Space, Type};
use boo_plugin::ToastKind;
use eframe::egui::{self, pos2, vec2, Color32, Galley, Rect, Sense};

use super::super::status_bar::popover_frame;
use super::super::text::{cap_top, drawable};
use super::super::{ChromeAction, Cx};
use super::fit;
use crate::plugin_host::PluginHost;

mod list;

/// Where the chip goes: its left edge and its laid-out branch name.
pub(super) struct ChipAt {
    pub x: f32,
    pub label: Arc<Galley>,
}

/// The switcher's state: the list it shows and the git work in flight.
#[derive(Debug, Default)]
pub(super) struct Switcher {
    /// The repository folder the list was read from and a switch acts on.
    folder: String,
    /// The branches, or git's error, once read.
    branches: Option<Result<Vec<Branch>, String>>,
    listing: Option<Receiver<Result<Vec<Branch>, String>>>,
    /// A switch in flight: the branch, and git's answer once it ends.
    switching: Option<(String, Receiver<Result<(), String>>)>,
    filter: String,
    /// The highlighted row among the filtered ones.
    cursor: usize,
    /// The filter field takes focus on the next frame.
    focus: bool,
    open: bool,
}

/// The chip's full width for `label`: branch icon, name, chevron.
pub(super) fn chip_width(label: &Galley) -> f32 {
    2.0 * Space::SM + 2.0 * IconSize::INLINE + 2.0 * Space::XS + label.size().x
}

/// A branch name laid out for its chip, in the colour it is painted with.
pub(super) fn chip_label(ui: &egui::Ui, branch: &str) -> Arc<Galley> {
    let font = Type::Caption.font();
    ui.painter().layout_no_wrap(drawable(ui.ctx(), &font, branch).into_owned(), font, Color32::PLACEHOLDER)
}

/// The switcher popover's id, per window.
fn popup_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("boo.header.branch_switcher").with(ctx.viewport_id())
}

impl Switcher {
    /// A switcher already open on `branches`, for pictures.
    #[cfg(test)]
    pub(super) fn opened(branches: Vec<Branch>, ctx: &egui::Context) -> Self {
        egui::Popup::open_id(ctx, popup_id(ctx));
        Switcher { branches: Some(Ok(branches)), open: true, ..Switcher::default() }
    }

    /// Whether the switcher is open: its filter field holds the keyboard.
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Closes the switcher: the header shows no chip this frame.
    pub(super) fn close(&mut self, ctx: &egui::Context) {
        if self.open {
            egui::Popup::close_id(ctx, popup_id(ctx));
            self.open = false;
        }
    }

    /// The chip at `at`, cut to the header's end, and its switcher. Returns
    /// the chip's rect, a control the window drag leaves alone.
    pub(super) fn show(
        &mut self,
        ui: &egui::Ui,
        header: Rect,
        at: ChipAt,
        cx: &Cx,
        folder: impl FnOnce() -> String,
    ) -> Option<Rect> {
        let ctx = ui.ctx().clone();
        let room = header.right() - Space::LG - at.x;
        if room < IconSize::INLINE + 2.0 * Space::SM {
            self.close(&ctx);
            return None;
        }
        let mid = header.center().y;
        let size = vec2(chip_width(&at.label).min(room), Size::CONTROL_SM);
        let chip = Rect::from_min_size(pos2(at.x, mid - size.y / 2.0), size);
        let id = egui::Id::unique("boo.header.branch_chip").with(ctx.viewport_id());
        let name = at.label.text().to_string();
        let response = ui.interact(chip, id, Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Branch {name}")));
        let popup = popup_id(&ctx);
        let open = egui::Popup::is_id_open(&ctx, popup);
        let hover =
            ctx.animate_bool_with_time(id.with("hover"), response.hovered() || open, Motion::secs(&ctx, Motion::HOVER));
        let press = ctx.animate_bool_with_time(
            id.with("press"),
            response.is_pointer_button_down_on(),
            Motion::secs(&ctx, Motion::PRESS),
        );
        paint_chip(&ui.painter().with_clip_rect(header), chip, at.label, (hover, press), cx);
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if !open {
            let _ = response.clone().on_hover_text(Type::Body.rich("Switch branch"));
        }
        if response.clicked() {
            // Read the list afresh on every open: branches come and go.
            if !open {
                self.start_listing(&ctx, folder());
            }
            egui::Popup::toggle_id(&ctx, popup);
        }
        let shown = egui::Popup::new(popup, ctx.clone(), chip, response.layer_id)
            .open_memory(None)
            .align(egui::RectAlign::BOTTOM_START)
            .align_alternatives(&[egui::RectAlign::BOTTOM_END, egui::RectAlign::BOTTOM])
            .gap(Space::XS)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(popover_frame(&cx.tokens.theme, &ctx))
            .show(|ui| self.body(ui, cx));
        self.open = shown.is_some();
        if let Some(picked) = shown.and_then(|shown| shown.inner) {
            egui::Popup::close_id(&ctx, popup);
            self.open = false;
            self.start_switch(&ctx, picked);
        }
        Some(chip)
    }

    /// Reads the branches of `folder` on a worker thread.
    fn start_listing(&mut self, ctx: &egui::Context, folder: String) {
        let (send, receive) = mpsc::channel();
        let (worker_ctx, worker_folder) = (ctx.clone(), folder.clone());
        let spawned = std::thread::Builder::new().name("boo-git-branches".into()).spawn(move || {
            let _ = send.send(git_branches::list(&worker_folder).map_err(|e| e.to_string()));
            worker_ctx.request_repaint();
        });
        *self = Switcher {
            folder,
            branches: spawned.err().map(|e| Err(e.to_string())),
            listing: Some(receive),
            switching: self.switching.take(),
            focus: true,
            open: true,
            ..Switcher::default()
        };
    }

    /// Switches the list's repository to `name` on a worker thread.
    fn start_switch(&mut self, ctx: &egui::Context, name: String) {
        if self.switching.is_some() || self.branches_ok().iter().any(|b| b.current && b.name == name) {
            return;
        }
        let (send, receive) = mpsc::channel();
        let (worker_ctx, folder, branch) = (ctx.clone(), self.folder.clone(), name.clone());
        let spawned = std::thread::Builder::new().name("boo-git-switch".into()).spawn(move || {
            let _ = send.send(git_branches::switch(&folder, &branch).map_err(|e| e.to_string()));
            worker_ctx.request_repaint();
        });
        if spawned.is_ok() {
            self.switching = Some((name, receive));
        }
    }

    /// Takes what the workers sent: a list to show, a switch's outcome.
    pub(super) fn poll(&mut self, plugins: &mut PluginHost, actions: &mut Vec<ChromeAction>) {
        if let Some(listed) = self.listing.as_ref().and_then(|r| r.try_recv().ok()) {
            self.branches = Some(listed);
            self.listing = None;
        }
        let Some(result) = self.switching.as_ref().and_then(|(_, r)| r.try_recv().ok()) else { return };
        let name = self.switching.take().map(|(name, _)| name).unwrap_or_default();
        match result {
            Ok(()) => {
                // Read the branch again now, not when the cache expires.
                crate::workspaces::branch::forget();
                actions.push(ChromeAction::Refresh);
            }
            Err(message) => plugins.toast_kind(&format!("Could not switch to {name}: {message}"), ToastKind::Error),
        }
    }

    /// The branches read, or none while loading or after an error.
    fn branches_ok(&self) -> &[Branch] {
        match &self.branches {
            Some(Ok(list)) => list,
            _ => &[],
        }
    }
}

/// The repository the switcher acts on: the shown workspace's folder, the
/// one whose branch the chip names, so the list and the chip always agree.
pub(super) fn folder(cx: &Cx) -> String {
    cx.model
        .active
        .and_then(|i| cx.model.workspaces.get(i))
        .and_then(|ws| ws.branch.as_ref())
        .map(|branch| branch.folder.clone())
        .unwrap_or_default()
}

/// The chip: a pill with the branch icon, the name ("…" when cut short)
/// and a chevron. `fades` are its hover and press fades.
fn paint_chip(painter: &egui::Painter, chip: Rect, label: Arc<Galley>, fades: (f32, f32), cx: &Cx) {
    let (hover, press) = fades;
    let tokens = cx.tokens;
    let state = ButtonState { hover, press, ..ButtonState::REST };
    let fill = ButtonColors::resolve(ButtonVariant::Plain, &tokens.theme, state).fill;
    painter.rect_filled(chip, Radius::CONTROL, tokens.theme.subtle_fill);
    painter.rect_filled(chip, Radius::CONTROL, fill);
    let ink = tokens.text_muted.lerp_to_gamma(tokens.text, hover);
    let mid = chip.center().y;
    let icon_x = chip.left() + Space::SM + IconSize::INLINE / 2.0;
    paint_icon(painter, pos2(icon_x, mid), Icon::GitBranch, IconSize::INLINE, ink);
    let chevron_x = chip.right() - Space::SM - IconSize::INLINE / 2.0;
    let text_x = icon_x + IconSize::INLINE / 2.0 + Space::XS;
    let text_end = chevron_x - IconSize::INLINE / 2.0 - Space::XS;
    if text_end > text_x {
        paint_icon(painter, pos2(chevron_x, mid), Icon::ChevronDown, IconSize::INLINE, ink);
    }
    let clip = Rect::from_min_max(pos2(text_x, chip.top()), pos2(text_end.max(text_x), chip.bottom()));
    let label = fit(painter, label, clip.width());
    let at = pos2(text_x, cap_top(&label, Type::Caption.size(), mid));
    painter.with_clip_rect(clip.intersect(painter.clip_rect())).galley(at, label, ink);
}
