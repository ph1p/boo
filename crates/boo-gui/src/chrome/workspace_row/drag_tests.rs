//! A tab dragged over the strip, frame by frame. `#[ignore]`d like the
//! pictures of the strip: it starts a core of its own.
//!
//! ```sh
//! cargo test -p boo-gui drag_tests -- --ignored
//! ```

use std::cell::RefCell;

use egui_kittest::Harness;

use super::*;
use crate::chrome::tab_bar::Face;
use crate::chrome::tab_ops::TabOp;
use crate::chrome::{snapshot, tab_drag};
use crate::core::{GuiCore, Options};

const SIZE: egui::Vec2 = vec2(640.0, 420.0);
/// Where the dragged tab's own strip shows it.
const TAB: Rect = Rect { min: pos2(40.0, 380.0), max: pos2(140.0, 404.0) };

/// The strip and one draggable tab; a switch shows that workspace.
struct Scene {
    row: Row,
    model: crate::chrome::model::Model,
    tokens: Tokens,
    core: GuiCore,
    actions: Vec<ChromeAction>,
}

impl Scene {
    /// Eight workspaces, the third and fourth in a group. The tab is in the first.
    fn new() -> RefCell<Scene> {
        let home = std::env::temp_dir().join(format!("boo-strip-drag-{}", Id::new()));
        std::fs::create_dir_all(&home).expect("home");
        let mut options = Options::new(boo_app::BooPaths::new(&home));
        options.socket = Some(home.join("boo.sock"));
        let core = GuiCore::start(options).expect("core");
        let mut model = snapshot::model();
        let names = ["boo", "api", "web", "design", "infra", "release", "notes", "docs"];
        model.workspaces =
            names.iter().map(|name| WorkspaceInfo { tabs: vec![Id::new()], ..super::tests::ws(name, None) }).collect();
        let (_, pane) = model.ws.panes().iter().next().expect("a pane");
        model.workspaces[0].tabs = vec![pane.tabs()[0].id];
        model.active = Some(0);
        let members = model.workspaces[2..4].iter().map(|ws| ws.id.to_string()).collect();
        let group = WorkspaceGroup::new("frontend", members);
        core.write_settings(|s| s.set_workspace_groups(&[group]));
        let (_, tokens) = snapshot::theme("Boo Dark");
        RefCell::new(Scene { row: Row::default(), model, tokens, core, actions: Vec::new() })
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let Scene { row, model, tokens, core, actions } = self;
        let cx = Cx { model, tokens, core, discard: None };
        let (pane, tab) = {
            let pane = model.ws.panes().values().next().expect("a pane");
            (pane.id, pane.tabs()[0].id)
        };
        let mut frame = Vec::new();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(SIZE.x, 40.0));
        row.show(ui, rect, 80.0..SIZE.x - 8.0, &cx, &mut Vec::new(), &mut frame);
        let response = ui.interact(TAB, egui::Id::unique("test tab"), Sense::click_and_drag());
        let icon = Icon::SquareTerminal;
        let face = Face { label: "zsh".into(), icon, favicon: None, state: None, badge: None, accent: None };
        tab_drag::track(&response, pane, 0, tab, face);
        frame.extend(tab_drag::finish(ui, &cx));
        for action in &frame {
            if let ChromeAction::Switch(index) = action {
                self.model.active = Some(*index);
            }
        }
        actions.extend(frame);
    }

    fn switches(&self) -> Vec<usize> {
        self.actions.iter().filter_map(|a| if let ChromeAction::Switch(i) = a { Some(*i) } else { None }).collect()
    }

    fn moves(&self) -> Vec<usize> {
        let to = |a: &ChromeAction| match a {
            ChromeAction::Tab(TabOp::MoveToWorkspace { workspace, .. }) => Some(*workspace),
            _ => None,
        };
        self.actions.iter().filter_map(to).collect()
    }
}

fn harness(scene: &RefCell<Scene>) -> Harness<'_> {
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .with_step_dt(1.0 / 20.0)
        .allow_missing_glyphs()
        .build_ui(|ui| scene.borrow_mut().draw(ui));
    harness.run_steps(20);
    button(&mut harness, TAB.center(), true);
    harness
}

fn button(harness: &mut Harness, pos: egui::Pos2, pressed: bool) {
    move_to(harness, pos);
    let button = egui::PointerButton::Primary;
    harness.event(egui::Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
    harness.run_steps(2);
}

fn move_to(harness: &mut Harness, pos: egui::Pos2) {
    harness.event(egui::Event::PointerMoved(pos));
    harness.run_steps(2);
}

fn pill(scene: &RefCell<Scene>, index: usize) -> egui::Pos2 {
    scene.borrow().row.pills.iter().find(|p| p.index == index).expect("a pill").rect.center()
}

/// The steps that outlast [`crate::chrome::drag::HOVER_SWITCH_SECS`].
const REST: usize = 16;

#[test]
#[ignore = "starts a core; run with --ignored"]
fn a_tab_dropped_on_a_pill_moves_there() {
    let scene = Scene::new();
    let mut harness = harness(&scene);
    let at = pill(&scene, 1);
    move_to(&mut harness, at);
    button(&mut harness, at, false);
    assert_eq!(scene.borrow().moves(), [1]);
    assert!(scene.borrow().switches().is_empty());
}

#[test]
#[ignore = "starts a core; run with --ignored"]
fn a_tab_resting_on_a_pill_shows_its_workspace_once() {
    let scene = Scene::new();
    let mut harness = harness(&scene);
    let at = pill(&scene, 1);
    move_to(&mut harness, at);
    harness.run_steps(4 * REST);
    assert_eq!(scene.borrow().switches(), [1], "whatever the strip puts under the pointer");
    assert!(scene.borrow().moves().is_empty());
    // Still dragging: it goes on to the panes, or drops right there.
    button(&mut harness, at, false);
    assert_eq!(scene.borrow().moves(), [1]);
}

#[test]
#[ignore = "starts a core; run with --ignored"]
fn a_tab_resting_on_a_head_reaches_the_group() {
    let scene = Scene::new();
    let mut harness = harness(&scene);
    let head = scene.borrow().row.heads[0].1;
    move_to(&mut harness, head.center());
    harness.run_steps(REST + 8);
    let area = scene.borrow().row.group_pop.as_ref().and_then(|pop| pop.sprung).expect("the group sprang open").area;
    // The second row: the last member.
    let row = pos2(head.center().x, area.bottom() - Space::SM - HEIGHT / 2.0);
    move_to(&mut harness, row);
    assert!(scene.borrow().switches().is_empty());
    harness.run_steps(REST);
    assert_eq!(scene.borrow().switches(), [3]);
    harness.run_steps(REST);
    assert!(scene.borrow().row.group_pop.is_none(), "it closed behind the switch");
    // Away from the strip nothing opens or switches again.
    move_to(&mut harness, pos2(300.0, 300.0));
    harness.run_steps(REST);
    assert_eq!(scene.borrow().switches(), [3]);
}

#[test]
#[ignore = "starts a core; run with --ignored"]
fn a_tab_resting_on_more_reaches_the_hidden_ones() {
    let scene = Scene::new();
    let mut harness = harness(&scene);
    // "N more" ends the strip, right of the last pill or head.
    let last = {
        let scene = scene.borrow();
        let pills = scene.row.pills.iter().map(|p| p.rect.right());
        pills.chain(scene.row.heads.iter().map(|(_, r)| r.right())).fold(0.0, f32::max)
    };
    move_to(&mut harness, pos2(last + 3.0 * Space::LG, 20.0));
    harness.run_steps(REST + 8);
    let area = scene.borrow().row.popover.as_ref().and_then(|pop| pop.sprung).expect("it sprang open").area;
    // Between the filter field and the first section: covered, not a target.
    move_to(&mut harness, pos2(area.center().x, area.top() + Space::MD));
    harness.run_steps(REST);
    assert!(scene.borrow().switches().is_empty());
    let row = pos2(area.center().x, area.top() + HEIGHT + 2.0 * Space::SM + POP_SECTION + HEIGHT / 2.0);
    move_to(&mut harness, row);
    button(&mut harness, row, false);
    assert_eq!(scene.borrow().moves().len(), 1, "{:?}", scene.borrow().actions);
    harness.run_steps(4);
    assert!(scene.borrow().row.popover.is_none(), "it closed with the drop");
}
