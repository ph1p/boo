//! The Docker sidebar panel: thin egui over a [`Panel`]. Drawing never acts
//! on the app; it returns [`Intent`]s the plugin carries out.

use boo_plugin::egui::{self, pos2, vec2, Color32, Rect, Sense, Ui};
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{paint_icon, Icon, IconSize, Size, Space};
use boo_plugin::{ui, Theme};

use crate::fetch::{Action, ContainerOp, Snapshot};
use crate::model::{self, ComposeAction, ComposeProject, Container, ContainerState};

/// What a click in the panel asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    Refresh,
    Run(Action),
    /// A new tab running `command`, in `cwd` when given.
    Tab {
        cwd: Option<String>,
        command: String,
    },
    Copy(String),
    OpenUrl(String),
}

/// A destructive action waiting for a yes.
#[derive(Clone, Debug, PartialEq)]
pub struct Confirm {
    pub title: String,
    pub detail: String,
    pub button: String,
    pub action: Action,
}

impl Confirm {
    fn remove(kind: &str, name: &str, what: &str, action: Action) -> Self {
        Self {
            title: format!("Remove {kind} \u{201C}{name}\u{201D}?"),
            detail: format!("This will permanently delete {what}."),
            button: "Remove".into(),
            action,
        }
    }
}

/// Panel state that lives across frames.
pub struct ViewState {
    pub containers: bool,
    pub images: bool,
    pub networks: bool,
    pub volumes: bool,
    /// Asked by a click; the plugin hands it to the host dialog.
    pub confirm: Option<Confirm>,
}

impl Default for ViewState {
    fn default() -> Self {
        Self { containers: true, images: false, networks: false, volumes: false, confirm: None }
    }
}

/// What the plugin hands the view each frame.
pub struct Panel<'a> {
    pub snapshot: &'a Snapshot,
    pub projects: &'a [ComposeProject],
    pub loose: &'a [Container],
    /// Ids of compose projects with an action queued or running.
    pub busy_projects: &'a [String],
    pub error: Option<&'a str>,
    pub has_cli: bool,
    /// Unix seconds, for container ages.
    pub now: i64,
}

fn state_color(theme: &Theme, state: ContainerState) -> Color32 {
    match state {
        ContainerState::Running => theme.green,
        ContainerState::Paused | ContainerState::Restarting => theme.yellow,
        ContainerState::Dead => theme.red,
        _ => theme.muted,
    }
}

/// An icon button painted over a row; it takes clicks before the row.
fn overlay_button(ui: &Ui, theme: &Theme, rect: Rect, id: egui::Id, icon: Icon, tip: &str) -> bool {
    let response = ui.interact(rect, id, Sense::click()).on_hover_text(tip);
    let color = if response.hovered() { theme.foreground } else { theme.muted };
    paint_icon(ui.painter(), rect.center(), icon, IconSize::INLINE, color);
    response.clicked()
}

fn next_row_rect(ui: &Ui) -> Rect {
    Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), ui::ROW_HEIGHT))
}

/// Overlay buttons right to left from the row's right edge; returns the
/// index of the clicked one.
fn row_buttons(ui: &Ui, theme: &Theme, row: Rect, key: &str, buttons: &[(Icon, &str)]) -> Option<usize> {
    let mut right = row.right() - Space::XS;
    let mut clicked = None;
    for (i, (icon, tip)) in buttons.iter().enumerate().rev() {
        let rect = Rect::from_center_size(
            pos2(right - Size::CONTROL_SM / 2.0, row.center().y),
            vec2(Size::CONTROL_SM, Size::CONTROL_SM),
        );
        if overlay_button(ui, theme, rect, ui.scope_id().with(("docker-btn", key, i)), *icon, tip) {
            clicked = Some(i);
        }
        right -= Size::CONTROL_SM;
    }
    clicked
}

/// A collapsible section header.
fn header(ui: &mut Ui, theme: &Theme, title: &str, open: &mut bool) {
    let chevron = if *open { Icon::ChevronDown } else { Icon::ChevronRight };
    if ui::row_colored(ui, theme, chevron, theme.muted, title, "", false).clicked() {
        *open = !*open;
    }
}

/// The pinned panel header: title, running-action status and refresh.
pub fn panel_header(ui: &mut Ui, theme: &Theme, status: Option<&str>, out: &mut Vec<Intent>) {
    ui::Header::new("Docker").status(status).show(ui, theme, |bar| {
        if bar.button(Icon::RefreshCw, "Refresh").clicked() {
            out.push(Intent::Refresh);
        }
    });
}

/// Draws the panel. Returns whether the error bar was dismissed.
pub fn draw(ui: &mut Ui, theme: &Theme, panel: &Panel, state: &mut ViewState, out: &mut Vec<Intent>) -> bool {
    let mut dismiss = false;
    if let Some(error) = panel.error {
        dismiss = ui::error_card(ui, theme, error, true);
    }
    ui::rows(ui, |ui| {
        let containers = &panel.snapshot.containers;
        header(ui, theme, &model::containers_title(containers), &mut state.containers);
        if state.containers {
            if containers.is_empty() && panel.projects.is_empty() {
                ui::empty(ui, theme, "No containers");
            }
            for project in panel.projects {
                compose_project(ui, theme, panel, project, state, out);
            }
            let (up, down): (Vec<&Container>, Vec<&Container>) = panel.loose.iter().partition(|c| c.state.is_up());
            for c in &up {
                container_row(ui, theme, panel, c, 0, state, out);
            }
            if !up.is_empty() && !down.is_empty() {
                ui.separator();
            }
            for c in &down {
                container_row(ui, theme, panel, c, 0, state, out);
            }
        }

        let snap = panel.snapshot;
        header(ui, theme, &model::counted("Images", snap.images.len()), &mut state.images);
        if state.images {
            if snap.images.is_empty() {
                ui::empty(ui, theme, "No images");
            }
            for image in &snap.images {
                let action = Action::RemoveImage { id: image.id.clone(), tag: image.repo_tag.clone() };
                let confirm = Confirm::remove("image", &image.repo_tag, "the image", action);
                let copies = [("Copy Image ID", image.id.as_str()), ("Copy Tag", image.repo_tag.as_str())];
                let tip = format!("{}\n{}", image.id, ui::human_bytes(image.size));
                resource_row(
                    ui,
                    theme,
                    ("img", &image.id),
                    &image.repo_tag,
                    &ui::human_bytes(image.size),
                    &tip,
                    confirm,
                    &copies,
                    state,
                    out,
                );
            }
        }
        header(ui, theme, &model::counted("Networks", snap.networks.len()), &mut state.networks);
        if state.networks {
            if snap.networks.is_empty() {
                ui::empty(ui, theme, "No networks");
            }
            for net in &snap.networks {
                let action = Action::RemoveNetwork { id: net.id.clone(), name: net.name.clone() };
                let confirm = Confirm::remove("network", &net.name, "the network", action);
                let copies = [("Copy Network ID", net.id.as_str()), ("Copy Name", net.name.as_str())];
                let tip = format!("{}\n{} \u{00B7} {}", net.id, net.driver, net.scope);
                resource_row(ui, theme, ("net", &net.id), &net.name, &net.driver, &tip, confirm, &copies, state, out);
            }
        }
        header(ui, theme, &model::counted("Volumes", snap.volumes.len()), &mut state.volumes);
        if state.volumes {
            if snap.volumes.is_empty() {
                ui::empty(ui, theme, "No volumes");
            }
            for vol in &snap.volumes {
                let action = Action::RemoveVolume { name: vol.name.clone() };
                let confirm = Confirm::remove("volume", &vol.name, "the volume and all its data", action);
                let copies = [("Copy Name", vol.name.as_str()), ("Copy Mountpoint", vol.mountpoint.as_str())];
                let tip = format!("{}\n{}", vol.driver, vol.mountpoint);
                resource_row(ui, theme, ("vol", &vol.name), &vol.name, &vol.driver, &tip, confirm, &copies, state, out);
            }
        }
    });
    dismiss
}

/// The panel when the daemon cannot be reached.
pub fn disconnected(ui: &mut Ui, theme: &Theme, error: &str, out: &mut Vec<Intent>) {
    let body = format!("{error}\nSet the socket path in Settings > Plugins > Docker.");
    let state = ui::EmptyState::new(Icon::Container, "Docker is not running").error().body(&body);
    if state.action_icon("Retry", Icon::RefreshCw).show(ui, theme).action {
        out.push(Intent::Refresh);
    }
}

fn compose(project: &ComposeProject, action: ComposeAction) -> Intent {
    Intent::Run(Action::Compose { project: Box::new(project.clone()), action })
}

fn down_confirm(project: &ComposeProject) -> Confirm {
    Confirm {
        title: format!("Take down \u{201C}{}\u{201D}?", project.display_name()),
        detail: "Stops and removes the project's containers and networks. Volumes are kept.".into(),
        button: "Down".into(),
        action: Action::Compose { project: Box::new(project.clone()), action: ComposeAction::Down },
    }
}

fn compose_project(
    ui: &mut Ui,
    theme: &Theme,
    panel: &Panel,
    project: &ComposeProject,
    state: &mut ViewState,
    out: &mut Vec<Intent>,
) {
    let id = project.id();
    let busy = panel.busy_projects.contains(&id);
    let total = project.containers.len();
    let running = project.running_count();
    let rect = next_row_rect(ui);
    let hovered = ui.rect_contains_pointer(rect);
    let icon = if project.pinned { Icon::Pin } else { Icon::Layers };
    let color = if running > 0 { theme.green } else { theme.muted };
    let counts = if total == 0 { String::new() } else { format!("{running}/{total}") };
    let detail = if hovered && panel.has_cli && !busy { String::new() } else { counts };
    let response = ui::row_colored(ui, theme, icon, color, &project.display_name(), &detail, false);
    if busy {
        let spin = Rect::from_center_size(
            pos2(rect.right() - Space::XL, rect.center().y),
            vec2(IconSize::INLINE, IconSize::INLINE),
        );
        ui.put(spin, egui::Spinner::new().size(IconSize::INLINE));
    } else if hovered && panel.has_cli {
        let mut buttons = Vec::new();
        if total == 0 || running < total {
            buttons.push((Icon::ArrowUp, "Up", ComposeAction::Up));
        }
        buttons.push((Icon::RefreshCw, "Restart", ComposeAction::Restart));
        buttons.push((Icon::ArrowDown, "Down\u{2026}", ComposeAction::Down));
        let icons: Vec<(Icon, &str)> = buttons.iter().map(|(icon, tip, _)| (*icon, *tip)).collect();
        if let Some(i) = row_buttons(ui, theme, rect, &id, &icons) {
            match buttons[i].2 {
                ComposeAction::Down => state.confirm = Some(down_confirm(project)),
                action => out.push(compose(project, action)),
            }
        }
    }
    let mut tip = project.working_dir.clone().unwrap_or_default();
    if !panel.has_cli {
        tip = format!("{tip}\ndocker CLI not found");
    }
    let response = response.on_hover_text(tip.trim());
    let owner = egui::Id::unique(("docker.compose_menu", &id));
    if response.secondary_clicked() {
        let enabled = panel.has_cli && !busy;
        let mut menu = ActionMenu::new();
        for (label, action) in
            [("Up", ComposeAction::Up), ("Restart", ComposeAction::Restart), ("Stop", ComposeAction::Stop)]
        {
            menu.add(MenuItem::new("", label).enabled(enabled), Pick::Do(compose(project, action)));
        }
        menu.add(MenuItem::new("", "Down\u{2026}").enabled(enabled), Pick::Ask(down_confirm(project)));
        menu.separator();
        let logs =
            Intent::Tab { cwd: project.working_dir.clone(), command: project.shell_command("logs --tail 100 -f") };
        menu.add(MenuItem::new("", "Follow Logs").enabled(enabled), Pick::Do(logs));
        if let Some(dir) = &project.working_dir {
            menu.add(MenuItem::new("", "Copy Project Folder"), Pick::Do(Intent::Copy(dir.clone())));
        }
        if !panel.has_cli {
            menu.add(MenuItem::new("", "docker CLI not found").enabled(false), Pick::Do(Intent::Refresh));
        }
        menu.show(ui.ctx(), owner);
    }
    take_pick(ui, owner, state, out);
    for container in &project.containers {
        container_row(ui, theme, panel, container, 1, state, out);
    }
}

fn op(container: &Container, op: ContainerOp) -> Intent {
    Intent::Run(Action::Container { id: container.id.clone(), name: container.name.clone(), op })
}

fn tab(command: String) -> Intent {
    Intent::Tab { cwd: None, command }
}

fn remove_confirm(container: &Container) -> Confirm {
    let action = Action::Container { id: container.id.clone(), name: container.name.clone(), op: ContainerOp::Remove };
    Confirm::remove("container", &container.name, "the container", action)
}

/// The row's hover buttons for its state, as in Swift.
fn hover_buttons(state: ContainerState) -> &'static [(Icon, &'static str)] {
    match state {
        ContainerState::Running => {
            &[(Icon::ScrollText, "Logs"), (Icon::SquareTerminal, "Shell"), (Icon::Square, "Stop")]
        }
        ContainerState::Paused => &[(Icon::ScrollText, "Logs"), (Icon::Play, "Unpause"), (Icon::Square, "Stop")],
        ContainerState::Exited | ContainerState::Dead | ContainerState::Created => {
            &[(Icon::Play, "Start"), (Icon::X, "Remove")]
        }
        ContainerState::Restarting => &[(Icon::ScrollText, "Logs")],
        ContainerState::Removing | ContainerState::Unknown => &[],
    }
}

fn container_row(
    ui: &mut Ui,
    theme: &Theme,
    panel: &Panel,
    c: &Container,
    depth: usize,
    state: &mut ViewState,
    out: &mut Vec<Intent>,
) {
    let rect = next_row_rect(ui);
    let hovered = ui.rect_contains_pointer(rect);
    let label = match &c.compose_service {
        Some(service) if c.compose_project.is_some() => service.as_str(),
        _ => c.name.as_str(),
    };
    let age = model::relative_age(c.created, panel.now).unwrap_or_default();
    let detail = if hovered { String::new() } else { age };
    let response = ui::tree_row(ui, theme, depth, Icon::Circle, state_color(theme, c.state), label, &detail, false);
    let mut button_clicked = false;
    if hovered {
        let buttons = hover_buttons(c.state);
        if let Some(i) = row_buttons(ui, theme, rect, &c.id, buttons) {
            button_clicked = true;
            match buttons[i].1 {
                "Logs" => out.push(tab(model::logs_command(&c.name))),
                "Shell" => out.push(tab(model::exec_command(&c.name))),
                "Stop" => out.push(op(c, ContainerOp::Stop)),
                "Unpause" => out.push(op(c, ContainerOp::Unpause)),
                "Start" => out.push(op(c, ContainerOp::Start)),
                "Remove" => state.confirm = Some(remove_confirm(c)),
                _ => {}
            }
        }
    }
    let mut tip = format!("{}\n{}\n{}", c.name, c.image_label(), c.status);
    if !c.ports.is_empty() {
        tip = format!("{tip}\n{}", c.ports);
    }
    let response = response.on_hover_text(tip);
    if response.double_clicked() && !button_clicked {
        match c.state {
            ContainerState::Running => out.push(tab(model::exec_command(&c.name))),
            ContainerState::Exited | ContainerState::Created => out.push(op(c, ContainerOp::Start)),
            _ => {}
        }
    }
    let owner = egui::Id::unique(("docker.container_menu", &c.id));
    if response.secondary_clicked() {
        let mut menu = ActionMenu::new();
        let mut item = |label: &str, intent: Intent| {
            menu.action(label, Pick::Do(intent));
        };
        match c.state {
            ContainerState::Running => {
                item("Exec into container", tab(model::exec_command(&c.name)));
                item("View logs", tab(model::logs_command(&c.name)));
                item("Inspect", tab(model::inspect_command(&c.name)));
                if let Some(port) = c.first_public_port() {
                    item(&format!("Open in Browser (:{port})"), Intent::OpenUrl(format!("http://localhost:{port}")));
                }
                menu.separator();
                let mut item = |label: &str, intent: Intent| {
                    menu.action(label, Pick::Do(intent));
                };
                item("Pause", op(c, ContainerOp::Pause));
                item("Stop", op(c, ContainerOp::Stop));
                item("Restart", op(c, ContainerOp::Restart));
            }
            ContainerState::Paused => {
                item("View logs", tab(model::logs_command(&c.name)));
                item("Inspect", tab(model::inspect_command(&c.name)));
                menu.separator();
                let mut item = |label: &str, intent: Intent| {
                    menu.action(label, Pick::Do(intent));
                };
                item("Unpause", op(c, ContainerOp::Unpause));
                item("Stop", op(c, ContainerOp::Stop));
                item("Restart", op(c, ContainerOp::Restart));
            }
            _ => {
                item("Inspect", tab(model::inspect_command(&c.name)));
                menu.separator();
                menu.action("Start", Pick::Do(op(c, ContainerOp::Start)));
                menu.action("Remove\u{2026}", Pick::Ask(remove_confirm(c)));
            }
        }
        menu.separator();
        menu.action("Copy Container ID", Pick::Do(Intent::Copy(c.id.clone())));
        menu.action("Copy Name", Pick::Do(Intent::Copy(c.name.clone())));
        if !c.ports.is_empty() {
            menu.action("Copy Ports", Pick::Do(Intent::Copy(c.ports.clone())));
        }
        menu.show(ui.ctx(), owner);
    }
    take_pick(ui, owner, state, out);
}

/// What a context-menu row chose: an intent to send, or a confirmation to
/// ask for first.
#[derive(Clone)]
enum Pick {
    Do(Intent),
    Ask(Confirm),
}

/// Applies the choice made in `owner`'s native context menu since the
/// last frame.
fn take_pick(ui: &Ui, owner: egui::Id, state: &mut ViewState, out: &mut Vec<Intent>) {
    match ActionMenu::<Pick>::take(ui.ctx(), owner) {
        Some(Pick::Do(intent)) => out.push(intent),
        Some(Pick::Ask(confirm)) => state.confirm = Some(confirm),
        None => {}
    }
}

/// An image, network or volume: a trash button on hover, copy items in the
/// context menu.
#[allow(clippy::too_many_arguments)]
fn resource_row(
    ui: &mut Ui,
    theme: &Theme,
    key: (&str, &str),
    label: &str,
    detail: &str,
    tip: &str,
    confirm: Confirm,
    copies: &[(&str, &str)],
    state: &mut ViewState,
    out: &mut Vec<Intent>,
) {
    let rect = next_row_rect(ui);
    let hovered = ui.rect_contains_pointer(rect);
    let response = ui::row(ui, theme, "", label, if hovered { "" } else { detail }, false);
    if hovered && row_buttons(ui, theme, rect, &format!("{}{}", key.0, key.1), &[(Icon::X, "Remove")]).is_some() {
        state.confirm = Some(confirm.clone());
    }
    let response = response.on_hover_text(tip);
    let owner = egui::Id::unique(("docker.resource_menu", key.0, key.1));
    if response.secondary_clicked() {
        let mut menu = ActionMenu::new();
        for (label, value) in copies {
            menu.action(*label, Pick::Do(Intent::Copy(value.to_string())));
        }
        menu.separator();
        menu.action("Remove\u{2026}", Pick::Ask(confirm.clone()));
        menu.show(ui.ctx(), owner);
    }
    take_pick(ui, owner, state, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_buttons_follow_the_state() {
        let tips = |s| hover_buttons(s).iter().map(|(_, t)| *t).collect::<Vec<_>>();
        assert_eq!(tips(ContainerState::Running), ["Logs", "Shell", "Stop"]);
        assert_eq!(tips(ContainerState::Paused), ["Logs", "Unpause", "Stop"]);
        assert_eq!(tips(ContainerState::Exited), ["Start", "Remove"]);
        assert_eq!(tips(ContainerState::Restarting), ["Logs"]);
        assert!(tips(ContainerState::Removing).is_empty());
    }

    #[test]
    fn confirms_read_like_swift() {
        let c = Container::new("abc", "web", ContainerState::Exited);
        let confirm = remove_confirm(&c);
        assert_eq!(confirm.title, "Remove container \u{201C}web\u{201D}?");
        assert_eq!(confirm.detail, "This will permanently delete the container.");
        let project = ComposeProject { name: Some("shop".into()), ..ComposeProject::default() };
        let down = down_confirm(&project);
        assert_eq!(down.button, "Down");
        assert_eq!(down.title, "Take down \u{201C}shop\u{201D}?");
    }

    #[test]
    fn draws_without_panicking() {
        let snapshot =
            Snapshot { containers: vec![Container::new("a", "web", ContainerState::Running)], ..Snapshot::default() };
        let theme = Theme::default();
        let mut state = ViewState { images: true, networks: true, volumes: true, ..ViewState::default() };
        state.confirm = Some(remove_confirm(&snapshot.containers[0]));
        let ctx = boo_plugin::style::context();
        let mut out = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let panel = Panel {
                snapshot: &snapshot,
                projects: &[],
                loose: &snapshot.containers,
                busy_projects: &[],
                error: Some("boom"),
                has_cli: false,
                now: 0,
            };
            draw(ui, &theme, &panel, &mut state, &mut out);
            disconnected(ui, &theme, "No Docker socket found", &mut out);
        });
        output.textures_delta.clear();
        assert!(out.is_empty());
    }
}
