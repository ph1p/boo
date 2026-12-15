use super::*;

/// How a horizontal strip lays out its tabs.
#[derive(Clone, Debug, PartialEq)]
pub struct StripLayout {
    /// Width of each tab slot, in strip order.
    pub tab_widths: Vec<f32>,
    /// Length of every chip and tab together.
    pub content: f32,
    /// Whether the content overflows: the strip scrolls and shows its menu.
    pub overflow: bool,
}

/// Lays out tabs that would like `natural` points each and `chips` points
/// of group chips in `available` points. Every tab keeps its natural width,
/// up to `max`; short of room, the widest shrink first toward one
/// shared cap, never below `min`. Past that the strip overflows and gives
/// `button` points to its menu.
///
/// `active` is the active tab's slot and the extra points its close button
/// costs: it shrinks like the others, then gets those points on top, so its
/// title is not cut shorter than theirs.
pub fn strip_layout(
    available: f32,
    chips: f32,
    natural: &[f32],
    min: f32,
    max: f32,
    button: f32,
    active: Option<(usize, f32)>,
) -> StripLayout {
    let extra = |index: usize| active.filter(|(slot, _)| *slot == index).map_or(0.0, |(_, extra)| extra);
    let reserved = active.filter(|(slot, _)| *slot < natural.len()).map_or(0.0, |(_, extra)| extra);
    // `min` only floors shrinking: a short title keeps its short tab.
    let wanted: Vec<f32> =
        natural.iter().enumerate().map(|(index, width)| (width.min(max) - extra(index)).max(0.0)).collect();
    let fit = |room: f32| -> Vec<f32> {
        let cap = shared_cap(&wanted, (room - chips - reserved).max(0.0)).max(min);
        wanted.iter().enumerate().map(|(index, width)| width.min(cap) + extra(index)).collect()
    };
    let tabs = fit(available);
    let content = chips + tabs.iter().sum::<f32>();
    if content <= available + 0.5 {
        return StripLayout { tab_widths: tabs, content, overflow: false };
    }
    let tabs = fit((available - button).max(0.0));
    let content = chips + tabs.iter().sum::<f32>();
    StripLayout { tab_widths: tabs, content, overflow: true }
}

/// The largest cap that, applied to every one of `widths`, fits them in
/// `room`; the widest of them when they already fit.
pub(crate) fn shared_cap(widths: &[f32], room: f32) -> f32 {
    let mut sorted = widths.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mut used = 0.0;
    for (index, width) in sorted.iter().enumerate() {
        let left = sorted.len() - index;
        // Every tab from here on is at least `width`: cap them all equally.
        if used + width * left as f32 > room {
            return (room - used) / left as f32;
        }
        used += width;
    }
    sorted.last().copied().unwrap_or(0.0)
}

/// `offset` kept within a strip whose `content` scrolls in `view` points.
pub fn clamp_scroll(offset: f32, content: f32, view: f32) -> f32 {
    offset.clamp(0.0, (content - view).max(0.0))
}

/// The smallest scroll from `offset` that shows `start..end` in `view`.
pub fn reveal(offset: f32, start: f32, end: f32, view: f32) -> f32 {
    if start < offset {
        start
    } else if end > offset + view {
        (end - view).min(start)
    } else {
        offset
    }
}

/// The icon for a tab showing `content`; `category` is its foreground
/// process category, `agent`: an agent runs in it.
pub fn tab_icon(content: ContentType, category: Option<&str>, agent: bool) -> Icon {
    match content {
        ContentType::Terminal if agent || category == Some("ai") => Icon::Bot,
        ContentType::Terminal => Icon::SquareTerminal,
        ContentType::Browser => Icon::Globe,
        ContentType::Editor => Icon::FileCode,
        ContentType::ImageViewer => Icon::FileImage,
        ContentType::PdfViewer | ContentType::MarkdownPreview => Icon::FileText,
        ContentType::PluginView => Icon::Puzzle,
        ContentType::CastPlayer => Icon::SquarePlay,
        ContentType::VideoPlayer => Icon::Film,
    }
}

/// A strip's scroll, kept between frames per pane.
#[derive(Clone, Copy, Debug, Default)]
struct StripScroll {
    offset: f32,
    /// The active tab and tab count the scroll last revealed for.
    active: Option<Id>,
    count: usize,
    /// A reveal under way: the offset shown when it began, and when. The
    /// strip eases there instead of jumping; the wheel stops it.
    reveal: Option<(f32, f64)>,
}

impl StripScroll {
    /// The offset to draw at `now`: on the way to `offset` while a reveal
    /// runs over `secs`.
    fn shown(&self, now: f64, secs: f32) -> f32 {
        match self.reveal {
            Some((from, since)) if secs > 0.0 && now - since < f64::from(secs) => {
                from + (self.offset - from) * Motion::ease_out(((now - since) / f64::from(secs)) as f32)
            }
            _ => self.offset,
        }
    }
}

/// A strip's tabs coming and going, kept between passes per pane: a new tab
/// grows from nothing and a closed one's place shrinks away, so the tabs
/// beside them slide instead of jumping.
#[derive(Clone, Debug, Default)]
struct StripMotion {
    /// The pass this strip last drew. One not drawn the pass before (its
    /// workspace was hidden) starts over without motion.
    pass: Option<u64>,
    /// The last pass's tabs and their widths, in strip order.
    known: Vec<(Id, f32)>,
    /// Tabs that appeared, and when.
    growing: Vec<(Id, f64)>,
    leaving: Vec<Leaving>,
}

/// The place of a tab that left the strip, closing.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Leaving {
    /// The tab the place follows; `None`: the strip's start.
    after: Option<Id>,
    width: f32,
    since: f64,
}

impl StripMotion {
    /// Takes this pass's tabs (`(id, width)`, in strip order) and returns
    /// whether the strip drew the pass before. `still`: a tab that does not
    /// grow or leave, because a drag already placed it (the dragged tab).
    fn update(&mut self, tabs: &[(Id, f32)], pass: u64, now: f64, secs: f32, still: Option<Id>) -> bool {
        let seeded = self.pass.is_some_and(|last| last + 1 == pass);
        let shows = |id: &Id| tabs.iter().any(|(tab, _)| tab == id);
        if seeded && secs > 0.0 {
            for (at, (id, width)) in self.known.iter().enumerate() {
                if Some(*id) != still && !shows(id) {
                    let after = self.known[..at].iter().rev().map(|(id, _)| *id).find(|id| shows(id));
                    self.leaving.push(Leaving { after, width: *width, since: now });
                }
            }
            for (id, _) in tabs {
                if Some(*id) != still && !self.known.iter().any(|(known, _)| known == id) {
                    self.growing.push((*id, now));
                }
            }
        } else {
            self.growing.clear();
            self.leaving.clear();
        }
        let live = |since: f64| now - since < f64::from(secs);
        self.growing.retain(|(id, since)| live(*since) && shows(id));
        self.leaving.retain(|leaving| live(leaving.since));
        self.known = tabs.to_vec();
        self.pass = Some(pass);
        seeded
    }

    fn moving(&self) -> bool {
        !self.growing.is_empty() || !self.leaving.is_empty()
    }

    /// The width tab `id` takes at `now`, `width` once grown.
    fn width(&self, id: Id, width: f32, now: f64, secs: f32) -> f32 {
        self.growing.iter().find(|(tab, _)| *tab == id).map_or(width, |(_, since)| width * progress(*since, now, secs))
    }

    /// The room closed tabs still take right after `after`.
    fn gap_after(&self, after: Option<Id>, now: f64, secs: f32) -> f32 {
        self.leaving
            .iter()
            .filter(|leaving| leaving.after == after)
            .map(|leaving| leaving.width * (1.0 - progress(leaving.since, now, secs)))
            .sum()
    }
}

fn progress(since: f64, now: f64, secs: f32) -> f32 {
    if secs <= 0.0 {
        return 1.0;
    }
    Motion::ease_out(((now - since) / f64::from(secs)) as f32)
}

/// How far a scrolled strip and a cut-off title fade out.
const FADE: f32 = Space::XL;

impl TabBar for HorizontalTabBar {
    fn split(&self, pane: egui::Rect) -> (egui::Rect, egui::Rect) {
        let bottom = (pane.top() + self.height).min(pane.bottom());
        let bar = egui::Rect::from_min_max(pane.min, pos2(pane.right(), bottom));
        let body = egui::Rect::from_min_max(pos2(pane.left(), bottom), pane.max);
        (bar, body)
    }

    fn show(&mut self, ui: &mut egui::Ui, bar: egui::Rect, pane: &Pane, focused: bool, cx: &Cx) -> Vec<ChromeAction> {
        let ctx = ui.ctx().clone();
        crate::digits::mark(ui, bar, crate::digits::Level::Tabs);
        // No fill and no hairline of its own: the bar is part of the pane
        // island, and the active pill alone marks it off.
        let mid = bar.center().y;
        let mut actions = Vec::new();

        // The pane's buttons, right to left: more, split down, split right.
        // They come first so the tabs know their room.
        let buttons = pane_button_rects(bar.right(), mid);
        let split = buttons.right;
        pane_buttons(ui, buttons, pane, focused, cx, &mut actions);

        let items = strip_items(pane, GROUPS);
        let widths: Vec<(Id, f32)> = items
            .iter()
            .filter_map(|item| match *item {
                StripItem::Group(id) => pane.group(Some(id)).map(|group| (id, chip_width(ui, pane, group))),
                StripItem::Tab(_) => None,
            })
            .collect();
        let chip_width = |id: Id| widths.iter().find(|(group, _)| *group == id).map_or(0.0, |(_, width)| *width);
        let chips: f32 = widths.iter().map(|(_, width)| width).sum();
        let natural: Vec<f32> = items
            .iter()
            .filter_map(|item| match *item {
                StripItem::Tab(index) => Some(natural_width(ui, pane, index, cx)),
                StripItem::Group(_) => None,
            })
            .collect();
        let count = natural.len();
        // The tabs share what is left after the new-tab button; overflowing,
        // they also give up room for the chevron.
        let left = bar.left() + STRIP_PAD;
        let right = split.left() - Space::SM;
        let new_tab = BUTTON + PILL_GAP;
        let available = (right - left - new_tab).max(0.0);
        let active = items
            .iter()
            .filter(|item| matches!(item, StripItem::Tab(_)))
            .position(|item| *item == StripItem::Tab(pane.active_tab_index().unwrap_or(usize::MAX)))
            .map(|slot| (slot, trailing(true) - trailing(false)));
        let layout = strip_layout(available, chips, &natural, self.min, self.preferred, BUTTON + PILL_GAP, active);
        let view_right = if layout.overflow { left + available - BUTTON - BUTTON_GAP } else { left + available };
        let view = egui::Rect::from_min_max(pos2(left, bar.top()), pos2(view_right.max(left), bar.bottom()));

        #[cfg(feature = "tab-drag")]
        let dragged = crate::chrome::tab_drag::dragged_tab(&ctx);
        #[cfg(not(feature = "tab-drag"))]
        let dragged: Option<Id> = None;
        let dragging = dragged.is_some();

        // Tabs that come and go ease their width in and out.
        let now = ctx.input(|input| input.time);
        let secs = Motion::secs(&ctx, Motion::SLIDE);
        let motion_id = egui::Id::unique(("boo.tab_strip.motion", pane.id));
        let mut motion: StripMotion = ctx.data(|data| data.get_temp(motion_id)).unwrap_or_default();
        let tab_ids: Vec<(Id, f32)> = items
            .iter()
            .filter_map(|item| match *item {
                StripItem::Tab(index) => Some(pane.tabs()[index].id),
                StripItem::Group(_) => None,
            })
            .zip(layout.tab_widths.iter().copied())
            .collect();
        let seeded = motion.update(&tab_ids, ctx.cumulative_pass_nr(), now, secs, dragged);
        if motion.moving() {
            ctx.request_repaint();
        }

        // Each item's start and length along the strip, before scrolling.
        let mut x = motion.gap_after(None, now, secs);
        let mut tab_widths = layout.tab_widths.iter().copied();
        let spans: Vec<(StripItem, f32, f32)> = items
            .iter()
            .map(|&item| {
                let length = match item {
                    StripItem::Group(id) => chip_width(id),
                    StripItem::Tab(index) => {
                        motion.width(pane.tabs()[index].id, tab_widths.next().unwrap_or(self.min), now, secs)
                    }
                };
                let span = (item, x, length);
                x += length;
                if let StripItem::Tab(index) = item {
                    x += motion.gap_after(Some(pane.tabs()[index].id), now, secs);
                }
                span
            })
            .collect();
        let content = x;
        ctx.data_mut(|data| data.insert_temp(motion_id, motion));

        let scroll_id = egui::Id::unique(("boo.tab_strip.scroll", pane.id));
        let mut scroll: StripScroll = ctx.data(|data| data.get_temp(scroll_id)).unwrap_or_default();
        let before = scroll.shown(now, secs);
        let mut by_hand = 0.0;
        if layout.overflow && !dragging && ui.rect_contains_pointer(view) {
            let delta = ui.input(|input| input.smooth_scroll_delta);
            by_hand -= if delta.x != 0.0 { delta.x } else { delta.y };
        }
        #[cfg(feature = "tab-drag")]
        {
            by_hand += crate::chrome::tab_drag::autoscroll(&ctx, view, false);
        }
        if by_hand != 0.0 {
            // The wheel and a drag scroll from what shows: an easing reveal
            // would fight them.
            scroll.offset = before + by_hand;
            scroll.reveal = None;
        }
        let active = pane.active_tab_index().map(|index| pane.tabs()[index].id);
        if active != scroll.active || count != scroll.count {
            let span = pane.active_tab_index().and_then(|active| {
                spans.iter().find(|(item, _, _)| *item == StripItem::Tab(active)).map(|(_, start, len)| (*start, *len))
            });
            if let Some((start, length)) = span {
                let target =
                    clamp_scroll(reveal(scroll.offset, start, start + length, view.width()), content, view.width());
                if seeded && (target - before).abs() > 0.5 {
                    scroll.reveal = Some((before, now));
                }
                scroll.offset = target;
            }
            scroll.active = active;
            scroll.count = count;
        }
        scroll.offset = clamp_scroll(scroll.offset, content, view.width());
        let offset = scroll.shown(now, secs);
        if offset != scroll.offset {
            ctx.request_repaint();
        }
        ctx.data_mut(|data| data.insert_temp(scroll_id, scroll));

        let shown: Vec<(usize, Id)> = items
            .iter()
            .filter_map(|item| match *item {
                StripItem::Tab(index) => Some((index, pane.tabs()[index].id)),
                StripItem::Group(_) => None,
            })
            .collect();
        #[cfg(feature = "tab-drag")]
        let slide = {
            // Tabs slide by the dragged tab's width; one from another pane
            // opens an average slot.
            let own = shown.iter().position(|(_, id)| Some(*id) == dragged).and_then(|at| layout.tab_widths.get(at));
            let average = layout.tab_widths.iter().sum::<f32>() / layout.tab_widths.len().max(1) as f32;
            crate::chrome::tab_drag::offsets(&ctx, pane.id, &shown, own.copied().unwrap_or(average))
        };
        #[cfg(not(feature = "tab-drag"))]
        let slide = vec![0.0; shown.len()];

        let mut strip = ui.new_child(egui::UiBuilder::new().max_rect(view));
        strip.set_clip_rect(view.intersect(ui.clip_rect()));
        let layer = strip.painter().layer_id();
        let from = EdgeFade::mark(&ctx, layer);
        let mut slots = Vec::new();
        let mut tab = 0;
        for &(item, start, length) in &spans {
            let left = view.left() + start - offset;
            let rect = egui::Rect::from_min_size(pos2(left, bar.top()), vec2(length, bar.height()));
            match item {
                StripItem::Group(id) => {
                    let Some(group) = pane.group(Some(id)) else { continue };
                    if rect.intersects(view) {
                        draw_chip(&mut strip, rect, pane, group, false, cx, &mut actions);
                    }
                }
                StripItem::Tab(index) => {
                    let slid = rect.translate(vec2(slide.get(tab).copied().unwrap_or(0.0), 0.0));
                    tab += 1;
                    // Every slot, the hidden ones too: a drop past the last
                    // tab shown lands before the next one, not at the end.
                    slots.push((index, rect));
                    #[cfg(feature = "tab-drag")]
                    crate::chrome::tab_drag::home(&ctx, pane.tabs()[index].id, slid);
                    if focused && slid.intersects(view) {
                        if let Some(place) = pane.root_position(index) {
                            key_hints::register_tab(&ctx, slid.intersect(view), place, pane.root_count(), cx.model.mac);
                        }
                    }
                    if !slid.intersects(view) {
                        continue;
                    }
                    draw_tab(
                        &mut strip,
                        TabCell { pane, index, rect: slid, focused, vertical: false },
                        cx,
                        &mut actions,
                    );
                }
            }
        }
        // A scrolled strip fades out at the ends that hide tabs.
        let fade = EdgeFade {
            left: view.left(),
            right: view.right(),
            width: FADE,
            fade_left: layout.overflow && offset > 0.5,
            fade_right: layout.overflow && offset < content - view.width() - 0.5,
        };
        fade.apply(&ctx, layer, from);

        // New tab: right after the last tab, or pinned past the strip.
        let after = (view.left() + content - offset).min(view.right()) + PILL_GAP;
        let plus = egui::Rect::from_min_size(pos2(after, mid - BUTTON / 2.0), Vec2::splat(BUTTON));
        new_tab_button(ui, plus, pane, focused, cx, &mut actions);
        if layout.overflow {
            let chevron = plus.translate(vec2(BUTTON + BUTTON_GAP, 0.0));
            overflow_menu(ui, chevron, pane, &mut actions);
        }
        #[cfg(feature = "tab-drag")]
        crate::chrome::tab_drag::record_strip(&ctx, pane, bar, view, slots, false);
        #[cfg(not(feature = "tab-drag"))]
        let _ = slots;
        actions
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;

    #[test]
    fn a_new_tab_grows_and_a_closed_ones_place_shrinks() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let mut motion = StripMotion::default();
        assert!(!motion.update(&[(a, 100.0), (b, 80.0)], 1, 0.0, 0.2, None), "a first strip starts at rest");
        assert!(!motion.moving());
        assert!(motion.update(&[(a, 100.0), (c, 60.0)], 2, 1.0, 0.2, None));
        assert_eq!(motion.width(c, 60.0, 1.0, 0.2), 0.0);
        assert_eq!(motion.gap_after(Some(a), 1.0, 0.2), 80.0);
        assert_eq!(motion.width(a, 100.0, 1.0, 0.2), 100.0);
        // Done after its time.
        motion.update(&[(a, 100.0), (c, 60.0)], 3, 1.3, 0.2, None);
        assert!(!motion.moving());
        assert_eq!(motion.width(c, 60.0, 1.3, 0.2), 60.0);
    }

    #[test]
    fn a_dragged_tab_and_a_hidden_strip_do_not_move() {
        let (a, b) = (Id::new(), Id::new());
        let mut motion = StripMotion::default();
        motion.update(&[(a, 100.0)], 1, 0.0, 0.2, None);
        motion.update(&[(a, 100.0), (b, 50.0)], 2, 0.1, 0.2, Some(b));
        assert!(!motion.moving(), "the dragged tab lands in its opened slot");
        // Not drawn at pass 3: the strip comes back at rest.
        motion.update(&[(b, 50.0)], 4, 0.5, 0.2, None);
        assert!(!motion.moving());
        // Without motion nothing eases.
        motion.update(&[(a, 100.0), (b, 50.0)], 5, 0.6, 0.0, None);
        assert!(!motion.moving());
    }

    #[test]
    fn a_reveal_eases_to_its_offset() {
        let scroll = StripScroll { offset: 100.0, reveal: Some((0.0, 1.0)), ..StripScroll::default() };
        assert_eq!(scroll.shown(1.0, 0.2), 0.0);
        let mid = scroll.shown(1.1, 0.2);
        assert!(mid > 50.0 && mid < 100.0, "{mid}");
        assert_eq!(scroll.shown(1.2, 0.2), 100.0);
        assert_eq!(scroll.shown(1.0, 0.0), 100.0, "reduced motion jumps");
    }
}
