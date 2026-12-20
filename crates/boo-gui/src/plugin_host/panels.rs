use super::*;

impl PluginHost {
    /// Draws the plugin panel `panel` in `body`: its pinned header, then its
    /// body scrolling under it. The sidebar and panel tabs ("islands") share
    /// it; `salt` keeps two copies of one panel apart (none for the sidebar).
    /// `top` is the step above the header: none at a card's own top edge,
    /// [`PANEL_TOP`] under an island head or a tab bar.
    /// True when the panel asked for a refresh.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_panel(
        &mut self,
        ui: &mut egui::Ui,
        body: egui::Rect,
        core: &GuiCore,
        panel: &str,
        salt: Option<Id>,
        top: f32,
    ) -> bool {
        let ctx = ui.ctx().clone();
        let clip = body.intersect(ui.clip_rect());
        // An island window fills the card; closing it closes its tab.
        let mut window = ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt(("island", &panel, salt)));
        window.set_clip_rect(clip);
        if let Some(open) =
            with_frame!(self, core, &ctx, |registry, frame| registry.show_island(panel, &mut window, &mut frame))
        {
            if let (false, Some(tab)) = (open, salt) {
                core.close_tab(tab);
                self.requests.refresh = true;
            }
            self.run_requests(core, &ctx);
            return std::mem::take(&mut self.requests.refresh);
        }
        // A plugin's other island: its body scrolls in the card, under the
        // island header the column or panel pane draws.
        if panel.contains('/') {
            let inner = body.shrink2(vec2(Space::MD, Space::SM));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).id_salt(("island-body", &panel, salt)));
            child.set_clip_rect(clip);
            egui::ScrollArea::vertical().id_salt(("island-scroll", &panel, salt)).auto_shrink([false, false]).show(
                &mut child,
                |ui| {
                    with_frame!(self, core, &ctx, |registry, frame| registry.show_plugin_island(panel, ui, &mut frame));
                },
            );
            self.run_requests(core, &ctx);
            return std::mem::take(&mut self.requests.refresh);
        }
        let inner = egui::Rect::from_min_max(body.min + vec2(Space::MD, top), body.max - vec2(Space::MD, Space::SM));
        // The pinned top (header, toolbars) stays; the body scrolls under it.
        let mut head = ui.new_child(egui::UiBuilder::new().max_rect(inner).id_salt(("panel-head", &panel, salt)));
        head.set_clip_rect(clip);
        with_frame!(self, core, &ctx, |registry, frame| registry.show_sidebar_header(panel, &mut head, &mut frame));
        let drawn = head.min_rect();
        let top = if drawn.is_positive() { drawn.bottom().min(inner.bottom()) } else { inner.top() };
        let scroll_rect = egui::Rect::from_min_max(pos2(inner.left(), top), inner.max);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(scroll_rect).id_salt(("panel", &panel, salt)));
        child.set_clip_rect(egui::Rect::from_min_max(pos2(clip.left(), top), clip.max).intersect(clip));
        let scrolled = egui::ScrollArea::vertical()
            .id_salt(("panel-scroll", &panel, salt))
            .auto_shrink([false, false])
            .show(&mut child, |ui| {
                with_frame!(self, core, &ctx, |registry, frame| registry.show_sidebar(panel, ui, &mut frame));
            })
            .state
            .clamped_offset()
            .y
            > 0.0;
        // A hairline under the pinned top once content slides under it.
        if scrolled && drawn.is_positive() {
            ui.painter().hline(body.x_range(), top - 0.5, Stroke::new(1.0, self.theme.border));
        }
        self.run_requests(core, &ctx);
        std::mem::take(&mut self.requests.refresh)
    }

    /// Shows the panel `id` as a tab of its own in a new split beside the
    /// focused pane (or focuses the one that already shows it).
    pub fn open_island(&mut self, core: &GuiCore, id: &str) {
        core.control("open_panel", serde_json::json!({ "panel": id, "direction": "auto" }));
        self.requests.refresh = true;
    }

    /// Remembers every item the bar can show, for [`Host::status_items`].
    pub fn set_status_items(&mut self, items: Vec<boo_plugin::StatusEntry>) {
        self.status = items;
    }

    /// Adds the plugin and script items the bar shows now to the ones it
    /// showed before, by key; a known key takes the new name and order.
    pub fn remember_status(&mut self, items: Vec<(boo_plugin::StatusEntry, i32)>) {
        for item in items {
            match self.status_seen.iter_mut().find(|(seen, _)| seen.key == item.0.key) {
                Some(seen) => *seen = item,
                None => self.status_seen.push(item),
            }
        }
    }

    /// Every plugin and script item the bar showed this session.
    pub fn seen_status(&self) -> &[(boo_plugin::StatusEntry, i32)] {
        &self.status_seen
    }

    /// The plugins' status items for this frame, sorted per side.
    pub fn status_items(&mut self, core: &GuiCore, ctx: &egui::Context) -> Vec<StatusItem> {
        with_frame!(self, core, ctx, |registry, frame| registry.status_items(&mut frame))
    }

    /// Draws `plugin`'s status popover `key` into `ui`. Returns whether the
    /// model should be read again.
    pub fn status_popover(&mut self, plugin: &str, key: &str, ui: &mut egui::Ui, core: &GuiCore) -> bool {
        let ctx = ui.ctx().clone();
        with_frame!(self, core, &ctx, |registry, frame| registry.show_status_popover(plugin, key, ui, &mut frame));
        self.run_requests(core, &ctx);
        std::mem::take(&mut self.requests.refresh)
    }

    /// Runs a status item's `command`. Returns whether the model should be
    /// read again.
    pub fn run_status_command(&mut self, command: &str, core: &GuiCore, ctx: &egui::Context) -> bool {
        let refresh = self.run_command(command, core, ctx).1;
        refresh | std::mem::take(&mut self.requests.refresh)
    }

    /// Whether a plugin asked for the model to be read again since the
    /// last call.
    /// Sets up a host for a snapshot: `terminal` as the focused terminal,
    /// `theme` as the plugins' theme, and the enabled plugins activated.
    #[cfg(test)]
    pub(crate) fn prime(&mut self, terminal: TerminalContext, theme: Theme, core: &GuiCore, ctx: &egui::Context) {
        self.terminal = terminal;
        self.theme = theme;
        self.started = true;
        with_frame!(self, core, ctx, |registry, frame| registry.sync_enabled(&mut frame));
    }

    pub fn take_refresh(&mut self) -> bool {
        std::mem::take(&mut self.requests.refresh)
    }

    /// Whether a registered viewer draws `kind`.
    pub fn has_viewer(&mut self, kind: ContentType) -> bool {
        self.registry.viewer_for(kind).is_some()
    }

    /// Draws tab `tab`'s content with its viewer. Returns whether one drew it.
    pub fn show_content(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        tab: Id,
        state: &ContentState,
        core: &GuiCore,
    ) -> bool {
        let ctx = ui.ctx().clone();
        let kind = state.content_type();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(("viewer", tab.to_string())));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        let drawn = with_frame!(self, core, &ctx, |registry, frame| {
            let Some(viewer) = registry.viewer_for(kind) else { return false };
            let terminal = frame.terminal;
            let theme = frame.theme;
            let mut cx = boo_plugin::PluginContext::new(viewer.id(), terminal, theme, &mut *frame.host);
            viewer.show(&mut child, tab, state, &mut cx);
            true
        });
        self.run_requests(core, &ctx);
        drawn
    }

    /// Whether the viewer of tab `tab` (of type `kind`) holds unsaved changes.
    pub fn is_dirty(&mut self, kind: ContentType, tab: Id) -> bool {
        self.registry.viewer_for(kind).is_some_and(|v| v.is_dirty(tab))
    }

    /// Gives every open native window (Settings) the window material: adds
    /// or removes its system blur, and tells it how much of its backdrop and
    /// islands to let through. `window` finds a viewport's OS window.
    pub fn sync_native_materials<W>(
        &mut self,
        ctx: &egui::Context,
        wanted: crate::native::vibrancy::Material,
        window: impl Fn(egui::ViewportId) -> Option<W>,
    ) where
        W: raw_window_handle::HasWindowHandle,
    {
        use crate::native::vibrancy::{self, Material};
        for id in self.registry.open_native_windows() {
            let viewport = boo_plugin::window::viewport_id(id);
            let material = match window(viewport) {
                Some(os) => {
                    // The traffic lights center in the taller title band.
                    let band = crate::native::window::NATIVE_TITLE_BAR_HEIGHT;
                    let header = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(band, band));
                    crate::native::window::set_header(ctx, viewport, header);
                    crate::native::window::hold_still(ctx, viewport, &os);
                    vibrancy::sync_viewport(ctx, viewport, &os, wanted)
                }
                None => Material::OPAQUE,
            };
            self.registry.set_native_material(id, material.backdrop_alpha(), material.island_alpha());
        }
    }

    /// Draws the open windows. Returns whether the model should be read again.
    pub fn show_windows(&mut self, ctx: &egui::Context, core: &GuiCore) -> bool {
        with_frame!(self, core, ctx, |registry, frame| registry.show_windows(ctx, &mut frame));
        self.run_requests(core, ctx);
        self.show_toasts(ctx);
        if let Some(command) = self.show_confirm(ctx) {
            self.run_command(&command, core, ctx);
        }
        std::mem::take(&mut self.requests.refresh)
    }

    /// Draws the open confirm dialog; returns the command to run on yes, or
    /// the alternate button's command.
    fn show_confirm(&mut self, ctx: &egui::Context) -> Option<String> {
        let confirm = self.requests.confirm.as_mut()?;
        let (title, message, action) = (confirm.title.clone(), confirm.message.clone(), confirm.action.clone());
        let notes = confirm.notes.clone();
        let alternate = confirm.alternate.clone();
        let cancel = if confirm.cancel.is_empty() { "Cancel".to_string() } else { confirm.cancel.clone() };
        let icon = confirm.icon.unwrap_or(if confirm.destructive { Icon::TriangleAlert } else { Icon::CircleHelp });
        let mut dialog = Dialog::alert("plugin-confirm", &title)
            .icon(icon)
            .message(&message)
            .primary(&action)
            .cancel(Some(&cancel))
            .destructive(confirm.destructive)
            .enabled(confirm.can_confirm());
        if let Some((label, _)) = &alternate {
            dialog = dialog.alternate(label);
        }
        if !notes.is_empty() {
            dialog = dialog.width(NOTES_WIDTH);
        }
        let mut links = Vec::new();
        let outcome = if notes.is_empty() && confirm.input.is_none() {
            dialog.ask(ctx)
        } else {
            dialog.show(ctx, |ui, theme| {
                if !notes.is_empty() {
                    links = notes_box(ui, theme, &notes);
                }
                if let Some(input) = &mut confirm.input {
                    if !notes.is_empty() {
                        ui.add_space(Space::LG);
                    }
                    let field = text_field(ui, &mut input.value, &input.hint);
                    if !field.has_focus() && !field.lost_focus() {
                        field.request_focus();
                    }
                }
            })
        };
        for link in links {
            if link.starts_with("https://") || link.starts_with("http://") {
                let _ = crate::content_view::open_externally(&link);
            }
        }
        match outcome {
            DialogOutcome::Open => None,
            DialogOutcome::Confirm => self.requests.confirm.take().map(|confirm| confirm.answer()),
            DialogOutcome::Alternate => {
                self.requests.confirm.take().and_then(|confirm| confirm.alternate).map(|(_, command)| command)
            }
            DialogOutcome::Cancel => {
                self.requests.confirm = None;
                None
            }
        }
    }
}

/// The content width of a confirm dialog with notes.
const NOTES_WIDTH: f32 = 460.0;

/// The tallest the notes box grows before it scrolls.
const NOTES_HEIGHT: f32 = 300.0;

/// A confirm dialog's Markdown notes in an inset box that scrolls. Returns
/// the links clicked; a code block's copy button copies on its own.
fn notes_box(ui: &mut egui::Ui, theme: &Theme, notes: &str) -> Vec<String> {
    let mut links = Vec::new();
    egui::Frame::new()
        .fill(theme.surface)
        .stroke(Stroke::new(1.0, theme.separator))
        .corner_radius(boo_plugin::style::Radius::CONTROL)
        .inner_margin(egui::Margin::symmetric(Space::LG as i8, Space::MD as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("plugin-confirm-notes")
                .max_height(NOTES_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    links = notes_markdown(ui, theme, notes);
                });
        });
    links
}

#[cfg(feature = "viewer-markdown")]
fn notes_markdown(ui: &mut egui::Ui, theme: &Theme, notes: &str) -> Vec<String> {
    use boo_plugin_viewer_markdown::{show_notes, Action};
    let mut links = Vec::new();
    for action in show_notes(ui, theme, notes) {
        match action {
            Action::Link(href) => links.push(href),
            Action::Copy(text) => ui.ctx().copy_text(text),
        }
    }
    links
}

/// Without the Markdown viewer the notes show as they are written.
#[cfg(not(feature = "viewer-markdown"))]
fn notes_markdown(ui: &mut egui::Ui, theme: &Theme, notes: &str) -> Vec<String> {
    ui.add(egui::Label::new(boo_plugin::style::Type::Body.rich(notes).color(theme.text)).wrap());
    Vec::new()
}

/// Pictures of a confirm dialog with release notes, in Boo Dark and Boo
/// Light. `#[ignore]`d (they need a GPU); see [`crate::chrome::snapshot`]:
///
/// ```sh
/// BOO_SNAPSHOT_DIR=/some/dir cargo test -p boo-gui confirm_snapshots -- --ignored
/// ```
#[cfg(test)]
mod confirm_snapshots {
    use super::*;
    use crate::chrome::snapshot::{self, Shot};

    const NOTES: &str = "### Features\n\n* **agents:** start a crew from the palette ([#412](https://github.com/ph1p/boo/issues/412))\n* **updater:** show release notes as Markdown\n\n### Bug Fixes\n\n* **agents:** wait longer for the line editor before typing a long launch ([9d7cfa0](https://github.com/ph1p/boo/commit/9d7cfa0))\n* keep `~/.boo/session.json` when the dev build quits\n";

    #[test]
    #[ignore = "needs a GPU; writes PNGs to BOO_SNAPSHOT_DIR"]
    fn confirm_snapshots() {
        let model = snapshot::model();
        for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
            let shot = Shot { name: &format!("update-{suffix}"), theme, size: vec2(620.0, 560.0), pointer: None };
            let path = shot.render(&model, |ui, _cx| {
                let _ = Dialog::alert("update", "Boo 1.80.0 is available")
                    .icon(Icon::CircleArrowDown)
                    .message("You have 1.79.2. Download: 14.2 MB, SHA-256 from GitHub.")
                    .primary("Install")
                    .cancel(Some("Later"))
                    .alternate("Skip This Version")
                    .width(NOTES_WIDTH)
                    .show(ui.ctx(), |ui, theme| {
                        notes_box(ui, theme, NOTES);
                    });
            });
            eprintln!("{}", path.display());
            let shot = Shot { name: &format!("relaunch-{suffix}"), theme, size: vec2(480.0, 260.0), pointer: None };
            let path = shot.render(&model, |ui, _cx| {
                let _ = Dialog::alert("relaunch", "Boo 1.80.0 is ready")
                    .icon(Icon::CircleCheck)
                    .message("Boo quits and opens the new version. Archive check: SHA-256 from GitHub.")
                    .primary("Relaunch Now")
                    .cancel(Some("Later"))
                    .ask(ui.ctx());
            });
            eprintln!("{}", path.display());
        }
    }
}
