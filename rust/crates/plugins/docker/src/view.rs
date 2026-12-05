//! The Docker sidebar panel: thin egui over a [`Panel`]. Drawing never acts
//! on the app; it returns [`Intent`]s the plugin carries out.

use boo_plugin::egui::{self, pos2, vec2, Color32, Rect, Sense, Ui};
use boo_plugin::style::{paint_icon, Button, Icon, IconSize, Size, Space, Type};
use boo_plugin::{ui, Theme};

/// The hit width of a button painted over a row.
const ROW_BUTTON_WIDTH: f32 = 20.0;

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
    /// The label of the running action.
    pub running: Option<&'a str>,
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
        let rect = Rect::from_min_max(pos2(right - ROW_BUTTON_WIDTH, row.top()), pos2(right, row.bottom()));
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

/// Draws the panel. Returns whether the error bar was dismissed.
pub fn draw(ui: &mut Ui, theme: &Theme, panel: &Panel, state: &mut ViewState, out: &mut Vec<Intent>) -> bool {
    let mut dismiss = false;
    ui.horizontal(|ui| {
        if let Some(label) = panel.running {
            ui.spinner();
            ui.label(Type::Caption.rich(label).color(theme.muted));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui::tool_button(ui, Icon::RefreshCw, "Refresh").clicked() {
                out.push(Intent::Refresh);
            }
        });
    });
    if let Some(error) = panel.error {
        ui.horizontal(|ui| {
            ui::error(ui, theme, error);
            if ui::tool_button(ui, Icon::X, "Dismiss").clicked() {
                dismiss = true;
            }
        });
    }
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
            container_row(ui, theme, panel, c, state, out);
        }
        if !up.is_empty() && !down.is_empty() {
            ui.separator();
        }
        for c in &down {
            container_row(ui, theme, panel, c, state, out);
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
    dismiss
}

/// The panel when the daemon cannot be reached.
pub fn disconnected(ui: &mut Ui, theme: &Theme, error: &str, out: &mut Vec<Intent>) {
    ui.add_space(Space::MD);
    ui.label(Type::ControlStrong.rich("Docker Disconnected").color(theme.foreground));
    ui::error(ui, theme, error);
    ui::empty(ui, theme, "Set the socket path in Settings > Plugins > Docker");
    if ui.add(Button::secondary("Retry").icon(Icon::RefreshCw)).clicked() {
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
    response.on_hover_text(tip.trim()).context_menu(|ui| {
        ui.add_enabled_ui(panel.has_cli && !busy, |ui| {
            for (label, action) in
                [("Up", ComposeAction::Up), ("Restart", ComposeAction::Restart), ("Stop", ComposeAction::Stop)]
            {
                if ui.button(label).clicked() {
                    out.push(compose(project, action));
                }
            }
            if ui.button("Down\u{2026}").clicked() {
                state.confirm = Some(down_confirm(project));
            }
            ui.separator();
            if ui.button("Follow Logs").clicked() {
                out.push(Intent::Tab {
                    cwd: project.working_dir.clone(),
                    command: project.shell_command("logs --tail 100 -f"),
                });
            }
        });
        if let Some(dir) = &project.working_dir {
            if ui.button("Copy Project Folder").clicked() {
                out.push(Intent::Copy(dir.clone()));
            }
        }
        if !panel.has_cli {
            ui.label(Type::Caption.rich("docker CLI not found").color(theme.muted));
        }
    });
    ui.indent(("docker-compose", &id), |ui| {
        for container in &project.containers {
            container_row(ui, theme, panel, container, state, out);
        }
    });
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
    let response = ui::row_colored(ui, theme, Icon::Circle, state_color(theme, c.state), label, &detail, false);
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
    response.context_menu(|ui| {
        let mut item = |ui: &mut Ui, label: &str, intent: Intent| {
            if ui.button(label).clicked() {
                out.push(intent);
            }
        };
        match c.state {
            ContainerState::Running => {
                item(ui, "Exec into container", tab(model::exec_command(&c.name)));
                item(ui, "View logs", tab(model::logs_command(&c.name)));
                item(ui, "Inspect", tab(model::inspect_command(&c.name)));
                if let Some(port) = c.first_public_port() {
                    item(
                        ui,
                        &format!("Open in Browser (:{port})"),
                        Intent::OpenUrl(format!("http://localhost:{port}")),
                    );
                }
                ui.separator();
                item(ui, "Pause", op(c, ContainerOp::Pause));
                item(ui, "Stop", op(c, ContainerOp::Stop));
                item(ui, "Restart", op(c, ContainerOp::Restart));
            }
            ContainerState::Paused => {
                item(ui, "View logs", tab(model::logs_command(&c.name)));
                item(ui, "Inspect", tab(model::inspect_command(&c.name)));
                ui.separator();
                item(ui, "Unpause", op(c, ContainerOp::Unpause));
                item(ui, "Stop", op(c, ContainerOp::Stop));
                item(ui, "Restart", op(c, ContainerOp::Restart));
            }
            _ => {
                item(ui, "Inspect", tab(model::inspect_command(&c.name)));
                ui.separator();
                item(ui, "Start", op(c, ContainerOp::Start));
                if ui.button("Remove\u{2026}").clicked() {
                    state.confirm = Some(remove_confirm(c));
                }
            }
        }
        ui.separator();
        item(ui, "Copy Container ID", Intent::Copy(c.id.clone()));
        item(ui, "Copy Name", Intent::Copy(c.name.clone()));
        if !c.ports.is_empty() {
            item(ui, "Copy Ports", Intent::Copy(c.ports.clone()));
        }
    });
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
    response.on_hover_text(tip).context_menu(|ui| {
        for (label, value) in copies {
            if ui.button(*label).clicked() {
                out.push(Intent::Copy(value.to_string()));
            }
        }
        ui.separator();
        if ui.button("Remove\u{2026}").clicked() {
            state.confirm = Some(confirm.clone());
        }
    });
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
                running: Some("Stop web"),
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
