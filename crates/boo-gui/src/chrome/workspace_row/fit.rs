use super::*;

/// Keeps the strip's recents (newest first): drops ids no longer
/// `eligible` and any past `cap`, puts a newly `active` eligible workspace
/// first, and fills up to `cap` from `mru`, then `eligible`'s own order.
/// Returns whether the active one was dealt in and the one it pushed out.
pub(super) fn update_recents(
    recent: &mut Vec<Id>,
    eligible: &[Id],
    mru: &[Id],
    active: Option<Id>,
    cap: usize,
) -> (bool, Option<Id>) {
    recent.retain(|id| eligible.contains(id));
    recent.truncate(cap);
    let mut dealt = false;
    let mut leaving = None;
    if let Some(id) = active.filter(|id| eligible.contains(id) && !recent.contains(id)) {
        recent.insert(0, id);
        dealt = true;
        if recent.len() > cap {
            leaving = recent.pop();
        }
    }
    for id in mru.iter().chain(eligible) {
        if recent.len() >= cap {
            break;
        }
        if eligible.contains(id) && !recent.contains(id) {
            recent.push(*id);
        }
    }
    (dealt, leaving)
}

/// A group tray's width (its head and the one member it shows) and
/// whether it holds the active workspace.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct TrayWidth {
    pub(super) width: f32,
    pub(super) active: bool,
}

/// What [`fit`] measures: everything left of "+".
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Widths {
    /// Pinned pills and the separator, each with its gap.
    pub(super) fixed: f32,
    pub(super) recents: Vec<f32>,
    /// Which recent is the active workspace.
    pub(super) active_recent: Option<usize>,
    pub(super) trays: Vec<TrayWidth>,
    /// Loose workspaces that are not recents: "N more" shows for them.
    pub(super) hidden: usize,
    pub(super) more: f32,
    pub(super) jump: f32,
    pub(super) jump_compact: f32,
}

/// What shows: per recent and per tray, and whether the jump button is
/// only its icon.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fit {
    pub(super) recents: Vec<bool>,
    pub(super) dropped: Vec<bool>,
    pub(super) compact: bool,
}

impl Fit {
    /// Whether anything went to "N more", `base` loose ones aside.
    fn hides(&self, base: usize) -> bool {
        base > 0 || self.recents.iter().any(|shown| !shown) || self.dropped.iter().any(|d| *d)
    }
}

/// How many of `pills` (widths, most recent first) fit in `room`, each with
/// its gap; while some are left out, "N more" (`more`, with its gap) needs
/// room too.
pub(super) fn loose_fit(pills: &[f32], room: f32, more: f32) -> usize {
    let mut used = 0.0;
    for (n, width) in pills.iter().enumerate() {
        let rest = if n + 1 < pills.len() { more } else { 0.0 };
        if used + width + GAP + rest > room {
            return n;
        }
        used += width + GAP;
    }
    pills.len()
}

/// Fits the strip into `room`: gives way recent by recent from the oldest
/// (never the active one), then drops trays without the active
/// workspace from the last, then makes the jump
/// button compact. Pinned pills always show, so it may still overflow.
pub(super) fn fit(widths: &Widths, room: f32) -> Fit {
    let mut fit =
        Fit { recents: vec![true; widths.recents.len()], dropped: vec![false; widths.trays.len()], compact: false };
    let total = |fit: &Fit| {
        let mut sum = widths.fixed;
        for (width, shown) in widths.recents.iter().zip(&fit.recents) {
            if *shown {
                sum += width + GAP;
            }
        }
        for (i, tray) in widths.trays.iter().enumerate() {
            if !fit.dropped[i] {
                sum += tray.width + GAP;
            }
        }
        if fit.hides(widths.hidden) {
            sum += widths.more + GAP;
        }
        sum + if fit.compact { widths.jump_compact } else { widths.jump }
    };
    while total(&fit) > room {
        let recents = fit.recents.len();
        if let Some(i) = (0..recents).rev().find(|&i| fit.recents[i] && Some(i) != widths.active_recent) {
            fit.recents[i] = false;
            continue;
        }
        let trays = widths.trays.len();
        if let Some(i) = (0..trays).rev().find(|&i| !fit.dropped[i] && !widths.trays[i].active) {
            fit.dropped[i] = true;
            continue;
        }
        if !fit.compact {
            fit.compact = true;
            continue;
        }
        break;
    }
    fit
}

/// Whether every character of `query` (spaces aside) appears in `text` in
/// order, ignoring case.
pub(super) fn fuzzy(query: &str, text: &str) -> bool {
    let mut chars = text.chars().flat_map(char::to_lowercase);
    query.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).all(|q| chars.any(|c| c == q))
}

/// A section of the overflow popover: its title and its workspaces.
/// `reorders` marks a group's, in model order: a drag within it reorders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Section {
    pub(super) title: String,
    pub(super) rows: Vec<usize>,
    pub(super) reorders: bool,
}

/// The overflow popover's sections for `query`: Needs attention (hidden
/// loose ones that ask for the user, the most urgent first), Not in strip
/// (the other hidden loose ones), In strip, then one per group, which alone
/// lists its members. A workspace matches
/// when its name, branch or group's name does; empty sections drop out.
pub(super) fn overflow_sections(
    workspaces: &[WorkspaceInfo],
    statuses: &[Status],
    hidden: &[usize],
    in_strip: &[usize],
    groups: &[(&str, Vec<usize>)],
    query: &str,
) -> Vec<Section> {
    let matches = |index: usize| {
        let ws = &workspaces[index];
        let group = groups.iter().find(|(_, members)| members.contains(&index)).map(|(name, _)| *name);
        query.trim().is_empty()
            || fuzzy(query, &ws.name)
            || ws.branch.as_deref().is_some_and(|branch| fuzzy(query, branch))
            || group.is_some_and(|name| fuzzy(query, name))
    };
    let status = |index: usize| statuses.get(index).copied().unwrap_or_default();
    // A group member shows once, in its group section: a tray with no room
    // puts its members among the hidden too.
    let loose = |index: usize| !groups.iter().any(|(_, members)| members.contains(&index));
    let hidden = || hidden.iter().copied().filter(|&i| loose(i) && matches(i));
    let mut attention: Vec<usize> = hidden().filter(|&i| status(i).attention()).collect();
    attention.sort_by_key(|&i| std::cmp::Reverse(status(i).rank()));
    let rest: Vec<usize> = hidden().filter(|&i| !status(i).attention()).collect();
    let strip: Vec<usize> = in_strip.iter().copied().filter(|&i| matches(i)).collect();
    let mut out = vec![
        Section { title: "Needs attention".into(), rows: attention, reorders: false },
        Section { title: "Not in strip".into(), rows: rest, reorders: false },
        Section { title: "In strip".into(), rows: strip, reorders: false },
    ];
    for (name, members) in groups {
        out.push(Section {
            title: (*name).to_string(),
            rows: members.iter().copied().filter(|&i| matches(i)).collect(),
            reorders: true,
        });
    }
    out.retain(|section| !section.rows.is_empty());
    out
}

fn order_id() -> egui::Id {
    egui::Id::unique("boo.header.workspace_strip.order")
}

/// Publishes the strip's order for ⌘1-⌘9.
pub(super) fn publish_order(ctx: &egui::Context, order: Vec<Id>) {
    ctx.data_mut(|data| data.insert_temp(order_id(), Arc::new(order)));
}

/// Forgets the strip's order: ⌘1-⌘9 go back to the workspaces' own order.
/// The header calls it when it draws no strip.
pub fn clear_order(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<Arc<Vec<Id>>>(order_id()));
}

pub(super) fn order(ctx: &egui::Context) -> Option<Arc<Vec<Id>>> {
    ctx.data(|data| data.get_temp::<Arc<Vec<Id>>>(order_id()))
}

/// The workspace ⌘`digit` switches to: the strip's `digit`th when the strip
/// shows, else the workspaces' own (9 is the last).
pub fn strip_target(ctx: &egui::Context, workspaces: &[WorkspaceInfo], digit: u8) -> Option<usize> {
    match order(ctx) {
        Some(order) => {
            let id = order.get(usize::from(digit).checked_sub(1)?)?;
            workspaces.iter().position(|ws| ws.id == *id)
        }
        None => crate::workspaces::workspace_for_digit(digit, workspaces.len()),
    }
}

/// The digit of workspace `index`'s ⌘ shortcut, as [`strip_target`] reads it.
pub fn strip_digit(ctx: &egui::Context, workspaces: &[WorkspaceInfo], index: usize) -> Option<u8> {
    match order(ctx) {
        Some(order) => {
            let id = workspaces.get(index)?.id;
            order.iter().position(|o| *o == id).filter(|&p| p < 9).map(|p| p as u8 + 1)
        }
        None => key_hints::tab_digit(index, workspaces.len()),
    }
}

/// Where a row dragged within a dropdown list lands for the pointer at `y`:
/// before the first row whose middle is below it, else after the last, as
/// an insertion index in model order. `rows` are the list's workspaces and
/// rects, top down. `None` when the drop would leave `from` where it is.
pub(super) fn list_drop(rows: &[(usize, Rect)], from: usize, y: f32) -> Option<usize> {
    let to = match rows.iter().find(|(_, rect)| y < rect.center().y) {
        Some(&(index, _)) => index,
        None => rows.last()?.0 + 1,
    };
    (to != from && to != from + 1).then_some(to)
}
