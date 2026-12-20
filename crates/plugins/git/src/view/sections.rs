use super::*;

/// The branch as a chip (a click opens the branch picker) and the counts to
/// push and pull.
pub(super) fn branch_line(
    ui: &mut Ui,
    theme: &Theme,
    snapshot: &Snapshot,
    state: &mut ViewState,
    busy: branch_picker::Busy,
    out: &mut Vec<Intent>,
) {
    let status = &snapshot.status;
    // Caption, not mono: only the proportional family falls back to the icon
    // font that draws the arrows.
    let pills: Vec<(RichText, String)> = sync_parts(status)
        .into_iter()
        .map(|p| (Type::CaptionStrong.rich(format!("{} {}", p.icon, p.text)).color(sync_color(theme, p.tone)), p.tip))
        .collect();
    let pills_width: f32 = pills
        .iter()
        .map(|(text, _)| {
            let galley =
                ui.painter().layout_no_wrap(text.text().to_owned(), Type::CaptionStrong.font(), Color32::WHITE);
            galley.size().x + Space::SM
        })
        .sum();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::SM;
        let chip = branch_chip(ui, theme, &status.branch, ui.available_width() - pills_width - Space::SM);
        let tip = match &status.upstream {
            Some(up) => format!("{} \u{2192} {up}\nClick to switch branches", status.branch),
            None => format!("{} (no upstream)\nClick to switch branches", status.branch),
        };
        let chip = chip.on_hover_text(tip);
        let picked = egui::Popup::from_toggle_button_response(&chip)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(branch_picker::frame(theme, ui.ctx()))
            .show(|ui| branch_picker::show(ui, theme, snapshot, &mut state.picker, busy));
        if let Some(action) = picked.and_then(|r| r.inner) {
            out.push(Intent::Run(action));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for (text, tip) in pills.into_iter().rev() {
                ui.label(text).on_hover_text(tip);
            }
        });
    });
}

/// A pill with the branch icon and name in [`Type::MonoCaption`].
pub(super) fn branch_chip(ui: &mut Ui, theme: &Theme, branch: &str, max_width: f32) -> Response {
    let height = Size::CONTROL_SM;
    let chrome = Space::MD + IconSize::INLINE + Space::XS + Space::MD;
    let name = ui.painter().layout_no_wrap(branch.to_string(), Type::MonoCaption.font(), theme.foreground);
    let width = (chrome + name.size().x).min(max_width.max(chrome + MIN_DIR_WIDTH));
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if ui.is_rect_visible(rect) {
        let hover =
            ui.ctx().animate_bool_with_time(response.id, response.hovered(), Motion::secs(ui.ctx(), Motion::HOVER));
        let fill = theme.control_fill.lerp_to_gamma(theme.hover_fill, hover);
        let painter = ui.painter();
        painter.rect_filled(rect, height / 2.0, fill);
        let mut x = rect.left() + Space::MD;
        paint_icon(
            painter,
            pos2(x + IconSize::INLINE / 2.0, rect.center().y),
            Icon::GitBranch,
            IconSize::INLINE,
            theme.accent,
        );
        x += IconSize::INLINE + Space::XS;
        let name = truncated(painter, branch, Type::MonoCaption.font(), theme.foreground, rect.right() - Space::MD - x);
        painter.galley(pos2(x, rect.center().y - name.size().y / 2.0), name, theme.foreground);
        if response.has_focus() {
            painter.rect_stroke(rect, height / 2.0, Stroke::new(2.0, theme.focus_ring), egui::StrokeKind::Outside);
        }
    }
    response
}

pub(super) fn last_commit(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, state: &mut ViewState) {
    let Some(commit) = snapshot.last_commit() else { return };
    let copied = state.copied_at.is_some_and(|t| t.elapsed() < COPIED_FOR);
    if state.copied_at.is_some() && !copied {
        state.copied_at = None;
    }
    let (text, color) = if copied { ("Copied!".to_string(), theme.accent) } else { (commit, theme.text_secondary) };
    // The mono family has no icon fallback: the glyph is its own label.
    let response = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = Space::XS;
            ui.label(icon_text(Icon::GitCommit, IconSize::INLINE, theme.text_tertiary));
            ui.add(egui::Label::new(Type::MonoCaption.rich(text).color(color)).truncate().sense(Sense::click()))
        })
        .inner
        .on_hover_text("Click to copy commit hash");
    if response.clicked() {
        if let Some(c) = snapshot.log.first() {
            ui.ctx().copy_text(c.short.clone());
            state.copied_at = Some(Instant::now());
        }
    }
    if copied {
        ui.ctx().request_repaint_after(Duration::from_millis(300));
    }
}

pub(super) fn remotes(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, out: &mut Vec<Intent>) {
    for remote in &snapshot.remotes {
        let web = remote.web_url();
        let label = remote_label(&remote.name, &remote.host(), web.is_some());
        let color = if web.is_some() { theme.accent } else { theme.text_secondary };
        let response = ui
            .add(egui::Label::new(Type::Caption.rich(label).color(color)).truncate().sense(Sense::click()))
            .on_hover_text(&remote.url);
        if let (true, Some(url)) = (response.clicked(), web) {
            out.push(Intent::OpenUrl(url));
        }
        let owner = egui::Id::unique(("git.remote_menu", &remote.name));
        if response.secondary_clicked() {
            let mut menu = ActionMenu::new();
            menu.action("Copy URL", Pick::Intent(Intent::Copy(remote.url.clone())));
            menu.show(ui.ctx(), owner);
        }
        if let Some(pick) = ActionMenu::<Pick>::take(ui.ctx(), owner) {
            apply_pick(pick, None, out);
        }
    }
}

pub(super) fn commit_box(
    ui: &mut Ui,
    theme: &Theme,
    snapshot: &Snapshot,
    state: &mut ViewState,
    out: &mut Vec<Intent>,
) {
    let staged = snapshot.status.staged_count();
    let has_commits = !snapshot.log.is_empty();
    if !has_commits {
        state.amend = false;
    }
    let hint = if state.amend { "Message for the amended commit" } else { "Commit message" };
    let edit = ui.add(
        egui::TextEdit::multiline(&mut state.message)
            .hint_text(Type::Body.rich(hint).color(theme.text_tertiary))
            .font(Type::Body.font())
            .margin(Space::margin_xy(Space::MD, Space::SM))
            .desired_rows(2)
            .desired_width(f32::INFINITY),
    );
    boo_plugin::style::focus_ring(ui, &edit);
    if state.focus_commit {
        edit.request_focus();
        state.focus_commit = false;
    }
    let submit = edit.has_focus() && ui.input(|i| i.modifiers.command && i.key_pressed(Key::Enter));
    let action = commit_action(snapshot, &state.message, state.amend);
    let tip = commit_tip(staged, state.amend, !state.message.trim().is_empty(), has_commits);
    ui.add_space(Space::SM);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::XS;
        let width = ui.available_width() - Size::CONTROL - Space::XS;
        let commit = Button::primary(commit_label(staged, state.amend))
            .icon(Icon::Check)
            .shortcut(shortcut_hint())
            .min_width(width)
            .enabled(action.is_some())
            .tooltip(tip);
        let clicked = ui.add(commit).clicked();
        let amend_tip = match (has_commits, state.amend) {
            (false, _) => "No commit to amend yet",
            (true, true) => "Amending the last commit; click to make a new one",
            (true, false) => "Amend the last commit",
        };
        let amend = Button::icon_only(Icon::Pencil)
            .square(Size::CONTROL, IconSize::STANDARD)
            .selected(state.amend)
            .enabled(has_commits)
            .tooltip(amend_tip);
        if ui.add(amend).clicked() {
            state.amend = !state.amend;
        }
        if let (true, Some(action)) = (clicked || submit, action) {
            out.push(Intent::Run(action));
        }
    });
    if staged == 0 && !state.amend && snapshot.status.files.iter().any(|f| !f.is_staged()) {
        ui.add_space(Space::XXS);
        ui.label(Type::Caption.rich("Nothing staged yet").color(theme.text_tertiary));
    }
}

/// A calm, centred note for a clean working tree, in place: sections may
/// follow it.
pub(super) fn clean_state(ui: &mut Ui, theme: &Theme) {
    boo_plugin::ui::EmptyState::new(Icon::CircleCheck, "Working tree clean")
        .body("No changes to commit.")
        .inline()
        .show(ui, theme);
}

/// A remote as one caption line: `origin · github.com`, with a link mark
/// when a click opens it in the browser.
pub(super) fn remote_label(name: &str, host: &str, web: bool) -> String {
    let icon = if web { Icon::Globe } else { Icon::Cloud };
    let mut label = format!("{icon} {name} \u{b7} {host}");
    if web {
        label.push_str(&format!(" {}", Icon::ExternalLink));
    }
    label
}

pub(super) fn changes(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, state: &mut ViewState, out: &mut Vec<Intent>) {
    let status = &snapshot.status;
    if status.files.is_empty() {
        clean_state(ui, theme);
        return;
    }
    for section in [Section::Staged, Section::Unstaged, Section::Untracked] {
        let files: Vec<&FileChange> = status.in_section(section).collect();
        if files.is_empty() {
            continue;
        }
        let bulk: (Icon, &str) = match section {
            Section::Staged => (Icon::Minus, "Unstage all"),
            Section::Unstaged => (Icon::Plus, "Stage all modified files"),
            Section::Untracked => (Icon::Plus, "Stage all untracked files"),
        };
        let open = match section {
            Section::Staged => &mut state.staged,
            Section::Unstaged => &mut state.unstaged,
            Section::Untracked => &mut state.untracked,
        };
        let key = format!("{section:?}");
        if section_header(ui, theme, &key, section_title(section), Some(files.len()), open, &[bulk], true).is_some() {
            out.push(Intent::Run(match section {
                Section::Staged => Action::git("Unstage all", &["restore", "--staged", "--", "."]),
                Section::Unstaged => Action::git("Stage all", &["add", "-u"]),
                Section::Untracked => {
                    let mut args = vec!["add", "--"];
                    args.extend(files.iter().map(|f| f.path.as_str()));
                    Action::git("Stage untracked", &args)
                }
            }));
        }
        if !*open {
            continue;
        }
        for file in files {
            file_row(ui, theme, file, section, state, out);
        }
        ui.add_space(Space::XS);
    }
}

pub(super) fn discard_confirm(file: &FileChange) -> Confirm {
    Confirm {
        title: format!("Discard changes to {}?", file.path),
        detail: "This cannot be undone.".into(),
        button: "Discard".into(),
        action: Action::git("Discard", &["checkout", "--", &file.path]),
    }
}

/// A file: its icon, name and dim parent path, a status badge, and its
/// actions on hover.
pub(super) fn file_row(
    ui: &mut Ui,
    theme: &Theme,
    file: &FileChange,
    section: Section,
    state: &mut ViewState,
    out: &mut Vec<Intent>,
) {
    let stage = |f: &FileChange| Action::git("Stage", &["add", "--", &f.path]);
    let unstage = |f: &FileChange| Action::git("Unstage", &["restore", "--staged", "--", &f.path]);
    let deleted = file.status() == 'D';
    let (letter, tone) = badge(file);
    let letter = letter.to_string();
    let actions = row_actions(section, deleted);
    let marks: Vec<(Icon, &str)> = actions.iter().map(|a| (a.icon(), a.tip())).collect();
    let extras = RowExtras {
        secondary: file.dir(),
        badge: Some((&letter, tone_color(theme, tone))),
        strike: deleted,
        actions: &marks,
        ..Default::default()
    };
    // Depth 1 puts the icon under the section title.
    let row =
        tree_row_with(ui, theme, 1, file_icon(file.name()), theme.text_secondary, file.name(), "", false, &extras);
    let action_clicked = row.action.is_some();
    if let Some(i) = row.action {
        match actions[i] {
            RowAction::OpenFile => out.push(Intent::OpenFile(file.path.clone())),
            RowAction::Discard => state.confirm = Some(discard_confirm(file)),
            RowAction::Diff => out.push(Intent::ShowDiff(file.clone(), section)),
            RowAction::Stage => out.push(Intent::Run(stage(file))),
            RowAction::Unstage => out.push(Intent::Run(unstage(file))),
        }
    }

    let tip = match &file.orig_path {
        Some(orig) => format!("{orig} \u{2192} {}", file.path),
        None => file.path.clone(),
    };
    let response = row.response.on_hover_text(tip);
    if response.clicked() && !action_clicked {
        out.push(Intent::ShowDiff(file.clone(), section));
    }
    let owner = egui::Id::unique(("git.file_menu", &file.path, format!("{section:?}")));
    if response.secondary_clicked() {
        let mut menu = ActionMenu::new();
        match section {
            Section::Staged => {
                menu.action("Unstage", Pick::Intent(Intent::Run(unstage(file))));
            }
            Section::Unstaged | Section::Untracked => {
                menu.action("Stage", Pick::Intent(Intent::Run(stage(file))));
            }
        }
        menu.separator();
        let diff = if section == Section::Staged { "Show Diff (staged)" } else { "Show Diff" };
        menu.action(diff, Pick::Intent(Intent::ShowDiff(file.clone(), section)));
        menu.action("Open File", Pick::Intent(Intent::OpenFile(file.path.clone())));
        menu.action("Copy Path", Pick::Intent(Intent::Copy(file.path.clone())));
        menu.action("Reveal in File Manager", Pick::Intent(Intent::Reveal(file.path.clone())));
        if section == Section::Untracked {
            menu.separator();
            menu.action("Add to .gitignore", Pick::Intent(Intent::Run(Action::Ignore { entry: file.path.clone() })));
        }
        if section == Section::Unstaged {
            menu.separator();
            menu.add(MenuItem::new("", "Discard Changes").destructive(), Pick::Confirm(discard_confirm(file)));
        }
        menu.show(ui.ctx(), owner);
    }
    if let Some(pick) = ActionMenu::<Pick>::take(ui.ctx(), owner) {
        apply_pick(pick, Some(&mut *state), out);
    }
}

pub(super) fn branches(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, state: &mut ViewState, out: &mut Vec<Intent>) {
    section_header(ui, theme, "branches", "Branches", Some(snapshot.branches.len()), &mut state.branches, &[], false);
    if !state.branches {
        return;
    }
    for branch in &snapshot.branches {
        let (icon, icon_color) =
            if branch.current { (Icon::Check, theme.accent) } else { (Icon::GitBranch, theme.text_tertiary) };
        // Depth 1 puts the icon under the section title, like the other rows.
        let extras = RowExtras { strong: branch.current, ..Default::default() };
        let response =
            tree_row_with(ui, theme, 1, icon, icon_color, &branch.name, &branch.track, false, &extras).response;
        let tip = match &branch.upstream {
            Some(up) => format!("{} \u{2192} {up}", branch.name),
            None => format!("{} (no upstream)", branch.name),
        };
        let response = response.on_hover_text(if branch.current { tip } else { format!("{tip}\nClick to switch") });
        let switch = Action::git(&format!("Switch to {}", branch.name), &["switch", &branch.name]);
        if response.clicked() && !branch.current {
            out.push(Intent::Run(switch.clone()));
        }
        let owner = egui::Id::unique(("git.branch_menu", &branch.name));
        if response.secondary_clicked() {
            let mut menu = ActionMenu::new();
            menu.add(MenuItem::new("", "Switch").enabled(!branch.current), Pick::Intent(Intent::Run(switch.clone())));
            menu.action("Copy Name", Pick::Intent(Intent::Copy(branch.name.clone())));
            if !branch.current {
                menu.separator();
                menu.add(
                    MenuItem::new("", "Delete\u{2026}").destructive(),
                    Pick::Confirm(Confirm {
                        title: format!("Delete branch {}?", branch.name),
                        detail: "git branch -d refuses unmerged branches.".into(),
                        button: "Delete".into(),
                        action: Action::git("Delete branch", &["branch", "-d", "--", &branch.name]),
                    }),
                );
            }
            menu.show(ui.ctx(), owner);
        }
        if let Some(pick) = ActionMenu::<Pick>::take(ui.ctx(), owner) {
            apply_pick(pick, Some(&mut *state), out);
        }
    }
    ui.add_space(Space::XS);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::XS;
        let edit = ui.add(
            egui::TextEdit::singleline(&mut state.new_branch)
                .hint_text(Type::Body.rich("New branch").color(theme.text_tertiary))
                .font(Type::Body.font())
                .margin(Space::margin_xy(Space::SM, Space::XS))
                .desired_width(ui.available_width() - CREATE_BUTTON_WIDTH - Space::XS),
        );
        boo_plugin::style::focus_ring(ui, &edit);
        let name = state.new_branch.trim().to_string();
        let valid = model::valid_branch_name(&name);
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let create = Button::secondary("Create")
            .size(ButtonSize::Sm)
            .min_width(CREATE_BUTTON_WIDTH)
            .enabled(valid)
            .tooltip("git switch -c");
        let clicked = ui.add(create).clicked();
        if valid && (clicked || enter) {
            out.push(Intent::Run(Action::git("Create branch", &["switch", "-c", &name])));
            state.new_branch.clear();
        }
    });
    ui.add_space(Space::SM);
}

pub(super) fn stashes(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, state: &mut ViewState, out: &mut Vec<Intent>) {
    let dirty = !snapshot.status.files.is_empty();
    let bulk: &[(Icon, &str)] =
        if dirty { &[(Icon::Archive, "Stash all changes (git stash push --include-untracked)")] } else { &[] };
    if section_header(ui, theme, "stashes", "Stashes", Some(snapshot.stashes.len()), &mut state.stashes, bulk, false)
        .is_some()
    {
        out.push(Intent::Run(Action::git("Stash", &["stash", "push", "--include-untracked"])));
    }
    if !state.stashes {
        return;
    }
    if snapshot.stashes.is_empty() {
        empty_line(ui, theme, "No stashes");
    }
    for stash in &snapshot.stashes {
        let actions = [(Icon::ArrowUpRight, "Pop (git stash pop)"), (Icon::Trash, "Drop\u{2026}")];
        let extras = RowExtras { actions: &actions, ..Default::default() };
        let row = tree_row_with(
            ui,
            theme,
            1,
            Icon::Archive,
            theme.text_tertiary,
            &stash.message,
            &stash.reference,
            false,
            &extras,
        );
        let hit = row.action;
        let response = row.response.on_hover_text(&stash.reference);
        let pop = Action::git("Pop stash", &["stash", "pop", &stash.reference]);
        let apply = Action::git("Apply stash", &["stash", "apply", &stash.reference]);
        let drop = Confirm {
            title: format!("Drop {}?", stash.reference),
            detail: stash.message.clone(),
            button: "Drop".into(),
            action: Action::git("Drop stash", &["stash", "drop", &stash.reference]),
        };
        match hit {
            Some(0) => out.push(Intent::Run(pop.clone())),
            Some(_) => state.confirm = Some(drop.clone()),
            None => {}
        }
        let owner = egui::Id::unique(("git.stash_menu", &stash.reference));
        if response.secondary_clicked() {
            let mut menu = ActionMenu::new();
            menu.action("Apply", Pick::Intent(Intent::Run(apply)));
            menu.action("Pop", Pick::Intent(Intent::Run(pop)));
            menu.separator();
            menu.add(MenuItem::new("", "Drop\u{2026}").destructive(), Pick::Confirm(drop));
            menu.show(ui.ctx(), owner);
        }
        if let Some(pick) = ActionMenu::<Pick>::take(ui.ctx(), owner) {
            apply_pick(pick, Some(&mut *state), out);
        }
    }
    ui.add_space(Space::SM);
}

pub(super) fn log(ui: &mut Ui, theme: &Theme, snapshot: &Snapshot, state: &mut ViewState, out: &mut Vec<Intent>) {
    section_header(ui, theme, "log", "Recent commits", None, &mut state.log, &[], false);
    if !state.log {
        return;
    }
    if snapshot.log.is_empty() {
        empty_line(ui, theme, "No commits yet");
    }
    for commit in &snapshot.log {
        let extras = RowExtras { prefix: &commit.short, ..Default::default() };
        let response = tree_row_with(
            ui,
            theme,
            1,
            Icon::GitCommit,
            theme.text_tertiary,
            &commit.subject,
            &commit.when,
            false,
            &extras,
        )
        .response;
        let response = response.on_hover_text(format!(
            "{}\n{} \u{2014} {}\nClick for git show",
            commit.subject, commit.author, commit.when
        ));
        if response.clicked() {
            out.push(Intent::ShowCommit(commit.hash.clone()));
        }
        let owner = egui::Id::unique(("git.commit_menu", &commit.hash));
        if response.secondary_clicked() {
            let mut menu = ActionMenu::new();
            menu.action("Show Commit", Pick::Intent(Intent::ShowCommit(commit.hash.clone())));
            menu.action("Copy Hash", Pick::Intent(Intent::Copy(commit.hash.clone())));
            menu.action("Copy Subject", Pick::Intent(Intent::Copy(commit.subject.clone())));
            menu.show(ui.ctx(), owner);
        }
        if let Some(pick) = ActionMenu::<Pick>::take(ui.ctx(), owner) {
            apply_pick(pick, None, out);
        }
    }
}

/// A dim line under a section with nothing in it.
pub(super) fn empty_line(ui: &mut Ui, theme: &Theme, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), Size::TREE_ROW), Sense::hover());
    ui.painter().text(
        pos2(row_indent(rect), rect.center().y),
        Align2::LEFT_CENTER,
        text,
        UserFont::sidebar(ui.ctx()),
        theme.text_tertiary,
    );
}
