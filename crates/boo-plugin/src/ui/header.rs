//! The panel header: the first row of every sidebar panel ([`Header`]).

use egui::{vec2, Align, Layout, Response, RichText, Sense, Ui};

use crate::style::{Button, Icon, IconSize, Size, Space, Type};
use crate::theme::Theme;

/// The height of a panel header and of a [`toolbar`] row.
pub const HEADER_HEIGHT: f32 = Size::ROW;

/// The gap between an action box's edge and its icon glyph.
const ACTION_INSET: f32 = (Size::CONTROL_SM - IconSize::INLINE) / 2.0;

/// The space between two action buttons side by side: their icons sit
/// clearly apart, not in one clump.
pub const ACTION_GAP: f32 = Space::XS;

/// The most actions a header shows; more go behind a "More" menu.
pub const HEADER_MAX_ACTIONS: usize = 4;

/// A panel header: the first row of every sidebar panel.
///
/// # Rules
///
/// A header names the panel, says what it shows right now and holds the
/// panel-wide actions. Every panel draws one, and only through [`Header`], so
/// all of them line up when the user switches panels.
///
/// - **One row, fixed height.** [`HEADER_HEIGHT`] tall, at the top of the
///   panel, full width. Nothing else shares the row.
/// - **Pinned.** Draw it in [`crate::Plugin::sidebar_header`], not in
///   `sidebar`: the host keeps it in place and scrolls the body under it,
///   with a hairline once the body has scrolled. Toolbar rows go there too.
/// - **Title.** The panel's name, a short noun ("Files", "Git"), in
///   [`Type::Headline`] and [`Theme::text`]. It never truncates. A title that
///   opens a menu (a note switcher) uses [`Header::menu`]: it gains a chevron
///   and the header returns its response.
/// - **Context.** Optional: what the panel shows now (a folder, a branch, a
///   namespace) in [`Type::Body`] and [`Theme::text_secondary`], or
///   [`Theme::accent`] when it differs from the terminal's own state. It
///   follows the title, truncates first, and shows its full text on hover.
/// - **Status.** Optional: a running job in [`Type::Caption`] with a spinner,
///   between the context and the actions. Spell out what runs ("Pushing"),
///   never a bare spinner.
/// - **Actions.** Icon only, right-aligned, [`Size::CONTROL_SM`] boxes with
///   [`IconSize::INLINE`] icons, [`ACTION_GAP`] apart, each with a tooltip.
///   At most [`HEADER_MAX_ACTIONS`]; put the rest behind a "More"
///   ([`Icon::Ellipsis`]) menu. They are added from the right: the first one
///   added sits rightmost. From the right: the "More" menu, Refresh, then
///   the rest, the one used most next to the title. A toggle shows its
///   state with [`HeaderActions::toggle`], not by swapping the icon alone.
/// - **Below.** [`Space::XS`] before the content. A second row of controls
///   (navigation, filters) uses [`toolbar`] and [`action`], so its buttons
///   match the header's.
#[must_use = "call `show` to draw the header"]
pub struct Header<'a> {
    title: &'a str,
    menu: bool,
    context: Option<(&'a str, Option<&'a str>)>,
    accent: bool,
    status: Option<&'a str>,
}

/// What [`Header::show`] returns: the title's response (clickable with
/// [`Header::menu`]) and the actions closure's value.
pub struct HeaderResponse<R> {
    pub title: Response,
    pub inner: R,
}

impl<'a> Header<'a> {
    /// A header titled `title`, the panel's name.
    pub fn new(title: &'a str) -> Self {
        Self { title, menu: false, context: None, accent: false, status: None }
    }

    /// Makes the title a menu button with a chevron.
    pub fn menu(mut self) -> Self {
        self.menu = true;
        self
    }

    /// What the panel shows now, with the full text (a path) on hover.
    pub fn context(mut self, text: &'a str, hover: Option<&'a str>) -> Self {
        self.context = (!text.is_empty()).then_some((text, hover));
        self
    }

    /// Shows the context in the accent colour: the panel left the
    /// terminal's own state (a browsed folder, another namespace).
    pub fn accent(mut self, accent: bool) -> Self {
        self.accent = accent;
        self
    }

    /// A running job, as a caption with a spinner.
    pub fn status(mut self, status: Option<&'a str>) -> Self {
        self.status = status;
        self
    }

    /// Draws the header; `actions` adds the buttons, rightmost first. In
    /// a row the host offered ([`offer_row`]) it takes no room of its own:
    /// the host names the panel, so only a menu title shows.
    pub fn show<R>(
        self,
        ui: &mut Ui,
        theme: &Theme,
        actions: impl FnOnce(&mut HeaderActions<'_>) -> R,
    ) -> HeaderResponse<R> {
        if let Some(row) = ui.ctx().data_mut(|data| data.remove_temp::<Option<egui::Rect>>(row_id()).flatten()) {
            let mut ui = ui.new_child(
                egui::UiBuilder::new().max_rect(row).layout(Layout::right_to_left(Align::Center)).id_salt("header-row"),
            );
            ui.set_clip_rect(row);
            ui.spacing_mut().item_spacing.x = ACTION_GAP;
            let inner = actions(&mut HeaderActions { ui: &mut ui, count: 0 });
            self.status_label(&mut ui, theme);
            ui.add_space(Space::SM);
            let title = ui
                .with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if self.menu || self.context.is_some() {
                        self.title_job(ui, theme, self.menu)
                    } else {
                        ui.allocate_response(egui::Vec2::ZERO, Sense::hover())
                    }
                })
                .inner;
            return HeaderResponse { title, inner };
        }
        // The row reaches past the right edge by the action box's inner gap,
        // so the rightmost icon glyph lines up with the panel inset the way
        // the title does on the left.
        let size = vec2(ui.available_width() + ACTION_INSET, HEADER_HEIGHT);
        let out = ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.set_min_size(size);
            ui.spacing_mut().item_spacing.x = ACTION_GAP;
            let inner = actions(&mut HeaderActions { ui, count: 0 });
            self.status_label(ui, theme);
            ui.add_space(Space::SM);
            // Title and context are one line of text, so they share a
            // baseline and the context truncates before the title does.
            let title =
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| self.title_job(ui, theme, true)).inner;
            HeaderResponse { title, inner }
        });
        ui.add_space(Space::XS);
        out.inner
    }

    fn status_label(&self, ui: &mut Ui, theme: &Theme) {
        if let Some(label) = self.status {
            ui.add_space(Space::XS);
            ui.add(egui::Spinner::new().size(IconSize::INLINE).color(theme.text_secondary));
            let text = Type::Caption.rich(format!("{label}\u{2026}")).color(theme.text_secondary);
            ui.add(egui::Label::new(text).truncate());
        }
    }

    /// The title (when `named`) and the context, as one line of text.
    fn title_job(&self, ui: &mut Ui, theme: &Theme, named: bool) -> Response {
        let mut job = egui::text::LayoutJob::default();
        let style = ui.style().clone();
        let append = |job: &mut egui::text::LayoutJob, text: RichText| {
            text.append_to(job, &style, egui::FontSelection::Default, Align::BOTTOM);
        };
        if named {
            append(&mut job, Type::Headline.rich(self.title).color(theme.text));
        }
        if self.menu {
            job.append(" ", 0.0, egui::TextFormat::default());
            append(
                &mut job,
                RichText::new(Icon::ChevronDown.char().to_string())
                    .font(Icon::font(IconSize::INLINE))
                    .color(theme.text_secondary),
            );
        }
        if let Some((text, _)) = self.context {
            let color = if self.accent { theme.accent } else { theme.text_secondary };
            let gap = if job.text.is_empty() { 0.0 } else { Space::XS };
            job.append(if gap > 0.0 { " " } else { "" }, gap, egui::TextFormat::default());
            append(&mut job, Type::Body.rich(text).color(color));
        }
        let sense = if self.menu { Sense::click() } else { Sense::hover() };
        let mut label = ui.add(egui::Label::new(job).selectable(false).truncate().sense(sense));
        if let Some((_, Some(hover))) = self.context {
            label = label.on_hover_text(hover);
        }
        if self.menu {
            label = label.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        label
    }
}

fn row_id() -> egui::Id {
    egui::Id::unique("boo.header.row")
}

/// Offers the next [`Header`] drawn this frame the host's own header row
/// (an island's, which already names the panel): its actions, status and
/// context go there instead of a row of their own. `None` takes the offer
/// back when no header came.
pub fn offer_row(ctx: &egui::Context, row: Option<egui::Rect>) {
    ctx.data_mut(|data| data.insert_temp(row_id(), row));
}

/// The header's action area: add buttons right to left.
pub struct HeaderActions<'u> {
    ui: &'u mut Ui,
    count: usize,
}

impl HeaderActions<'_> {
    /// An action button.
    pub fn button(&mut self, icon: Icon, tooltip: impl Into<String>) -> Response {
        self.toggle(icon, tooltip, false)
    }

    /// An action button shown as on while `selected` (a pending push, an
    /// open search).
    pub fn toggle(&mut self, icon: Icon, tooltip: impl Into<String>, selected: bool) -> Response {
        self.count += 1;
        debug_assert!(self.count <= HEADER_MAX_ACTIONS, "a header holds at most {HEADER_MAX_ACTIONS} actions");
        self.ui.add(action_widget(icon, tooltip).selected(selected))
    }

    /// The row's [`Ui`], for a popup anchored on a button.
    pub fn ui(&mut self) -> &mut Ui {
        self.ui
    }
}

/// A second row under a [`Header`] (navigation, filters): [`HEADER_HEIGHT`]
/// tall, left to right, its buttons [`ACTION_GAP`] apart.
pub fn toolbar<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let size = vec2(ui.available_width(), HEADER_HEIGHT);
    let inner = ui
        .allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_size(size);
            ui.spacing_mut().item_spacing.x = ACTION_GAP;
            add(ui)
        })
        .inner;
    ui.add_space(Space::XS);
    inner
}

/// A header-sized action button for a [`toolbar`].
pub fn action(ui: &mut Ui, icon: Icon, tooltip: impl Into<String>) -> Response {
    ui.add(action_widget(icon, tooltip))
}

fn action_widget(icon: Icon, tooltip: impl Into<String>) -> Button {
    Button::icon_only(icon).square(Size::CONTROL_SM, IconSize::INLINE).tooltip(tooltip)
}
