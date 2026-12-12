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

    /// Remembers the items on the bar, for [`Host::status_items`].
    pub fn set_status_items(&mut self, items: Vec<(String, String, bool)>) {
        self.status = items;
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

    /// Draws the open confirm dialog; returns the command to run on yes.
    fn show_confirm(&mut self, ctx: &egui::Context) -> Option<String> {
        let confirm = self.requests.confirm.as_mut()?;
        let (title, message, action) = (confirm.title.clone(), confirm.message.clone(), confirm.action.clone());
        let icon = if confirm.destructive { Icon::TriangleAlert } else { Icon::CircleHelp };
        let dialog = Dialog::alert("plugin-confirm", &title)
            .icon(icon)
            .message(&message)
            .primary(&action)
            .destructive(confirm.destructive)
            .enabled(confirm.can_confirm());
        let outcome = match &mut confirm.input {
            Some(input) => dialog.show(ctx, |ui, _theme| {
                let field = text_field(ui, &mut input.value, &input.hint);
                if !field.has_focus() && !field.lost_focus() {
                    field.request_focus();
                }
            }),
            None => dialog.ask(ctx),
        };
        match outcome {
            DialogOutcome::Open => None,
            DialogOutcome::Confirm => self.requests.confirm.take().map(|confirm| confirm.answer()),
            DialogOutcome::Alternate | DialogOutcome::Cancel => {
                self.requests.confirm = None;
                None
            }
        }
    }
}
