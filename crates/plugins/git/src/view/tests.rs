use super::*;
use crate::model::{Commit, Status};

fn file(path: &str, x: char, y: char) -> FileChange {
    FileChange::new(path, x, y)
}

fn snapshot(staged: bool, commits: usize) -> Snapshot {
    let mut files = vec![file("src/a.rs", ' ', 'M')];
    if staged {
        files.push(file("b.txt", 'A', ' '));
    }
    let log = (0..commits)
        .map(|i| Commit {
            hash: format!("h{i}"),
            short: format!("s{i}"),
            subject: "x".into(),
            author: "a".into(),
            when: "now".into(),
        })
        .collect();
    Snapshot { status: Status { files, ..Default::default() }, log, ..Default::default() }
}

#[test]
fn commits_need_a_message_and_staged_files() {
    assert_eq!(commit_action(&snapshot(true, 1), "  ", false), None);
    assert_eq!(commit_action(&snapshot(false, 1), "msg", false), None);
    assert_eq!(
        commit_action(&snapshot(true, 1), " msg ", false),
        Some(Action::git("Commit", &["commit", "-m", "msg"]))
    );
}

#[test]
fn amends_need_a_commit_but_no_staged_files() {
    assert_eq!(commit_action(&snapshot(false, 0), "msg", true), None);
    let amend = commit_action(&snapshot(false, 1), "msg", true).expect("amend");
    assert_eq!(amend, Action::git("Amend", &["commit", "--amend", "-m", "msg"]));
    assert!(amend.is_commit(), "a successful amend clears the message too");
}

#[test]
fn commit_labels_and_tips() {
    assert_eq!(commit_label(0, false), "Commit");
    assert_eq!(commit_label(1, false), "Commit 1 file");
    assert_eq!(commit_label(3, false), "Commit 3 files");
    assert_eq!(commit_label(3, true), "Amend");
    assert_eq!(commit_tip(0, false, true, true), "Stage changes first");
    assert_eq!(commit_tip(2, false, false, true), "Write a commit message first");
    assert_eq!(commit_tip(0, true, true, false), "No commit to amend yet");
    assert!(commit_tip(2, false, true, true).starts_with("Commit the staged changes"));
    assert!(commit_tip(0, true, true, true).starts_with("Amend the last commit"));
}

#[test]
fn sync_pills_read_the_upstream() {
    let shown = |s: &Status| sync_parts(s).into_iter().map(|p| (p.icon, p.text, p.tone)).collect::<Vec<_>>();
    let mut status = Status::default();
    assert_eq!(shown(&status), vec![(Icon::Cloud, "Not published".into(), SyncTone::Attention)]);
    status.upstream = Some("origin/main".into());
    assert_eq!(shown(&status), vec![(Icon::Check, "Synced".into(), SyncTone::Quiet)]);
    assert_eq!(sync_parts(&status)[0].tip, "Up to date with origin/main");
    status.ahead = 2;
    assert_eq!(shown(&status), vec![(Icon::ArrowUp, "2".into(), SyncTone::Ahead)]);
    status.behind = 1;
    assert_eq!(
        shown(&status),
        vec![(Icon::ArrowUp, "2".into(), SyncTone::Ahead), (Icon::ArrowDown, "1".into(), SyncTone::Behind)]
    );
    assert_eq!(sync_parts(&status)[1].tip, "1 commit to pull from origin/main");
    status.detached = true;
    assert_eq!(shown(&status), vec![(Icon::CircleDot, "Detached".into(), SyncTone::Attention)]);
    let theme = Theme::default();
    assert_eq!(sync_color(&theme, SyncTone::Ahead), theme.accent);
    assert_eq!(sync_color(&theme, SyncTone::Quiet), theme.text_tertiary);
}

#[test]
fn remotes_and_sections_read_short() {
    assert_eq!(
        remote_label("origin", "github.com", true),
        format!("{} origin \u{b7} github.com {}", Icon::Globe, Icon::ExternalLink)
    );
    assert_eq!(remote_label("nas", "nas:/git/x", false), format!("{} nas \u{b7} nas:/git/x", Icon::Cloud));
    assert_eq!(section_title(Section::Staged), "Staged");
    assert_eq!(section_title(Section::Unstaged), "Changes");
    assert_eq!(section_title(Section::Untracked), "Untracked");
}

#[test]
fn badges_follow_the_status() {
    assert_eq!(badge(&file("a", 'M', ' ')), ('M', Tone::Modified));
    assert_eq!(badge(&file("a", ' ', 'M')), ('M', Tone::Modified));
    assert_eq!(badge(&file("a", 'A', ' ')), ('A', Tone::Added));
    assert_eq!(badge(&file("a", ' ', 'D')), ('D', Tone::Deleted));
    assert_eq!(badge(&file("a", 'R', ' ')), ('R', Tone::Renamed));
    assert_eq!(badge(&file("a", '?', '?')), ('U', Tone::Untracked));
    let conflict = FileChange { conflict: true, ..file("a", 'U', 'U') };
    assert_eq!(badge(&conflict), ('!', Tone::Conflict));
    let theme = Theme::default();
    assert_eq!(tone_color(&theme, Tone::Added), theme.success);
    assert_eq!(tone_color(&theme, Tone::Deleted), theme.error);
    assert_eq!(tone_color(&theme, Tone::Modified), theme.warning);
}

#[test]
fn row_actions_per_section() {
    use RowAction::*;
    assert_eq!(row_actions(Section::Staged, false), vec![OpenFile, Diff, Unstage]);
    assert_eq!(row_actions(Section::Unstaged, false), vec![OpenFile, Discard, Diff, Stage]);
    assert_eq!(row_actions(Section::Unstaged, true), vec![Discard, Diff, Stage]);
    assert_eq!(row_actions(Section::Untracked, false), vec![OpenFile, Stage]);
}

#[test]
fn action_rects_run_right_to_left() {
    let rects = action_rects(100.0, 13.0, 3);
    assert_eq!(rects.len(), 3);
    assert_eq!(rects[2].right(), 100.0);
    assert!(rects[0].right() < rects[1].left() && rects[1].right() < rects[2].left());
    assert!(rects.iter().all(|r| r.width() == ACTION_SIDE && r.center().y == 13.0));
    assert!(action_rects(100.0, 13.0, 0).is_empty());
}

#[test]
fn file_icons_by_kind() {
    assert_eq!(file_icon("main.rs"), Icon::FileCode);
    assert_eq!(file_icon("README.md"), Icon::FileText);
    assert_eq!(file_icon("logo.png"), Icon::FileImage);
    assert_eq!(file_icon("LICENSE"), Icon::File);
}

#[test]
fn draws_without_panicking() {
    let ctx = egui::Context::default();
    let theme = Theme::default();
    let mut snap = snapshot(true, 2);
    snap.status.upstream = Some("origin/main".into());
    snap.status.ahead = 3;
    snap.status.behind = 1;
    snap.remotes.push(model::Remote { name: "origin".into(), url: "git@github.com:a/b.git".into() });
    snap.status.files.push(file("new.txt", '?', '?'));
    snap.status.files.push(FileChange { conflict: true, ..file("c.rs", 'U', 'U') });
    let mut state = ViewState { branches: true, stashes: true, log: true, ..Default::default() };
    let mut out = Vec::new();
    for _ in 0..2 {
        ctx.run_ui(Default::default(), |ui| {
            draw(ui, &theme, &snap, &mut state, Some("Fetch"), Some("boom"), &mut out);
        })
        .textures_delta
        .clear();
    }
    let clean = Snapshot::default();
    ctx.run_ui(Default::default(), |ui| {
        draw(ui, &theme, &clean, &mut state, None, None, &mut out);
    })
    .textures_delta
    .clear();
    assert!(out.is_empty());
}

#[test]
fn a_part_shows_open_in_its_island_and_keeps_the_panel_folded() {
    assert!(Part::ALL.iter().all(|part| Part::from_id(part.id()) == Some(*part)));
    assert_eq!(Part::from_id("nope"), None);
    let ctx = egui::Context::default();
    let theme = Theme::default();
    let snap = snapshot(true, 2);
    let mut state = ViewState::default();
    let mut out = Vec::new();
    for part in Part::ALL {
        ctx.run_ui(Default::default(), |ui| draw_part(ui, &theme, &snap, &mut state, part, &mut out))
            .textures_delta
            .clear();
    }
    assert!(!state.branches && !state.stashes && !state.log, "the panel's folds stay");
    assert!(out.is_empty());
}
