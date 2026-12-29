//! The panel's egui drawing. Nothing here changes state beyond typed text,
//! focus and scrolling: every click and key becomes an [`Action`] that the
//! plugin applies afterwards.
//!
//! The tree is virtualized: the display list ([`layout::lines`]) reserves
//! its full height, but only the rows inside the clip rect are painted and
//! interacted with. The flattened rows are cached until the tree's revision
//! changes, so an idle frame reads no file system and rebuilds nothing.

use std::sync::Arc;
use std::time::Instant;

use boo_plugin::egui::text::{LayoutJob, TextFormat};
use boo_plugin::egui::{
    self, pos2, vec2, Align, Color32, Event, EventFilter, FontId, Key, Rect, Response, Sense, Shadow, Stroke,
    StrokeKind, Ui,
};
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{paint_icon, Icon, IconSize, Motion, Radius, Space, Type, UserFont};
use boo_plugin::tree_row::{
    autoscroll, content_x, paint_drag_ghost, paint_drop_target, paint_guides, paint_note, paint_row, RowLook, HAIRLINE,
    LEFT, ROW,
};
use boo_plugin::{dnd, ui as widgets, PluginContext, Theme};

use crate::filter::Match;
use crate::git::GitStatus;
use crate::layout::{self, EditSpot, Line};
use crate::model::{self, Entry, Listing, Row, RowKind};
use crate::nav::{self, NavRow, Step};
use crate::transfer::Transfer;
use crate::{fetch, icons, Action, EditKind, FileTreePlugin, ViewSettings, SLOW_TRANSFER};

/// Folder headers that stick at most.
const MAX_STICKY: usize = 5;

/// The drop shadow under the sticky folder headers.
const STICKY_SHADOW: Shadow = Shadow { offset: [0, 1], blur: 6, spread: 0, color: Color32::from_black_alpha(31) };

/// The id the tree's context menus answer to.
fn menu_owner() -> egui::Id {
    egui::Id::unique("boo.file-tree.menu")
}

/// The color a git status paints a name in.
fn git_color(theme: &Theme, status: GitStatus) -> Color32 {
    match status {
        GitStatus::Ignored => theme.text_tertiary,
        GitStatus::Untracked | GitStatus::Added => theme.success,
        GitStatus::Renamed => theme.info,
        GitStatus::Modified => theme.warning,
        GitStatus::Deleted | GitStatus::Conflicted => theme.error,
    }
}

/// `text` with the characters at `highlights` in the accent color.
fn highlighted(text: &str, highlights: &[usize], theme: &Theme, base: Color32, font: &FontId) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (i, c) in text.chars().enumerate() {
        let color = if highlights.contains(&i) { theme.accent } else { base };
        let mut buf = [0u8; 4];
        job.append(c.encode_utf8(&mut buf), 0.0, TextFormat::simple(font.clone(), color));
    }
    job
}

fn item(label: &str, icon: Icon) -> MenuItem {
    MenuItem::new("", label).icon(icon)
}

/// The context menu for one file or folder.
fn node_menu(entry: &Entry, root: &str, terminal_navigation: bool) -> ActionMenu<Action> {
    let path = entry.path.clone();
    let mut menu = ActionMenu::new();
    if entry.is_dir {
        let browse = (item("Show in Files", Icon::FolderOpen), Action::Browse(path.clone()));
        let cd = (item("Open in Terminal", Icon::SquareTerminal), Action::Cd(path.clone()));
        let (first, second) = if terminal_navigation { (cd, browse) } else { (browse, cd) };
        menu.add(first.0, first.1).add(second.0, second.1);
        menu.add(item("Open in New Terminal Tab", Icon::Terminal), Action::NewTerminalTab(path.clone()));
        menu.add(item("Collapse Folders Inside", Icon::Minimize), Action::CollapseBelow(path.clone()));
    } else {
        menu.add(item("Open", Icon::File), Action::Open(path.clone()));
        menu.add(item("Open With Default App", Icon::ExternalLink), Action::OpenExternal(path.clone()));
        let ext = boo_plugin::files::extension(&entry.name);
        if boo_plugin::files::is_html(&ext) || boo_plugin::files::PDF_EXTENSIONS.contains(&ext.as_str()) {
            menu.add(MenuItem::new("", "Open in Browser Tab"), Action::OpenInBrowser(path.clone()));
        }
        if cfg!(target_os = "macos") {
            menu.add(item("Quick Look", Icon::Eye), Action::QuickLook(path.clone()));
        }
        menu.add(MenuItem::new("", "Print in Terminal (cat)"), Action::Cat(path.clone()));
    }
    menu.separator();
    menu.add(item("Paste Path to Terminal", Icon::SquareTerminal), Action::PastePath(path.clone()));
    menu.add(item("Copy Path", Icon::Copy).shortcut("Primary+C"), Action::CopyPath(path.clone()));
    if model::relative_path(&path, root).is_some() {
        menu.action("Copy Relative Path", Action::CopyRelativePath(path.clone()));
    }
    menu.action(reveal_label(), Action::Reveal(path.clone()));
    menu.separator();
    let dir = if entry.is_dir { path.clone() } else { model::parent(&path) };
    menu.add(item("New File\u{2026}", Icon::FilePlus), Action::StartCreate { dir: dir.clone(), folder: false });
    menu.add(item("New Folder\u{2026}", Icon::FolderPlus), Action::StartCreate { dir: dir.clone(), folder: true });
    menu.add(item("Rename\u{2026}", Icon::Pencil), Action::StartRename(path.clone()));
    menu.action("Duplicate", Action::Duplicate(path.clone()));
    menu.add(item("Paste", Icon::Clipboard).shortcut("Primary+V"), Action::PasteFiles(dir));
    menu.separator();
    let delete = if fetch::has_trash() { "Move to Trash" } else { "Delete\u{2026}" };
    menu.add(item(delete, Icon::Trash).destructive(), Action::AskDelete(path));
    menu
}

/// The context menu for the panel's own folder (the empty space).
fn root_menu(root: &str) -> ActionMenu<Action> {
    let root = root.to_string();
    let mut menu = ActionMenu::new();
    menu.add(item("New File\u{2026}", Icon::FilePlus), Action::StartCreate { dir: root.clone(), folder: false });
    menu.add(item("New Folder\u{2026}", Icon::FolderPlus), Action::StartCreate { dir: root.clone(), folder: true });
    menu.add(item("Paste", Icon::Clipboard).shortcut("Primary+V"), Action::PasteFiles(root.clone()));
    menu.separator();
    menu.add(item("Paste Path to Terminal", Icon::SquareTerminal), Action::PastePath(root.clone()));
    menu.add(item("Copy Path", Icon::Copy), Action::CopyPath(root.clone()));
    menu.action(reveal_label(), Action::Reveal(root));
    menu.separator();
    menu.add(item("Refresh", Icon::RefreshCw), Action::Refresh);
    menu.add(item("Collapse All", Icon::Minimize), Action::CollapseAll);
    menu
}

fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else {
        "Show in File Manager"
    }
}

/// The file or folder a row shows.
fn node(row: &Row) -> Option<&Entry> {
    match &row.kind {
        RowKind::Node(entry) => Some(entry),
        _ => None,
    }
}

/// The folder a new item goes in: the selected folder, the selected file's
/// folder, or the root.
fn create_dir(selected: Option<&str>, root: &str) -> String {
    match selected.filter(|s| model::relative_path(s, root).is_some_and(|r| !r.is_empty())) {
        Some(path) if fetch::is_dir(path) => path.to_string(),
        Some(path) => model::parent(path),
        None => root.to_string(),
    }
}

impl FileTreePlugin {
    /// Draws the pinned header and navigation bar and returns what the user asked for.
    pub(crate) fn draw_header(&mut self, ui: &mut Ui, cx: &PluginContext, settings: &ViewSettings) -> Vec<Action> {
        let mut actions = Vec::new();
        let terminal = cx.terminal;
        if terminal.is_remote() || terminal.cwd.is_empty() {
            widgets::Header::new("Files").show(ui, cx.theme, |_| {});
            return actions;
        }
        let root = self.root(terminal);
        self.header(ui, cx.theme, &root, &mut actions);
        if settings.show_navigation_bar {
            self.navigation_bar(ui, cx, &root, &mut actions);
        }
        actions
    }

    /// Draws the panel and returns what the user asked for.
    pub(crate) fn draw(&mut self, ui: &mut Ui, cx: &PluginContext, settings: &ViewSettings) -> Vec<Action> {
        let theme = cx.theme;
        let terminal = cx.terminal;
        let mut actions = Vec::new();
        if let Some(action) = ActionMenu::<Action>::take(ui.ctx(), menu_owner()) {
            actions.push(action);
        }
        if terminal.is_remote() {
            widgets::EmptyState::new(Icon::FolderTree, "Remote session")
                .body("Files are not available in a remote session. Use the remote explorer.")
                .show(ui, theme);
            return actions;
        }
        if terminal.cwd.is_empty() {
            widgets::EmptyState::new(Icon::FolderTree, "No folder yet")
                .body("Focus a terminal to see the files of its folder.")
                .show(ui, theme);
            return actions;
        }
        let root = self.root(terminal);
        // Where this panel's content starts, so the filler below can be sized
        // from the viewport instead of from the scrolled clip rect.
        let start = ui.max_rect().top();
        if settings.show_filter_bar {
            self.filter_bar(ui, settings, &mut actions);
        }
        self.notices(ui, theme, &mut actions);
        let tree_id = ui.make_persistent_id("boo.file-tree.rows");
        if self.filter.active() {
            self.filter_results(ui, theme, &root, &mut actions);
        } else {
            self.tree_view(ui, cx, settings, &root, tree_id, &mut actions);
        }
        // The empty space below the rows takes the folder-level menu. It
        // fills what is left of the viewport only, so a long tree does not
        // scroll on into a screen of blank space. A tree that fills the
        // viewport gets none, or it would scroll on past its last row.
        // Sized from the viewport height, not down to the clip rect's bottom:
        // after a long tree shrinks (another root, a collapse) while scrolled
        // down, filling to the clip kept the content as tall as the old
        // offset, so the scroll area never clamped it and showed blank space.
        let clip = ui.clip_rect();
        let used = ui.cursor().top() - start;
        let height = (clip.height() - used).min(clip.bottom() - ui.cursor().top());
        if height > 1.0 {
            let (_, background) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
            if background.secondary_clicked() {
                root_menu(&root).show(ui.ctx(), menu_owner());
            }
            // A click on nothing selects the folder itself, so a paste goes there.
            if background.clicked() && !self.filter.active() {
                actions.push(Action::Deselect);
                background.ctx.memory_mut(|m| m.request_focus(tree_id));
            }
        }
        drag_ghost(ui.ctx(), theme);
        actions
    }

    /// "Files", the folder's name and the tree's buttons.
    fn header(&self, ui: &mut Ui, theme: &Theme, root: &str, actions: &mut Vec<Action>) {
        let name = model::file_name(root);
        widgets::Header::new("Files").context(name, Some(root)).show(ui, theme, |bar| {
            if bar.button(Icon::RefreshCw, "Refresh").clicked() {
                actions.push(Action::Refresh);
            }
            if bar.button(Icon::Minimize, "Collapse all folders").clicked() {
                actions.push(Action::CollapseAll);
            }
            if bar.button(Icon::FolderPlus, "New folder").clicked() {
                let dir = create_dir(self.selected.as_deref(), root);
                actions.push(Action::StartCreate { dir, folder: true });
            }
            if bar.button(Icon::FilePlus, "New file").clicked() {
                let dir = create_dir(self.selected.as_deref(), root);
                actions.push(Action::StartCreate { dir, folder: false });
            }
        });
    }

    fn navigation_bar(&self, ui: &mut Ui, cx: &PluginContext, root: &str, actions: &mut Vec<Action>) {
        let theme = cx.theme;
        let browse = self.browse.get(&cx.terminal.tab);
        let can_back = browse.is_some_and(|b| b.can_go_back());
        let can_forward = browse.is_some_and(|b| b.can_go_forward());
        let detached = browse.is_some_and(|b| b.is_detached());
        let has_parent = model::parent(root) != root;
        widgets::toolbar(ui, |ui| {
            let mut nav = |ui: &mut Ui, enabled: bool, icon: Icon, tip: &str, action: Action| {
                if ui.add_enabled_ui(enabled, |ui| widgets::action(ui, icon, tip)).inner.clicked() {
                    actions.push(action);
                }
            };
            nav(ui, can_back, Icon::ChevronLeft, "Back", Action::Back);
            nav(ui, can_forward, Icon::ChevronRight, "Forward", Action::Forward);
            nav(ui, has_parent, Icon::ArrowUp, "Parent folder", Action::Up);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if detached {
                    nav(ui, true, Icon::Locate, "Back to the terminal folder", Action::Attach);
                    nav(ui, true, Icon::SquareTerminal, "Change the terminal to this folder", Action::CdRoot);
                }
                ui.add_space(Space::XS);
                let path = model::abbreviate(root, &fetch::home_dir());
                let color = if detached { theme.accent } else { theme.text_secondary };
                ui.add(egui::Label::new(Type::Body.rich(path).color(color)).truncate()).on_hover_text(root);
            });
        });
    }

    fn filter_bar(&mut self, ui: &mut Ui, settings: &ViewSettings, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = Space::XS;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let hidden = if settings.show_hidden { "Hide hidden files" } else { "Show hidden files" };
                let icon = if settings.show_hidden { Icon::Eye } else { Icon::EyeOff };
                if widgets::tool_button(ui, icon, hidden).clicked() {
                    actions.push(Action::ToggleHidden);
                }
                let response = widgets::search(ui, &mut self.filter.query, "Filter files");
                if response.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                    actions.push(Action::ClearFilter);
                }
                if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    if let Some(first) = self.filter.results.first() {
                        actions.push(Action::FilterPick { rel: first.entry.rel.clone(), is_dir: first.entry.is_dir });
                    }
                }
            });
        });
    }

    fn notices(&self, ui: &mut Ui, theme: &Theme, actions: &mut Vec<Action>) {
        if let Some(first) = self.transfers.first() {
            let elapsed = first.started.elapsed();
            if elapsed < SLOW_TRANSFER {
                ui.ctx().request_repaint_after(SLOW_TRANSFER - elapsed);
            } else {
                widgets::empty(ui, theme, if first.moves { "Moving\u{2026}" } else { "Copying\u{2026}" });
            }
        }
        if let Some(notice) = &self.notice {
            ui.horizontal_wrapped(|ui| {
                if notice.error {
                    widgets::error(ui, theme, &notice.text);
                } else {
                    widgets::empty(ui, theme, &notice.text);
                }
                if widgets::tool_button(ui, Icon::X, "Dismiss").clicked() {
                    actions.push(Action::DismissNotice);
                }
            });
        }
    }

    fn filter_results(&self, ui: &mut Ui, theme: &Theme, root: &str, actions: &mut Vec<Action>) {
        if self.filter.results.is_empty() {
            let text = if self.filter.searching() { "Searching\u{2026}" } else { "No matching files" };
            widgets::empty(ui, theme, text);
            return;
        }
        let mut over = dnd::over(ui.ctx(), ui.clip_rect());
        for m in &self.filter.results {
            let response = result_row(ui, theme, m);
            if response.clicked() {
                actions.push(Action::FilterPick { rel: m.entry.rel.clone(), is_dir: m.entry.is_dir });
            }
            if response.secondary_clicked() {
                let path = model::join(root, &m.entry.rel);
                let entry = Entry { name: m.entry.name().to_string(), path, is_dir: m.entry.is_dir };
                node_menu(&entry, root, false).show(ui.ctx(), menu_owner());
            }
            if response.drag_started() {
                dnd::start(ui.ctx(), vec![model::join(root, &m.entry.rel)]);
            }
            if let Some(over) = over.take_if(|over| response.rect.contains(over.pos)) {
                let path = model::join(root, &m.entry.rel);
                let dir = if m.entry.is_dir { path } else { model::parent(&path) };
                drop_into(ui, theme, root, &dir, response.rect, over, actions);
            }
        }
    }

    /// The rows of `root`'s tree, flattened again only when it changed.
    fn cached_rows(&mut self, root: &str, show_hidden: bool) -> Arc<Vec<Row>> {
        let Some(tree) = self.trees.get(root) else { return Arc::default() };
        let fresh = self
            .rows
            .key
            .as_ref()
            .is_some_and(|(r, rev, hidden)| r == root && *rev == tree.revision() && *hidden == show_hidden);
        if !fresh {
            self.rows.rows = Arc::new(tree.rows(show_hidden));
            self.rows.key = Some((root.to_string(), tree.revision(), show_hidden));
        }
        self.rows.rows.clone()
    }

    fn tree_view(
        &mut self,
        ui: &mut Ui,
        cx: &PluginContext,
        settings: &ViewSettings,
        root: &str,
        tree_id: egui::Id,
        actions: &mut Vec<Action>,
    ) {
        let theme = cx.theme;
        let Some(tree) = self.trees.get(root) else { return };
        if matches!(tree.listing(root), Some(Listing::Failed)) {
            widgets::error(ui, theme, "This folder cannot be read.");
            return;
        }
        let tree_loading = tree.any_loading();
        let rows = self.cached_rows(root, settings.show_hidden);
        let spot = self.edit.as_ref().map(|e| match e.kind {
            EditKind::Rename => EditSpot::Rename(e.path.as_deref().unwrap_or_default()),
            _ if e.dir == root => EditSpot::Top,
            _ => EditSpot::Into(&e.dir),
        });
        let lines = layout::lines(&rows, spot);

        let ctx = ui.ctx().clone();
        let (list, _) = ui.allocate_exact_size(vec2(ui.available_width(), lines.len() as f32 * ROW), Sense::hover());
        let list_response = ui.interact(list, tree_id, Sense::click());
        if list_response.clicked() {
            list_response.request_focus();
        } else if list_response.clicked_elsewhere() && list_response.has_focus() {
            list_response.surrender_focus();
        }
        let focused = list_response.has_focus();
        if focused {
            let filter = EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(tree_id, filter));
        }
        let line_rect =
            |i: usize| Rect::from_min_size(pos2(list.left(), list.top() + i as f32 * ROW), vec2(list.width(), ROW));
        let clip = ui.clip_rect();
        let first = (((clip.top() - list.top()) / ROW).floor().max(0.0) as usize).min(lines.len());
        let last = (((clip.bottom() - list.top()) / ROW).ceil().max(0.0) as usize).min(lines.len());
        let offset = clip.top() - list.top();
        let levels = if settings.sticky_folders { layout::levels(&rows, &lines) } else { Vec::new() };
        let max_sticky = ((clip.height() / ROW / 3.0) as usize).clamp(1, MAX_STICKY);

        if let Some(target) = self.scroll_to.take() {
            let found = lines
                .iter()
                .position(|l| matches!(l, Line::Row(r) if node(&rows[*r]).is_some_and(|e| e.path == target)));
            if let Some(i) = found {
                // A row above the view or under the sticky headers goes just
                // below the folders that pin over it; any other row scrolls
                // only as far as it must.
                let covered = i as f32 * ROW < layout::header_bottom(&levels, ROW, offset, max_sticky);
                if settings.sticky_folders && covered {
                    let top = list.top() + layout::reveal_offset(&levels, ROW, i, max_sticky);
                    let rect = Rect::from_min_size(pos2(list.left(), top), vec2(list.width(), ROW));
                    ui.scroll_to_rect(rect, Some(Align::TOP));
                } else {
                    ui.scroll_to_rect(line_rect(i), None);
                }
            } else if tree_loading {
                // A new item shows once its folder is read again.
                self.scroll_to = Some(target);
            }
        }

        if focused && self.edit.is_none() {
            let page = ((clip.height() / ROW) as isize - 1).max(1);
            self.keyboard(ui, &rows, &lines, page, actions);
            if dnd::paste_requested(&ctx) {
                actions.push(Action::PasteFiles(create_dir(self.selected.as_deref(), root)));
            }
        }

        let painter = ui.painter().clone();
        let selected = self.selected.clone();
        let git = if settings.git_decorations { self.git_status() } else { None };
        let look = row_look(|entry: &Entry, row: &Row| {
            let status = git
                .and_then(|g| g.status(&entry.path, entry.is_dir))
                .filter(|s| *s != GitStatus::Ignored || settings.dim_ignored);
            let family = icons::family(&entry.name, entry.is_dir);
            let chevron = entry.is_dir.then(|| {
                ctx.animate_bool_with_time(
                    tree_id.with(("chevron", &entry.path)),
                    row.expanded,
                    Motion::secs(&ctx, Motion::CHEVRON),
                )
            });
            RowLook {
                depth: row.depth,
                chevron,
                icon: settings.show_icons.then(|| (icons::icon(family, row.expanded), icons::tint(family, theme))),
                name: &entry.name,
                color: status.map_or(theme.text, |s| git_color(theme, s)),
                badge: status
                    .filter(|_| !entry.is_dir)
                    .map(|s| (s.badge(), git_color(theme, s)))
                    .filter(|(badge, _)| !badge.is_empty()),
            }
        });
        let mut focus_tree = false;
        let mut scroll_to = None;
        let mut edit_line = None;
        for (i, line) in lines.iter().enumerate() {
            let row = match *line {
                Line::Edit { depth } => {
                    edit_line = Some((i, depth));
                    continue;
                }
                Line::Row(r) => &rows[r],
            };
            if i < first || i >= last {
                continue;
            }
            let rect = line_rect(i);
            let Some(entry) = node(row) else {
                paint_guides(&painter, theme, rect, row.depth);
                let (text, color) = match row.kind {
                    RowKind::Failed => ("Cannot be read", theme.error),
                    RowKind::Loading => ("Loading\u{2026}", theme.text_tertiary),
                    _ => ("Empty", theme.text_tertiary),
                };
                paint_note(&painter, rect, row.depth, text, color);
                continue;
            };
            let response = ui.interact(rect, tree_id.with(&entry.path), Sense::click_and_drag());
            if selected.as_deref() == Some(entry.path.as_str()) {
                painter.rect_filled(rect, Radius::CONTROL, theme.tab_active);
                if focused {
                    let ring = Stroke::new(HAIRLINE, theme.focus_ring);
                    painter.rect_stroke(rect, Radius::CONTROL, ring, StrokeKind::Inside);
                }
            } else if response.hovered() {
                painter.rect_filled(rect, Radius::CONTROL, theme.row_hover);
            }
            paint_guides(&painter, theme, rect, row.depth);
            paint_row(&painter, theme, rect, &look(entry, row));
            row_actions(&response, entry, root, settings, actions, &mut focus_tree);
            if dnd::payload(&ctx).is_none() {
                response.on_hover_text_at_pointer(&entry.path);
            }
        }

        // Folder headers stick over the rows they hold. Interacted after the
        // rows, so they win the pointer; deepest first, so an outer header
        // covers the one sliding up under it.
        let headers =
            if settings.sticky_folders { layout::sticky_headers(&levels, ROW, offset, max_sticky) } else { Vec::new() };
        if !headers.is_empty() {
            let fill = if theme.sidebar.a() == u8::MAX { theme.sidebar } else { theme.surface };
            // A soft drop shadow under the pinned rows lifts them off the tree.
            let (top, low) = headers.iter().fold((f32::MAX, f32::MIN), |(t, l), s| (t.min(s.y), l.max(s.y)));
            let block = Rect::from_x_y_ranges(list.x_range(), list.top() + top..=list.top() + low + ROW);
            painter.add(STICKY_SHADOW.as_shape(block, 0.0));
            let mut bottom: Option<f32> = None;
            for sticky in headers.iter().rev() {
                let Line::Row(r) = lines[sticky.index] else { continue };
                let row = &rows[r];
                let Some(entry) = node(row) else { continue };
                let rect = Rect::from_min_size(pos2(list.left(), list.top() + sticky.y), vec2(list.width(), ROW));
                painter.rect_filled(rect, 0.0, fill);
                let response = ui.interact(rect, tree_id.with(("sticky", &entry.path)), Sense::click());
                if response.hovered() {
                    painter.rect_filled(rect, Radius::CONTROL, theme.row_hover);
                }
                paint_guides(&painter, theme, rect, row.depth);
                paint_row(&painter, theme, rect, &look(entry, row));
                if response.clicked() {
                    let on_chevron = response.interact_pointer_pos().is_some_and(|p| p.x < content_x(rect, row.depth));
                    if on_chevron {
                        actions.push(Action::Collapse(entry.path.clone()));
                    }
                    actions.push(Action::Select(entry.path.clone()));
                    scroll_to = Some(entry.path.clone());
                    focus_tree = true;
                }
                if response.secondary_clicked() {
                    actions.push(Action::Select(entry.path.clone()));
                    node_menu(entry, root, settings.terminal_navigation).show(&ctx, menu_owner());
                }
                bottom = Some(bottom.map_or(rect.bottom(), |b| b.max(rect.bottom())));
            }
            if let Some(y) = bottom {
                painter.hline(list.x_range(), y, Stroke::new(HAIRLINE, theme.separator));
            }
        }

        if let Some(over) = dnd::over(&ctx, clip) {
            autoscroll(ui, clip, over.pos);
            let sticky = headers.iter().rev().find_map(|s| {
                let top = list.top() + s.y;
                (top..top + ROW).contains(&over.pos.y).then_some(s.index)
            });
            let line = sticky.or_else(|| {
                let i = ((over.pos.y - list.top()) / ROW).floor();
                (i >= 0.0 && (i as usize) < lines.len()).then_some(i as usize)
            });
            let target = line.and_then(|i| layout::drop_folder(&rows, &lines, i));
            let (dir, rect) = match &target {
                Some((folder, last)) => {
                    let Line::Row(r) = lines[*folder] else { return };
                    let Some(entry) = node(&rows[r]) else { return };
                    // Pinned, the folder starts at its header.
                    let pinned = headers.iter().find(|s| s.index == *folder).map(|s| list.top() + s.y);
                    let top = pinned.unwrap_or_else(|| line_rect(*folder).top());
                    let bottom = line_rect(*last).bottom().max(top + ROW);
                    (entry.path.as_str(), Rect::from_x_y_ranges(list.x_range(), top..=bottom))
                }
                None => (root, clip),
            };
            drop_into(ui, theme, root, dir, rect.intersect(clip), over, actions);
        }

        if focus_tree {
            ui.memory_mut(|m| m.request_focus(tree_id));
        }
        if scroll_to.is_some() {
            self.scroll_to = scroll_to;
        }
        // The name field is drawn even when scrolled away, so it keeps focus.
        if let Some((i, depth)) = edit_line {
            self.edit_row(ui, theme, line_rect(i), depth, tree_id, actions);
        }
    }

    /// Arrow keys, Home/End, Page Up/Down, Return (rename), Space (Quick
    /// Look), Cmd/Ctrl+C (copy path) and type-ahead for the focused tree.
    fn keyboard(&mut self, ui: &Ui, rows: &[Row], lines: &[Line], page: isize, actions: &mut Vec<Action>) {
        let nav_rows: Vec<NavRow> = lines
            .iter()
            .filter_map(|line| match *line {
                Line::Row(r) => node(&rows[r]).map(|e| NavRow {
                    path: &e.path,
                    name: &e.name,
                    depth: rows[r].depth,
                    is_dir: e.is_dir,
                    expanded: rows[r].expanded,
                }),
                Line::Edit { .. } => None,
            })
            .collect();
        let mut current = nav::position(&nav_rows, self.selected.as_deref());
        let len = nav_rows.len();
        let now = Instant::now();
        let mut copy = false;
        let mut select = |index: Option<usize>, current: &mut Option<usize>, actions: &mut Vec<Action>| {
            if let Some(i) = index.filter(|i| *i < len) {
                *current = Some(i);
                actions.push(Action::Select(nav_rows[i].path.to_string()));
                self.scroll_to = Some(nav_rows[i].path.to_string());
            }
        };
        let events = ui.input(|i| i.events.clone());
        for event in &events {
            match event {
                Event::Copy => copy = true,
                Event::Key { key, physical_key, pressed: true, modifiers, .. } => {
                    if modifiers.command {
                        if *key == Key::C || *physical_key == Some(Key::C) {
                            copy = true;
                        }
                        continue;
                    }
                    let step = match key {
                        Key::ArrowDown => Some(Step::Select(nav::move_by(len, current, 1).unwrap_or(0))),
                        Key::ArrowUp => Some(Step::Select(nav::move_by(len, current, -1).unwrap_or(0))),
                        Key::PageDown => Some(Step::Select(nav::move_by(len, current, page).unwrap_or(0))),
                        Key::PageUp => Some(Step::Select(nav::move_by(len, current, -page).unwrap_or(0))),
                        Key::Home => Some(Step::Select(0)),
                        Key::End => Some(Step::Select(len.saturating_sub(1))),
                        Key::ArrowLeft => current.and_then(|c| nav::left(&nav_rows, c)),
                        Key::ArrowRight => current.and_then(|c| nav::right(&nav_rows, c)),
                        Key::Enter => {
                            if let Some(c) = current {
                                actions.push(Action::StartRename(nav_rows[c].path.to_string()));
                            }
                            None
                        }
                        _ => None,
                    };
                    match step {
                        Some(Step::Select(i)) => select(Some(i), &mut current, actions),
                        Some(Step::Expand(path)) => actions.push(Action::Expand(path)),
                        Some(Step::Collapse(path)) => actions.push(Action::Collapse(path)),
                        None => {}
                    }
                }
                // Space arrives as text too: Quick Look, unless it continues
                // a type-ahead search.
                Event::Text(text) if text == " " && !self.type_ahead.active(now) => {
                    if let Some(c) = current {
                        actions.push(Action::QuickLook(nav_rows[c].path.to_string()));
                    }
                }
                Event::Text(text) if !text.chars().any(char::is_control) => {
                    let found = self.type_ahead.push(text, now, &nav_rows, current);
                    select(found, &mut current, actions);
                }
                _ => {}
            }
        }
        if copy {
            if let Some(c) = current {
                actions.push(Action::CopyPath(nav_rows[c].path.to_string()));
            }
        }
    }

    /// The text field for a new or renamed item, in `rect`.
    fn edit_row(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        rect: Rect,
        depth: usize,
        tree_id: egui::Id,
        actions: &mut Vec<Action>,
    ) {
        let Some(edit) = self.edit.as_mut() else { return };
        let hint = match edit.kind {
            EditKind::NewFile => "File name (a/b.txt makes folders)",
            EditKind::NewFolder => "Folder name",
            EditKind::Rename => "New name",
        };
        let is_dir = match edit.kind {
            EditKind::NewFolder => true,
            EditKind::NewFile => false,
            EditKind::Rename => edit.path.as_deref().is_some_and(fetch::is_dir),
        };
        let family = icons::family(&edit.text, is_dir);
        let x = content_x(rect, depth);
        let icon_center = pos2(x + IconSize::STANDARD / 2.0, rect.center().y);
        paint_icon(
            ui.painter(),
            icon_center,
            icons::icon(family, false),
            IconSize::STANDARD,
            icons::tint(family, theme),
        );
        let field = Rect::from_min_max(
            pos2(x + IconSize::STANDARD + Space::ICON_GAP, rect.top() + Space::XXS),
            pos2(rect.right() - Space::SM, rect.bottom() - Space::XXS),
        );
        // The look of the workspace rename field: a backdrop with a border,
        // ringed while focused, the text centred in it.
        let visuals = ui.visuals();
        let border = visuals.widgets.inactive.bg_stroke;
        ui.painter().rect(field, Radius::CONTROL, visuals.extreme_bg_color, border, egui::StrokeKind::Inside);
        let response = ui.put(
            field,
            egui::TextEdit::singleline(&mut edit.text)
                .hint_text(Type::Body.rich(hint))
                .font(Type::Body.font())
                .frame(egui::Frame::NONE.inner_margin(egui::vec2(Space::XS, 0.0)))
                .desired_width(field.width())
                .align(egui::Align2::LEFT_CENTER),
        );
        boo_plugin::style::focus_ring_at(ui, &response, field, Radius::CONTROL);
        if !edit.focused {
            response.request_focus();
            edit.focused = true;
            ui.scroll_to_rect(rect, None);
        }
        let done = if ui.input(|i| i.key_pressed(Key::Escape)) {
            actions.push(Action::CancelEdit);
            true
        } else if response.lost_focus() {
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            actions.push(if enter { Action::CommitEdit } else { Action::CancelEdit });
            enter
        } else {
            false
        };
        // Back to the tree after Return or Escape, not after a click away.
        if done {
            ui.memory_mut(|m| m.request_focus(tree_id));
        }
    }
}

/// What a click, double-click, right-click or drag on a tree row asks for.
fn row_actions(
    response: &Response,
    entry: &Entry,
    root: &str,
    settings: &ViewSettings,
    actions: &mut Vec<Action>,
    focus_tree: &mut bool,
) {
    let path = &entry.path;
    if response.drag_started() {
        dnd::start(&response.ctx, vec![path.clone()]);
    }
    if response.double_clicked() {
        if entry.is_dir {
            actions.push(Action::Activate(path.clone()));
        }
    } else if response.clicked() {
        *focus_tree = true;
        actions.push(Action::Select(path.clone()));
        actions.push(if entry.is_dir { Action::Toggle(path.clone()) } else { Action::Open(path.clone()) });
    }
    if response.secondary_clicked() {
        actions.push(Action::Select(path.clone()));
        node_menu(entry, root, settings.terminal_navigation).show(&response.ctx, menu_owner());
    }
}

fn result_row(ui: &mut Ui, theme: &Theme, m: &Match) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click_and_drag());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter_at(rect);
    if response.hovered() {
        painter.rect_filled(rect, Radius::CONTROL, theme.row_hover);
    }
    let y = rect.center().y;
    let x = rect.left() + LEFT;
    let family = icons::family(m.entry.name(), m.entry.is_dir);
    let icon_center = pos2(x + IconSize::STANDARD / 2.0, y);
    paint_icon(&painter, icon_center, icons::icon(family, false), IconSize::STANDARD, icons::tint(family, theme));
    let text_x = x + IconSize::STANDARD + Space::ICON_GAP;
    let font = UserFont::sidebar(ui.ctx());
    let job = if m.in_path {
        highlighted(&m.entry.rel, &m.highlights, theme, theme.text, &font)
    } else {
        let mut job = highlighted(m.entry.name(), &m.highlights, theme, theme.text, &font);
        let dir = model::parent(&m.entry.rel);
        if dir != m.entry.rel && !dir.is_empty() && dir != "/" {
            job.append(&format!("  {dir}"), 0.0, TextFormat::simple(font.clone(), theme.text_tertiary));
        }
        job
    };
    let galley = painter.layout_job(job);
    let clip = Rect::from_min_max(pos2(text_x, rect.top()), rect.right_bottom());
    painter.with_clip_rect(clip).galley(pos2(text_x, y - galley.size().y / 2.0), galley, theme.text);
    response
}

/// The dragged file's icon and name beside the pointer, while a drag from
/// the tree is on its way to a folder or a terminal.
fn drag_ghost(ctx: &egui::Context, theme: &Theme) {
    let Some(paths) = dnd::payload(ctx) else { return };
    let name = match paths.as_slice() {
        [one] => model::file_name(one).to_string(),
        many => format!("{} items", many.len()),
    };
    let is_dir = paths.len() == 1 && fetch::is_dir(&paths[0]);
    let family = icons::family(model::file_name(&paths[0]), is_dir);
    paint_drag_ghost(ctx, theme, &name, icons::icon(family, false), icons::tint(family, theme));
}

/// Ties a row's look to the entry it borrows its name from.
fn row_look<F: for<'a> Fn(&'a Entry, &Row) -> RowLook<'a>>(f: F) -> F {
    f
}

/// Rings `rect`, the folder `dir` a path drag is over, and asks for the copy
/// (files from another app) or move (this tree's own) once let go.
fn drop_into(ui: &Ui, theme: &Theme, root: &str, dir: &str, rect: Rect, over: dnd::Over, actions: &mut Vec<Action>) {
    let moves = !over.external;
    if moves && !over.paths.iter().all(|path| can_move(path, dir, root)) {
        return;
    }
    if over.released {
        actions.push(Action::Transfer(Transfer { sources: over.paths, dest: dir.to_string(), moves }));
    } else {
        paint_drop_target(ui, theme, rect);
    }
}

/// Whether dragging `path` onto the folder `dir` moves anything: only items
/// of this tree, and not into the folder they are in or into themselves.
fn can_move(path: &str, dir: &str, root: &str) -> bool {
    model::relative_path(path, root).is_some_and(|rel| !rel.is_empty())
        && model::parent(path) != dir
        && model::relative_path(dir, path).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_moves_only_within_the_tree_and_to_another_folder() {
        assert!(can_move("/r/a/x", "/r", "/r"));
        assert!(can_move("/r/x", "/r/a", "/r"));
        assert!(!can_move("/r/x", "/r", "/r"), "already there");
        assert!(!can_move("/r/a", "/r/a", "/r"), "itself");
        assert!(!can_move("/r/a", "/r/a/b", "/r"), "below itself");
        assert!(!can_move("/other/x", "/r", "/r"), "another tree");
    }
}
