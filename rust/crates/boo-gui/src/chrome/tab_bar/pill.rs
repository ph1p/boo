use super::*;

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

/// Paints a tab's pill: the active one filled and outlined, an idle one
/// with its group's tint (if any) and the hover fill faded in by `hover`
/// (0 to 1).
pub(crate) fn paint_pill(
    painter: &egui::Painter,
    pill: egui::Rect,
    look: Look,
    hover: f32,
    group: Option<Color32>,
    cx: &Cx,
) {
    let tokens = cx.tokens;
    if look.active {
        // An unfocused pane keeps its active pill, faded toward the pane.
        let fill = if look.focused { tokens.tab_active } else { tokens.tab_active.gamma_multiply(UNFOCUSED) };
        painter.rect_filled(pill, Radius::CONTROL, fill);
        painter.rect_stroke(pill, Radius::CONTROL, Stroke::new(1.0, tokens.border), egui::StrokeKind::Inside);
        return;
    }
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
        egui::Id::unique(("boo.tab.hover", tab.id)),
        hovered && !look.active,
        Motion::secs(ui.ctx(), Motion::HOVER),
    );
    let group = if GROUPS { pane.group(tab.group_id) } else { None };
    paint_pill(&painter, pill, look, hover, group.map(|group| group_tint(tokens, group)), cx);
    // The group's color under the pill (beside it, when vertical).
    if let Some(group) = group {
        let marker = if vertical {
            egui::Rect::from_center_size(
                pos2(rect.left() + Space::XXS, pill.center().y),
                vec2(2.0, pill.height() - 8.0),
            )
        } else {
            let y = pill.bottom() + 1.0;
            egui::Rect::from_min_max(pos2(pill.left() + Space::SM, y), pos2(pill.right() - Space::SM, y + 2.0))
        };
        painter.rect_filled(marker, 1.0, tokens.group_color(group.color));
    }

    let close_rect = egui::Rect::from_center_size(
        pos2(pill.right() - Space::XS - Size::CLOSE / 2.0, pill.center().y),
        Vec2::splat(Size::CLOSE),
    );
    let show_close = look.active || hovered;
    let close_response = ui.interact(close_rect, egui::Id::unique(("close", tab.id)), Sense::CLICK);
    let face = face(pane, shown, cx);
    // The profile's tab color along the pill's bottom edge, as Swift draws it.
    // Swift yields the spot to a progress bar; this bar draws none.
    if let Some(accent) = face.accent {
        let bar = egui::Rect::from_min_max(
            pos2(pill.left() + 8.0, pill.bottom() - 2.5),
            pos2(pill.right() - 8.0, pill.bottom() - 1.0),
        );
        painter.rect_filled(bar, 0.75, accent);
    }
    // The title runs up to the close button while it shows, else to the
    // pill's padding; past that it fades out.
    let text_right = if show_close { close_rect.left() - Space::XXS } else { pill.right() - Space::MD };
    let badge_right = if show_close { text_right } else { pill.right() - Space::XS };
    let text_right = crew_trailer(ui, badge_right, pill.center().y, pane, index, cx, actions).unwrap_or(text_right);
    paint_face(&painter, pill, &face, look, text_right, cx);
    // A live session recording: a 6pt dot in the pill's top-left corner.
    if tab.state.is_recording {
        painter.circle_filled(pos2(pill.left() + 6.0, pill.top() + 6.0), 3.0, tokens.error);
    }
    if show_close {
        if close_response.hovered() {
            painter.rect_filled(close_rect, Radius::SM, tokens.hover_strong);
        }
        let color = if close_response.hovered() { tokens.text } else { tokens.text_muted };
        paint_icon(&painter, close_rect.center(), Icon::X, IconSize::INLINE, color);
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
const BADGE_GAP: f32 = 5.0;
/// A badge's horizontal padding.
const BADGE_PAD: f32 = 4.0;
/// A badge's height.
const BADGE_HEIGHT: f32 = 15.0;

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
    painter.rect_filled(rect, 3.5, fill);
    let galley = painter.layout_no_wrap(text.to_owned(), badge_font(), color);
    let mid = rect.center().y;
    painter.galley(pos2(rect.left() + BADGE_PAD, mid - galley.size().y / 2.0), galley, color);
}

/// Paints a tab's face in its `pill`: the icon (or the agent's state in
/// its place) and the title, which fades out before `text_right`.
pub(crate) fn paint_face(painter: &egui::Painter, pill: egui::Rect, face: &Face, look: Look, text_right: f32, cx: &Cx) {
    let tokens = cx.tokens;
    let mid = pill.center().y;
    let (text, icon) = match (look.active, look.focused) {
        (true, true) => (tokens.tab_active_text, tokens.tab_active_text),
        (true, false) => (tokens.text_dim, tokens.text_muted),
        (false, true) => (tokens.tab_inactive_text, tokens.text_muted),
        (false, false) => (tokens.text_muted, tokens.text_faint),
    };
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
    // Style guide `tab-title`: body, a real semibold when selected.
    let kind = if look.active { Type::BodyStrong } else { Type::Body };
    let font = kind.font();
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
    let font = Type::BodyStrong.font();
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

/// The crew badge's chevron.
const CREW_CHEVRON: f32 = 10.0;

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

/// The crew badge: the helper count and a chevron.
fn crew_badge_size(painter: &egui::Painter, helpers: usize) -> Vec2 {
    vec2(badge_width(painter, &helpers.to_string()) + Space::XXS + CREW_CHEVRON, BADGE_HEIGHT)
}

/// Draws a crew's badge in `rect` and runs its menu: the parent tab and
/// each helper, the one in view checked. Picking one selects its tab.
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
    let response = ui.interact(rect, egui::Id::unique(("boo.crew", tab)), Sense::CLICK).on_hover_text("Helpers");
    let (fill, color) = if response.hovered() {
        (tokens.hover_strong, tokens.text)
    } else {
        (tokens.text_muted.gamma_multiply(0.15), tokens.text_muted)
    };
    let painter = ui.painter();
    paint_badge(painter, rect, &helpers.len().to_string(), fill, color);
    let chevron = pos2(rect.right() - BADGE_PAD - CREW_CHEVRON / 2.0, rect.center().y);
    paint_icon(painter, chevron, Icon::ChevronDown, CREW_CHEVRON, color);
    let owner = egui::Id::unique(("boo.crew_menu", tab));
    if response.clicked() {
        let active = pane.active_tab_index();
        let mut menu = ActionMenu::new();
        for member in std::iter::once(index).chain(helpers.iter().copied()) {
            menu.add(
                MenuItem::new("", crew_label(pane, member, cx)).checked(active == Some(member)),
                ChromeAction::SelectTab { pane: pane.id, index: member },
            );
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

/// A working agent: an arc turning on a faint track. Asks for the next
/// frame only while it is painted, so a hidden tab costs nothing.
fn paint_spinner(painter: &egui::Painter, center: Pos2, color: Color32, track: Color32) {
    const POINTS: usize = 24;
    let radius = Size::DOT / 2.0 + 1.0;
    let stroke = 1.5;
    let ctx = painter.ctx();
    let time = ctx.input(|input| input.time) as f32;
    painter.circle_stroke(center, radius, Stroke::new(stroke, track));
    let start = time * std::f32::consts::TAU * 0.9;
    let sweep = std::f32::consts::TAU * 0.7;
    let points: Vec<Pos2> = (0..=POINTS)
        .map(|i| {
            let angle = start + sweep * i as f32 / POINTS as f32;
            center + radius * vec2(angle.cos(), angle.sin())
        })
        .collect();
    painter.add(Shape::line(points, Stroke::new(stroke, color)));
    ctx.request_repaint_after(Duration::from_millis(33));
}
