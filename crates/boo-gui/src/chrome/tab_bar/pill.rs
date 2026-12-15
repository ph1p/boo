use super::*;
use crate::chrome::agent_status::Status;
use crate::chrome::tokens::Tokens;

/// Where and how one tab draws. `rect` is the tab's slot; the pill inside
/// it is [`pill_rect`].
pub(crate) struct TabCell<'a> {
    pub pane: &'a Pane,
    pub index: usize,
    pub rect: egui::Rect,
    pub focused: bool,
    pub vertical: bool,
}

/// How a tab's pill and face are colored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    /// The pane's selected tab.
    pub active: bool,
    /// The pane has focus. An unfocused pane's tabs dim.
    pub focused: bool,
}

/// The pill a tab draws in its `slot`: inset from the bar's edges, with a
/// gap after it so neighbors never touch.
pub(crate) fn pill_rect(slot: egui::Rect, vertical: bool) -> egui::Rect {
    if vertical {
        slot.shrink2(vec2(Space::SM, Space::XXS))
    } else {
        egui::Rect::from_min_max(
            pos2(slot.left(), slot.top() + Space::XS),
            pos2(slot.right() - PILL_GAP, slot.bottom() - Space::XS),
        )
    }
}

/// Paints a tab's pill: the active one filled, an idle one
/// with the hover fill faded in by `hover` (0 to 1). Either keeps its
/// group's tint (if any).
pub(crate) fn paint_pill(
    painter: &egui::Painter,
    pill: egui::Rect,
    look: Look,
    hover: f32,
    group: Option<Color32>,
    cx: &Cx,
) {
    paint_pill_eased(painter, pill, Eased::of(look), hover, group, cx);
}

/// A [`Look`] on its way between states: `on` is how far the pill is the
/// active one, `lit` how far its pane has focus, both 0 to 1.
#[derive(Clone, Copy, Debug)]
struct Eased {
    on: f32,
    lit: f32,
}

impl Eased {
    /// `look` at rest.
    fn of(look: Look) -> Self {
        Eased { on: f32::from(u8::from(look.active)), lit: f32::from(u8::from(look.focused)) }
    }

    /// `look` faded in over [`Motion::HOVER`], as the workspace pills fade
    /// theirs: a click or a focus change then eases instead of snapping.
    /// The ids carry the tab and the viewport, since a tab can move to
    /// another window.
    fn animate(ctx: &egui::Context, tab: Id, look: Look) -> Self {
        let secs = Motion::secs(ctx, Motion::HOVER);
        let id = egui::Id::unique(("boo.tab.look", tab)).with(ctx.viewport_id());
        Eased {
            on: ctx.animate_bool_with_time(id.with("active"), look.active, secs),
            lit: ctx.animate_bool_with_time(id.with("focused"), look.focused, secs),
        }
    }
}

/// [`paint_pill`] partway between looks.
fn paint_pill_eased(
    painter: &egui::Painter,
    pill: egui::Rect,
    look: Eased,
    hover: f32,
    group: Option<Color32>,
    cx: &Cx,
) {
    let tokens = cx.tokens;
    if look.on > 0.0 {
        // An unfocused pane keeps its active pill, faded toward the pane.
        let strength = UNFOCUSED + (1.0 - UNFOCUSED) * look.lit;
        let alpha = strength * look.on;
        // A raised chip: the fill, a hairline edge and a faint drop below,
        // no accent. It reads as the tab in front, the way a segmented
        // control shows its pick.
        // On a light bar the chip is near white, lifted by its shadow; on a
        // dark one a lighter step, which a shadow would not show.
        let (fill, shade) = if tokens.theme.dark {
            (tokens.tab_active, 0)
        } else {
            (tokens.terminal.lerp_to_gamma(Color32::WHITE, 0.85), 22)
        };
        let drop = pill.translate(vec2(0.0, Size::HAIRLINE));
        painter.rect_filled(drop, Radius::CONTROL, Color32::from_black_alpha(shade).gamma_multiply(alpha));
        painter.rect_filled(pill, Radius::CONTROL, fill.gamma_multiply(alpha));
        painter.rect_stroke(
            pill,
            Radius::CONTROL,
            egui::Stroke::new(Size::HAIRLINE, tokens.border.gamma_multiply(alpha)),
            egui::StrokeKind::Inside,
        );
    }
    // Over the active fill too: the active tab of a group keeps its color.
    if let Some(group) = group {
        painter.rect_filled(pill, Radius::CONTROL, group);
    }
    if hover > 0.0 {
        painter.rect_filled(pill, Radius::CONTROL, tokens.tab_hover.gamma_multiply(hover));
    }
}

/// Draws one tab, the same in both bars: its pill, group marker, face and
/// close button. Clicks select, the close button and a middle click close,
/// a drag moves the tab, a right click opens its menu. A dragged tab leaves
/// its place empty; its ghost follows the pointer.
///
/// A tab with helpers stands for its crew: it shows the member in view (or
/// itself), and a badge before the close button opens a menu of the crew.
pub(crate) fn draw_tab(ui: &mut egui::Ui, cell: TabCell, cx: &Cx, actions: &mut Vec<ChromeAction>) {
    let TabCell { pane, index, rect, focused, vertical } = cell;
    let tokens = cx.tokens;
    let tab = &pane.tabs()[index];
    #[cfg(feature = "tab-drag")]
    if crate::chrome::tab_drag::dragged_tab(ui.ctx()) == Some(tab.id) {
        return;
    }
    let painter = ui.painter().clone();
    let look = Look { active: pane.crew_shows(index), focused };
    // The crew member this tab shows: the active one, else the tab itself.
    let shown = pane.crew_shown(index);
    let shown_id = pane.tabs()[shown].id;
    let pill = pill_rect(rect, vertical);
    let sense = if cfg!(feature = "tab-drag") { Sense::click_and_drag() } else { Sense::CLICK };
    let tab_response = ui.interact(pill, egui::Id::unique(("tab", tab.id)), sense);
    let hovered = tab_response.hovered() || ui.rect_contains_pointer(pill);
    let hover = ui.ctx().animate_bool_with_time(
        egui::Id::unique(("boo.tab.hover", tab.id)).with(ui.ctx().viewport_id()),
        hovered && !look.active,
        Motion::secs(ui.ctx(), Motion::HOVER),
    );
    let eased = Eased::animate(ui.ctx(), tab.id, look);
    let group = if GROUPS { pane.group(tab.group_id) } else { None };
    paint_pill_eased(&painter, pill, eased, hover, group.map(|group| group_tint(tokens, group)), cx);
    // A pressed idle tab darkens before it switches, as a workspace pill does.
    if tab_response.is_pointer_button_down_on() && !look.active {
        painter.rect_filled(pill, Radius::CONTROL, tokens.hover_strong);
    }
    // The group's color under the pill (beside it, when vertical).
    if let Some(group) = group {
        let marker = if vertical {
            egui::Rect::from_center_size(
                pos2(rect.left() + Space::XXS, pill.center().y),
                vec2(Size::DROP_LINE, pill.height() - 2.0 * Space::XS),
            )
        } else {
            let y = pill.bottom() + Size::HAIRLINE;
            egui::Rect::from_min_max(
                pos2(pill.left() + Space::SM, y),
                pos2(pill.right() - Space::SM, y + Size::DROP_LINE),
            )
        };
        painter.rect_filled(marker, Size::DROP_LINE / 2.0, tokens.group_color(group.color));
    }

    let close_rect = egui::Rect::from_center_size(
        pos2(pill.right() - Space::XS - Size::CLOSE / 2.0, pill.center().y),
        Vec2::splat(Size::CLOSE),
    );
    let show_close = look.active || hovered;
    // A small control's reach around the painted X, kept inside the slot so
    // it never takes the next tab's clicks.
    let close_hit = egui::Rect::from_center_size(close_rect.center(), Vec2::splat(Size::CONTROL_SM)).intersect(rect);
    let close_response = ui.interact(close_hit, egui::Id::unique(("close", tab.id)), Sense::CLICK);
    let face = face(pane, shown, cx);
    // The profile's tab color along the pill's bottom edge, as Swift draws it.
    // Swift yields the spot to a progress bar; this bar draws none. The
    // active tab itself carries no accent: its raised fill marks it.
    if let Some(accent) = face.accent {
        let bar = egui::Rect::from_min_max(
            pos2(pill.left() + Space::MD, pill.bottom() - 2.5),
            pos2(pill.right() - Space::MD, pill.bottom() - 1.0),
        );
        painter.rect_filled(bar, 0.75, accent);
    }
    // The title runs up to the close button while it shows, else to the
    // pill's padding; past that it fades out.
    let text_right = if show_close { close_rect.left() - Space::XXS } else { pill.right() - Space::MD };
    let badge_right = if show_close { text_right } else { pill.right() - Space::XS };
    let text_right = crew_trailer(ui, badge_right, pill.center().y, pane, index, cx, actions).unwrap_or(text_right);
    paint_face_eased(&painter, pill, &face, eased, text_right, cx);
    // A live session recording: a red dot in the pill's top-left corner,
    // clear of the icon.
    if tab.state.is_recording {
        let dot = pill.left_top() + vec2(Space::XS, Space::XS);
        painter.circle_filled(dot, Size::DOT / 2.0 - Size::HAIRLINE, tokens.error);
    }
    // The X fades with the pill: in with the hover, or with the active look.
    let close_alpha = eased.on.max(hover);
    if show_close && close_alpha > 0.0 {
        if close_response.hovered() {
            painter.rect_filled(close_rect, Radius::SM, tokens.hover_strong);
        }
        let color = if close_response.hovered() { tokens.text } else { tokens.text_muted };
        paint_icon(&painter, close_rect.center(), Icon::X, IconSize::INLINE, color.gamma_multiply(close_alpha));
    }
    // A release that ends a drag is not a click.
    if crate::chrome::drag::any_active(ui.ctx()) {
        // Nothing: the drag handles its release.
    } else if (show_close && close_response.clicked()) || tab_response.clicked_by(PointerButton::Middle) {
        actions.push(ChromeAction::CloseTab(shown_id));
    } else if tab_response.clicked() {
        actions.push(ChromeAction::SelectTab { pane: pane.id, index: shown });
    }
    #[cfg(feature = "tab-drag")]
    {
        crate::chrome::tab_drag::track(&tab_response, pane.id, index, tab.id, face);
        crate::chrome::drag::grab_on_hover(&tab_response);
    }
    if tab_response.secondary_clicked() {
        crate::chrome::tab_menu::show_tab_menu(ui.ctx(), pane, index, cx);
    }
    if let Some(action) = crate::chrome::tab_menu::take_tab_menu(ui.ctx()) {
        actions.push(action);
    }
}

/// A tab's face: its label, process icon and the most urgent agent state
/// of its crew.
pub(crate) fn face(pane: &Pane, index: usize, cx: &Cx) -> Face {
    let tab = &pane.tabs()[index];
    let root = pane.crew_root(index);
    let in_crew = |id: Id| pane.index_of(id).is_some_and(|member| pane.crew_root(member) == root);
    let state = crate::chrome::workspace_list::most_urgent(
        cx.model.agents.iter().filter(|row| in_crew(row.tab)).map(|row| row.state),
    );
    let icon = tab_icon(tab.content_type(), tab.state.foreground_process_category.as_deref(), state.is_some());
    let favicon = boo_plugin::favicon::get(tab.id).map(|texture| texture.id());
    let (badge, accent) = profile_look(cx, tab.state.profile.as_deref());
    Face { label: actions::tab_label(tab), icon, favicon, state, badge, accent }
}

/// The longest badge a tab shows, in characters.
const BADGE_MAX_CHARS: usize = 12;
/// The gap between a title and its badge.
const BADGE_GAP: f32 = Space::SM;
/// A badge's horizontal padding.
const BADGE_PAD: f32 = 4.0;
/// A badge's height: the one every chrome badge shares.
const BADGE_HEIGHT: f32 = crate::chrome::key_hints::BADGE_HEIGHT;

/// The badge and tab color of the profile named `name`; none when the tab
/// has no profile or the profile sets neither.
fn profile_look(cx: &Cx, name: Option<&str>) -> (Option<String>, Option<Color32>) {
    let Some(name) = name else { return (None, None) };
    cx.core.handler().with_state(|state| {
        let Some(profile) = state.profiles.iter().find(|profile| profile.name == name) else {
            return (None, None);
        };
        let badge = profile
            .badge
            .as_deref()
            .filter(|badge| !badge.is_empty())
            .map(|badge| badge.chars().take(BADGE_MAX_CHARS).collect());
        let accent = profile.tab_color.as_deref().and_then(boo_core::workspace::Rgb::from_hex).map(|rgb| {
            let byte = |channel: f64| (channel * 255.0).round() as u8;
            Color32::from_rgb(byte(rgb.red), byte(rgb.green), byte(rgb.blue))
        });
        (badge, accent)
    })
}

fn badge_font() -> FontId {
    Type::CaptionStrong.font()
}

/// A badge's width for `text`, padding included.
fn badge_width(painter: &egui::Painter, text: &str) -> f32 {
    painter.layout_no_wrap(text.to_owned(), badge_font(), Color32::WHITE).size().x.ceil() + 2.0 * BADGE_PAD
}

/// The room a badge takes after the title, gap included.
fn badge_advance(painter: &egui::Painter, badge: &str) -> f32 {
    badge_width(painter, badge) + BADGE_GAP
}

/// Paints a badge in `rect`: `fill` behind `text`, which starts at the
/// left padding.
fn paint_badge(painter: &egui::Painter, rect: egui::Rect, text: &str, fill: Color32, color: Color32) {
    painter.rect_filled(rect, Radius::SM, fill);
    let galley = painter.layout_no_wrap(text.to_owned(), badge_font(), color);
    let mid = rect.center().y;
    painter.galley(pos2(rect.left() + BADGE_PAD, mid - galley.size().y / 2.0), galley, color);
}

/// Paints a tab's face in its `pill`: the icon (or the agent's state in
/// its place) and the title, which fades out before `text_right`.
pub(crate) fn paint_face(painter: &egui::Painter, pill: egui::Rect, face: &Face, look: Look, text_right: f32, cx: &Cx) {
    paint_face_eased(painter, pill, face, Eased::of(look), text_right, cx);
}

/// [`paint_face`] partway between looks: the inks blend, the title's weight
/// turns over halfway.
fn paint_face_eased(painter: &egui::Painter, pill: egui::Rect, face: &Face, look: Eased, text_right: f32, cx: &Cx) {
    let tokens = cx.tokens;
    let mid = pill.center().y;
    let blend = |active_focused: Color32, active: Color32, focused: Color32, idle: Color32| {
        let on = active.lerp_to_gamma(active_focused, look.lit);
        let off = idle.lerp_to_gamma(focused, look.lit);
        off.lerp_to_gamma(on, look.on)
    };
    let text = blend(tokens.tab_active_text, tokens.text_dim, tokens.tab_inactive_text, tokens.text_muted);
    let icon = blend(tokens.tab_active_text, tokens.text_muted, tokens.text_muted, tokens.text_faint);
    let look = Look { active: look.on >= 0.5, focused: look.lit >= 0.5 };
    let icon_center = pos2(pill.left() + Space::MD + IconSize::INLINE / 2.0, mid);
    match face.state {
        Some(State::Working) => {
            paint_spinner(painter, icon_center, tokens.agent_state(State::Working), tokens.border);
        }
        Some(state) => {
            painter.circle_filled(icon_center, Size::DOT / 2.0, tokens.agent_state(state));
        }
        None => match face.favicon {
            Some(texture) => {
                let rect = egui::Rect::from_center_size(icon_center, egui::Vec2::splat(IconSize::INLINE));
                let uv = egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                painter.image(texture, rect, uv, egui::Color32::WHITE);
            }
            None => {
                paint_icon(painter, icon_center, face.icon, IconSize::INLINE, icon);
            }
        },
    }
    // Style guide `tab-title`: body, one step heavier (medium) when
    // selected, so the pick reads without the title jumping in width.
    let kind = Type::Body;
    let font = if look.active { title_font() } else { kind.font() };
    let label = crate::chrome::text::drawable(painter.ctx(), &font, &face.label).into_owned();
    let left = icon_center.x + IconSize::INLINE / 2.0 + Space::ICON_GAP;
    // The badge keeps its full width; the title gives way to it.
    let badge_w = face.badge.as_deref().map_or(0.0, |badge| badge_advance(painter, badge));
    let title_right = text_right - badge_w;
    // A title too long for its pill ends in an ellipsis.
    let mut job = egui::text::LayoutJob::simple_singleline(label, font, text);
    job.wrap = egui::text::TextWrapping::truncate_at_width((title_right - left).max(0.0));
    let galley = painter.layout_job(job);
    let title_end = left + galley.size().x;
    let at = pos2(left, crate::chrome::text::cap_top(&galley, kind.size(), mid));
    let clip = pill.intersect(egui::Rect::everything_left_of(title_right.max(left) + 1.0));
    painter.with_clip_rect(clip).galley(at, galley, text);
    if let (Some(badge), true) = (face.badge.as_deref(), title_right > left) {
        let color = face.accent.unwrap_or(tokens.accent);
        let rect = egui::Rect::from_min_size(
            pos2(title_end + BADGE_GAP, mid - BADGE_HEIGHT / 2.0),
            vec2(badge_width(painter, badge), BADGE_HEIGHT),
        );
        paint_badge(&painter.with_clip_rect(pill), rect, badge, color.gamma_multiply(0.2), color);
    }
}

/// How wide tab `index` would like to be: its icon, its whole title in the
/// selected weight, and the gap after the pill. Only the active tab keeps
/// room for its close button; an inactive one ends in the pill's padding
/// and shows its close button over the title's end while hovered.
pub(super) fn natural_width(ui: &egui::Ui, pane: &Pane, index: usize, cx: &Cx) -> f32 {
    let Face { label, badge, .. } = face(pane, index, cx);
    let badge_w = badge.as_deref().map_or(0.0, |badge| badge_advance(ui.painter(), badge));
    let font = title_font();
    let label = crate::chrome::text::drawable(ui.ctx(), &font, &label).into_owned();
    let title = ui.painter().layout_no_wrap(label, font, Color32::WHITE).size().x;
    let active = pane.crew_shows(index);
    let helpers = pane.helpers_of(index).len();
    let crew_w = if helpers > 0 { crew_badge_size(ui.painter(), helpers).x + BADGE_GAP } else { 0.0 };
    Space::MD + IconSize::INLINE + Space::ICON_GAP + title + badge_w + crew_w + trailing(active) + PILL_GAP
}

/// The room after a tab's title: the close button's for the active tab,
/// the pill's padding for the rest.
pub(super) fn trailing(active: bool) -> f32 {
    if active {
        Space::XXS + Size::CLOSE + Space::XS
    } else {
        Space::MD
    }
}

/// A crew dot's diameter: a step under the status dot, so a row of them
/// fits a badge.
const CREW_DOT: f32 = 6.0;
/// The gap between crew dots.
const CREW_DOT_GAP: f32 = 3.0;
/// The most helpers a badge shows as dots; the rest count as `+N`.
const CREW_DOTS: usize = 4;

/// Draws the crew badge of the tab at `index` ending at `right`, centred on
/// `mid`, and runs its menu. Returns where the title must end, before the
/// badge; `None` when the tab has no helpers.
pub(super) fn crew_trailer(
    ui: &mut egui::Ui,
    right: f32,
    mid: f32,
    pane: &Pane,
    index: usize,
    cx: &Cx,
    actions: &mut Vec<ChromeAction>,
) -> Option<f32> {
    let helpers = pane.helpers_of(index);
    if helpers.is_empty() {
        return None;
    }
    let size = crew_badge_size(ui.painter(), helpers.len());
    let badge = egui::Rect::from_min_size(pos2(right - size.x, mid - size.y / 2.0), size);
    crew_badge(ui, badge, pane, index, &helpers, cx, actions);
    Some(badge.left() - BADGE_GAP)
}

/// The `+N` after a crew badge's dots, if it has more helpers than dots.
fn crew_overflow(helpers: usize) -> Option<String> {
    (helpers > CREW_DOTS).then(|| format!("+{}", helpers - CREW_DOTS))
}

/// The crew badge: a dot per helper, up to [`CREW_DOTS`], then `+N`.
fn crew_badge_size(painter: &egui::Painter, helpers: usize) -> Vec2 {
    let dots = helpers.min(CREW_DOTS) as f32;
    let mut width = 2.0 * BADGE_PAD + dots * CREW_DOT + (dots - 1.0) * CREW_DOT_GAP;
    if let Some(more) = crew_overflow(helpers) {
        width += CREW_DOT_GAP + badge_width(painter, &more) - 2.0 * BADGE_PAD;
    }
    vec2(width.ceil(), BADGE_HEIGHT)
}

/// A crew member's agent status; `None` when its tab runs no agent.
fn crew_status(pane: &Pane, index: usize, cx: &Cx) -> Option<Status> {
    let tab = pane.tabs()[index].id;
    cx.model.agents.iter().find(|row| row.tab == tab).map(|row| Status::from_state(row.state))
}

/// Paints one helper's dot: a spinner while it works, its status colour
/// once it stops, a hollow ring when it runs no agent.
fn paint_crew_dot(painter: &egui::Painter, center: Pos2, status: Option<Status>, tokens: &Tokens) {
    let radius = CREW_DOT / 2.0;
    match status {
        Some(Status::Running) => {
            let color = Status::Running.color(tokens);
            let arc = Stroke::new(1.5, color);
            crate::chrome::agent_status::paint_spinner(painter, center, radius - 0.75, arc, color.gamma_multiply(0.25));
        }
        Some(status) => {
            painter.circle_filled(center, radius, status.color(tokens));
        }
        None => {
            painter.circle_stroke(center, radius - 0.5, Stroke::new(1.0, tokens.text_muted));
        }
    }
}

/// Draws a crew's badge in `rect` and runs its menu: the parent tab and
/// each helper with its state, the one in view checked. Picking one
/// selects its tab.
fn crew_badge(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    pane: &Pane,
    index: usize,
    helpers: &[usize],
    cx: &Cx,
    actions: &mut Vec<ChromeAction>,
) {
    let tokens = cx.tokens;
    let tab = pane.tabs()[index].id;
    let statuses: Vec<Option<Status>> = helpers.iter().map(|&helper| crew_status(pane, helper, cx)).collect();
    // The badge paints small, but takes clicks over a small control's height.
    let hit = egui::Rect::from_center_size(rect.center(), vec2(rect.width(), Size::CONTROL_SM.max(rect.height())));
    let response = ui
        .interact(hit, egui::Id::unique(("boo.crew", tab)), Sense::CLICK)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_ui(|ui| {
            ui.label(egui::RichText::new("Crew").strong());
            for (&helper, status) in helpers.iter().zip(&statuses) {
                let word = status.map_or("No agent", Status::word);
                ui.label(format!("{}: {word}", crew_label(pane, helper, cx)));
            }
        });
    let fill = if response.hovered() { tokens.hover_strong } else { tokens.text_muted.gamma_multiply(0.15) };
    let painter = ui.painter();
    painter.rect_filled(rect, Radius::SM, fill);
    let mid = rect.center().y;
    let mut x = rect.left() + BADGE_PAD + CREW_DOT / 2.0;
    for status in statuses.iter().take(CREW_DOTS) {
        paint_crew_dot(painter, pos2(x, mid), *status, tokens);
        x += CREW_DOT + CREW_DOT_GAP;
    }
    if let Some(more) = crew_overflow(helpers.len()) {
        let color = if response.hovered() { tokens.text } else { tokens.text_muted };
        let galley = painter.layout_no_wrap(more, badge_font(), color);
        painter.galley(pos2(x - CREW_DOT / 2.0, mid - galley.size().y / 2.0), galley, color);
    }
    let owner = egui::Id::unique(("boo.crew_menu", tab));
    if response.clicked() {
        let active = pane.active_tab_index();
        let mut menu = ActionMenu::new();
        for member in std::iter::once(index).chain(helpers.iter().copied()) {
            let mut item = MenuItem::new("", crew_label(pane, member, cx)).checked(active == Some(member));
            if let Some(status) = crew_status(pane, member, cx) {
                item = item.shortcut(status.word());
            }
            menu.add(item, ChromeAction::SelectTab { pane: pane.id, index: member });
        }
        menu.show_for(ui.ctx(), owner, &response);
    }
    if let Some(action) = ActionMenu::<ChromeAction>::take(ui.ctx(), owner) {
        actions.push(action);
    }
}

/// A crew member's menu label: `t3 · name` for an agent, else its title.
fn crew_label(pane: &Pane, index: usize, cx: &Cx) -> String {
    let tab = &pane.tabs()[index];
    let title = actions::tab_label(tab);
    match cx.model.agents.iter().find(|row| row.tab == tab.id) {
        Some(row) => format!("{} · {}", row.handle, if row.name.is_empty() { &title } else { &row.name }),
        None => title,
    }
}

/// A working agent: the strip's running ring, sized for a tab's icon box,
/// so an agent spins at one pace and holds still under Reduce Motion
/// everywhere.
fn paint_spinner(painter: &egui::Painter, center: Pos2, color: Color32, track: Color32) {
    let radius = Size::DOT / 2.0 + Size::HAIRLINE;
    crate::chrome::agent_status::paint_spinner(painter, center, radius, Stroke::new(1.5, color), track);
}

/// The active tab's title font: body size, medium weight. Tabs size to it,
/// so selecting one never widens it.
fn title_font() -> egui::FontId {
    egui::FontId::new(Type::Body.size(), boo_plugin::style::Weight::Medium.family())
}
