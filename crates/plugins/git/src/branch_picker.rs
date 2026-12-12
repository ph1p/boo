//! The branch picker: a popover with a search field over the recent, local
//! and remote branches, which switches to the chosen one or creates a new
//! branch from the query. The status bar's branch item and the panel's
//! branch chip both open it. Up and Down move, Enter switches, Escape
//! closes.

use boo_plugin::egui::{self, pos2, text::LayoutJob, vec2, Color32, Key, Modifiers, Rect, Sense, TextFormat, Ui};
use boo_plugin::fuzzy::{self, Match};
use boo_plugin::style::{paint_icon, Icon, IconSize, Radius, Size, Space, Type};
use boo_plugin::Theme;

use crate::fetch::{Action, Snapshot};
use crate::model;

/// The picker's width.
pub const WIDTH: f32 = 320.0;
/// The list's tallest height before it scrolls.
const LIST_HEIGHT: f32 = 280.0;
/// Recent branches shown without a query.
const RECENT_SHOWN: usize = 5;

/// Which section a row belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Recent,
    Local,
    Remote,
    /// Creates a branch named after the query.
    Create,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Kind::Recent => "Recent",
            Kind::Local => "Branches",
            Kind::Remote => "Remote",
            Kind::Create => "New",
        }
    }
}

/// One row of the picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub name: String,
    /// `↑1 ↓2`, `gone`, or the upstream.
    pub detail: String,
    pub current: bool,
    /// Matched char indices of `name`, for highlighting.
    pub indices: Vec<usize>,
}

impl Entry {
    /// What choosing it runs; `None` for the current branch.
    pub fn action(&self) -> Option<Action> {
        match self.kind {
            _ if self.current => None,
            Kind::Recent | Kind::Local => {
                Some(Action::git(&format!("Switching to {}", self.name), &["switch", &self.name]))
            }
            Kind::Remote => {
                Some(Action::git(&format!("Checking out {}", self.name), &["switch", "--track", &self.name]))
            }
            Kind::Create => Some(Action::git(&format!("Creating {}", self.name), &["switch", "-c", &self.name])),
        }
    }
}

/// The rows for `query`. Without one: recent branches, then every local
/// branch (current first), then remote branches with no local of the same
/// name. With one: the matches of each section, best first, and a "create"
/// row when the query is a valid new branch name.
pub fn entries(snapshot: &Snapshot, query: &str) -> Vec<Entry> {
    let query = query.trim();
    let local = |b: &model::Branch| {
        let track = model::track_label(&b.track);
        let detail = match (&b.upstream, track.is_empty()) {
            (_, false) => track,
            (Some(up), true) => up.clone(),
            (None, true) => String::new(),
        };
        (b.name.clone(), detail, b.current)
    };
    let is_local = |name: &str| snapshot.branches.iter().any(|b| b.name == name);
    let remotes: Vec<&String> = snapshot
        .remote_branches
        .iter()
        .filter(|r| r.split_once('/').is_none_or(|(_, short)| !is_local(short)))
        .collect();

    let mut out = Vec::new();
    let mut push = |kind, (name, detail, current): (String, String, bool), m: Option<Match>| {
        out.push(Entry { kind, name, detail, current, indices: m.map(|m| m.indices).unwrap_or_default() });
    };
    if query.is_empty() {
        let recent: Vec<&model::Branch> = snapshot
            .recent
            .iter()
            .filter_map(|name| snapshot.branches.iter().find(|b| &b.name == name && !b.current))
            .take(RECENT_SHOWN)
            .collect();
        for b in &recent {
            push(Kind::Recent, local(b), None);
        }
        let mut rest: Vec<&model::Branch> =
            snapshot.branches.iter().filter(|b| !recent.iter().any(|r| r.name == b.name)).collect();
        rest.sort_by_key(|b| !b.current);
        for b in rest {
            push(Kind::Local, local(b), None);
        }
        for r in remotes {
            push(Kind::Remote, (r.clone(), String::new(), false), None);
        }
        return out;
    }

    for (b, m) in fuzzy::rank(query, snapshot.branches.iter(), |b| vec![b.name.clone()]) {
        push(Kind::Local, local(b), Some(m));
    }
    for (r, m) in fuzzy::rank(query, remotes, |r| vec![r.to_string()]) {
        push(Kind::Remote, (r.clone(), String::new(), false), Some(m));
    }
    let exists = is_local(query) || snapshot.remote_branches.iter().any(|r| r == query);
    if model::valid_branch_name(query) && !exists {
        push(Kind::Create, (query.to_string(), String::new(), false), None);
    }
    out
}

/// The popover around the picker: the floating fill, a hairline and the
/// popup shadow, as the status bar draws its popovers.
pub fn frame(theme: &Theme, ctx: &egui::Context) -> egui::Frame {
    egui::Frame::new()
        .fill(theme.floating)
        .stroke(egui::Stroke::new(1.0, theme.border))
        .corner_radius(Radius::corners(Radius::ISLAND))
        .shadow(ctx.global_style().visuals.popup_shadow)
        .inner_margin(Space::margin(Space::SM))
}

/// What survives between frames while the picker is open.
#[derive(Default)]
pub struct PickerState {
    pub query: String,
    pub selected: usize,
    /// The frame it last drew, to start fresh when it reopens.
    last_frame: Option<u64>,
}

/// What [`show`] is told about the repository beyond the snapshot.
pub struct Busy<'a> {
    /// The running action's label, e.g. "Switching to main".
    pub running: Option<&'a str>,
    /// The last failure, shown under the header.
    pub error: Option<&'a str>,
}

/// Draws the picker; returns the action to run when a row was chosen (and
/// closes the popover). Draw it inside a popover.
pub fn show(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, state: &mut PickerState, busy: Busy) -> Option<Action> {
    let frame = ui.ctx().cumulative_frame_nr();
    let fresh = state.last_frame.is_none_or(|f| frame > f + 1);
    state.last_frame = Some(frame);
    if fresh {
        state.query.clear();
        state.selected = 0;
    }
    ui.set_width(WIDTH);
    ui.spacing_mut().item_spacing.y = Space::XS;

    header(ui, theme, snapshot, &busy);

    // The list keys go to the picker, not the text field.
    let (down, up, enter) = ui.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::Enter),
        )
    });
    let search = ui.add(
        egui::TextEdit::singleline(&mut state.query)
            .hint_text(Type::Body.rich("Switch to or create a branch\u{2026}").color(theme.text_tertiary))
            .font(Type::Body.font())
            .margin(Space::margin_xy(Space::SM, Space::XS))
            .desired_width(f32::INFINITY),
    );
    boo_plugin::style::focus_ring(ui, &search);
    if fresh {
        search.request_focus();
    }
    if search.changed() {
        state.selected = 0;
    }

    let rows = entries(snapshot, &state.query);
    let count = rows.len();
    let moved = down || up;
    if count > 0 {
        if down {
            state.selected = (state.selected + 1) % count;
        }
        if up {
            state.selected = (state.selected + count - 1) % count;
        }
        state.selected = state.selected.min(count - 1);
    }

    let mut chosen = None;
    if count == 0 {
        ui.add_space(Space::SM);
        ui.label(Type::Caption.rich("No matching branch").color(theme.text_tertiary));
        ui.add_space(Space::SM);
    } else {
        egui::ScrollArea::vertical().max_height(LIST_HEIGHT).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut section = None;
            for (i, entry) in rows.iter().enumerate() {
                if section != Some(entry.kind) {
                    section = Some(entry.kind);
                    if entry.kind != Kind::Create {
                        if i > 0 {
                            ui.add_space(Space::XS);
                        }
                        ui.add_space(Space::XXS);
                        ui.label(Type::Section.rich(entry.kind.title()).color(theme.text_tertiary));
                        ui.add_space(Space::XXS);
                    }
                }
                let response = row(ui, theme, entry, i == state.selected, busy.running.is_some());
                if response.hovered() && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                    state.selected = i;
                }
                if moved && i == state.selected {
                    response.scroll_to_me(None);
                }
                if response.clicked() {
                    chosen = Some(i);
                }
            }
        });
    }
    if enter && count > 0 {
        chosen = Some(state.selected);
    }

    footer(ui, theme);

    let entry = chosen.and_then(|i| rows.get(i))?;
    ui.close();
    if busy.running.is_some() {
        return None;
    }
    entry.action()
}

/// The branch, its distance to the upstream, the changed-file count, and
/// what is running or failed.
fn header(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, busy: &Busy) {
    let status = &snapshot.status;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::XS;
        ui.label(Icon::GitBranch.rich(IconSize::INLINE).color(theme.accent));
        ui.add(egui::Label::new(Type::MonoBody.rich(&status.branch).color(theme.foreground).strong()).truncate());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = Space::SM;
            let changed = status.files.len();
            if changed > 0 {
                ui.label(Type::Caption.rich(format!("\u{25CF} {changed} changed")).color(theme.warning))
                    .on_hover_text("Uncommitted changes go along when you switch");
            } else {
                ui.label(Type::Caption.rich("Clean").color(theme.text_tertiary));
            }
            if let Some(counts) = model::ahead_behind(status.ahead, status.behind) {
                let tip = format!("{} to push, {} to pull", status.ahead, status.behind);
                ui.label(Type::Caption.rich(counts).color(theme.text_secondary)).on_hover_text(tip);
            }
        });
    });
    if let Some(up) = &status.upstream {
        ui.label(Type::Caption.rich(format!("Tracking {up}")).color(theme.text_tertiary));
    }
    if let Some(running) = busy.running {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = Space::XS;
            ui.add(egui::Spinner::new().size(IconSize::INLINE).color(theme.text_secondary));
            ui.label(Type::Caption.rich(format!("{running}\u{2026}")).color(theme.text_secondary));
        });
    } else if let Some(error) = busy.error {
        ui.add(egui::Label::new(Type::Caption.rich(error).color(theme.error)).wrap());
    }
}

/// One branch row: icon, name with the matched letters in the accent, and
/// the detail on the right.
fn row(ui: &mut Ui, theme: &Theme, entry: &Entry, selected: bool, busy: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), Size::ROW), Sense::click());
    let tip = match (entry.kind, entry.current) {
        (_, true) => "The current branch".to_string(),
        (Kind::Remote, _) => format!("git switch --track {}", entry.name),
        (Kind::Create, _) => format!("git switch -c {}", entry.name),
        _ => format!("git switch {}", entry.name),
    };
    let response = response.on_hover_text(tip);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let response =
        if busy || entry.current { response } else { response.on_hover_cursor(egui::CursorIcon::PointingHand) };
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, Radius::SM, theme.hover_fill);
    }
    let mid = rect.center().y;
    let (icon, icon_color) = match entry.kind {
        _ if entry.current => (Icon::Check, theme.accent),
        Kind::Remote => (Icon::Cloud, theme.text_tertiary),
        Kind::Create => (Icon::Plus, theme.accent),
        Kind::Recent | Kind::Local => (Icon::GitBranch, theme.text_tertiary),
    };
    let icon_x = rect.left() + Space::SM + IconSize::INLINE / 2.0;
    paint_icon(painter, pos2(icon_x, mid), icon, IconSize::INLINE, icon_color);

    let detail_width = if entry.detail.is_empty() {
        0.0
    } else {
        // Caption, not mono: the arrows come from the icon font, which only
        // the proportional family falls back to.
        let galley = painter.layout_no_wrap(entry.detail.clone(), Type::Caption.font(), theme.text_tertiary);
        let width = galley.size().x;
        let at = pos2(rect.right() - Space::SM - width, mid - galley.size().y / 2.0);
        painter.galley(at, galley, theme.text_tertiary);
        width + Space::SM
    };

    let left = icon_x + IconSize::INLINE / 2.0 + Space::SM;
    let name_rect =
        Rect::from_min_max(pos2(left, rect.top()), pos2(rect.right() - Space::SM - detail_width, rect.bottom()));
    let base = if entry.current { theme.foreground } else { theme.text_secondary.lerp_to_gamma(theme.foreground, 0.5) };
    let job = if entry.kind == Kind::Create {
        let mut job = LayoutJob::default();
        let font = Type::Body.font();
        job.append("Create ", 0.0, TextFormat::simple(font.clone(), theme.text_secondary));
        job.append(&entry.name, 0.0, TextFormat::simple(Type::MonoBody.font(), theme.foreground));
        job
    } else {
        highlighted(&entry.name, &entry.indices, base, theme.accent, entry.current)
    };
    let mut job = job;
    job.wrap = egui::text::TextWrapping::truncate_at_width(name_rect.width().max(0.0));
    let galley = painter.layout_job(job);
    painter.with_clip_rect(name_rect).galley(pos2(left, mid - galley.size().y / 2.0), galley, base);
    response
}

/// `name` with the chars at `indices` in `hit`.
fn highlighted(name: &str, indices: &[usize], color: Color32, hit: Color32, strong: bool) -> LayoutJob {
    let font = if strong { Type::BodyStrong.font() } else { Type::Body.font() };
    let mut job = LayoutJob::default();
    for (i, c) in name.chars().enumerate() {
        let color = if indices.contains(&i) { hit } else { color };
        job.append(c.encode_utf8(&mut [0; 4]), 0.0, TextFormat::simple(font.clone(), color));
    }
    job
}

fn footer(ui: &mut Ui, theme: &Theme) {
    ui.separator();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::MD;
        let navigate = format!("{}{}", Icon::ArrowUp, Icon::ArrowDown);
        let switch = Icon::CornerDownLeft.to_string();
        for (keys, what) in [(navigate.as_str(), "navigate"), (switch.as_str(), "switch"), ("esc", "close")] {
            ui.label(Type::Caption.rich(format!("{keys} {what}")).color(theme.text_tertiary));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Branch, Status};

    fn branch(name: &str, current: bool, track: &str) -> Branch {
        Branch { name: name.into(), current, upstream: None, track: track.into() }
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            status: Status { branch: "main".into(), ..Default::default() },
            branches: vec![
                branch("feature/login", false, "[ahead 2]"),
                branch("main", true, ""),
                branch("fix", false, ""),
            ],
            remote_branches: vec!["origin/main".into(), "origin/release".into()],
            recent: vec!["fix".into(), "gone-branch".into(), "main".into()],
            ..Default::default()
        }
    }

    fn rows(query: &str) -> Vec<(Kind, String)> {
        entries(&snapshot(), query).into_iter().map(|e| (e.kind, e.name)).collect()
    }

    #[test]
    fn without_a_query_recent_then_local_then_remote() {
        let s = |k, n: &str| (k, n.to_string());
        assert_eq!(
            rows(""),
            vec![
                s(Kind::Recent, "fix"),
                s(Kind::Local, "main"),
                s(Kind::Local, "feature/login"),
                s(Kind::Remote, "origin/release"),
            ]
        );
        let all = entries(&snapshot(), "");
        assert_eq!(all[2].detail, format!("{}2", Icon::ArrowUp));
        assert!(all[1].current && all[1].action().is_none());
    }

    #[test]
    fn a_query_filters_and_offers_create() {
        let found = rows("log");
        assert_eq!(found[0], (Kind::Local, "feature/login".to_string()));
        assert_eq!(found.last().unwrap(), &(Kind::Create, "log".to_string()));
        assert_eq!(rows("relea"), vec![(Kind::Remote, "origin/release".into()), (Kind::Create, "relea".into())]);
        assert!(!rows("main").iter().any(|(k, _)| *k == Kind::Create), "exists already");
        assert!(!rows("a b").iter().any(|(k, _)| *k == Kind::Create), "not a branch name");
    }

    #[test]
    fn actions_switch_track_or_create() {
        let all = entries(&snapshot(), "relea");
        let args = |a: Option<Action>| match a {
            Some(Action::Git { args, .. }) => args,
            _ => Vec::new(),
        };
        assert_eq!(args(all[0].action()), vec!["switch", "--track", "origin/release"]);
        assert_eq!(args(all[1].action()), vec!["switch", "-c", "relea"]);
        assert_eq!(args(entries(&snapshot(), "")[0].action()), vec!["switch", "fix"]);
    }
}
