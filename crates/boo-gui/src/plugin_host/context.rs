use super::*;
use boo_core::pane::Tab;

/// The focused terminal of `ws`, borrowed from it: what [`terminal_context`]
/// copies, so a frame can tell nothing changed without allocating.
pub(super) struct ContextView<'a> {
    folder: &'a str,
    workspace_id: Id,
    name: &'a str,
    pane: Id,
    tab: Option<Id>,
    title: &'a str,
    process: &'a str,
    remote: Option<&'a boo_core::remote::RemoteSessionType>,
    local_cwd: &'a str,
    remote_cwd: Option<&'a str>,
    cwd: &'a str,
}

impl<'a> ContextView<'a> {
    /// `last` is the terminal tab the context held before: when a file
    /// opens in a tab beside it, the context stays on that terminal.
    pub(super) fn of(ws: &'a Workspace, last: Option<Id>) -> Self {
        // The terminal the user works in, not a focused plugin panel.
        let mut pane = ws.terminal_pane_id();
        let mut view = ContextView {
            folder: &ws.folder_path,
            workspace_id: ws.id,
            name: ws.custom_name.as_deref().unwrap_or_else(|| boo_core::path::last_path_component(&ws.folder_path)),
            pane,
            tab: None,
            title: "",
            process: "",
            remote: None,
            local_cwd: "",
            remote_cwd: None,
            cwd: "",
        };
        if ws.terminal_pane().is_none() {
            if let Some(id) = last_terminal(ws, last) {
                pane = id;
                view.pane = id;
            }
        }
        let Some(pane_ref) = ws.pane(pane) else { return view };
        let terminal = |t: &&Tab| t.content_type() == ContentType::Terminal;
        let tab = pane_ref
            .active_tab()
            .filter(terminal)
            .or_else(|| pane_ref.tabs().iter().find(|t| Some(t.id) == last).filter(terminal))
            .or_else(|| pane_ref.tabs().iter().find(terminal))
            .or_else(|| pane_ref.active_tab());
        let Some(tab) = tab else { return view };
        let state = &tab.state;
        view.tab = Some(tab.id);
        view.title = &state.title;
        view.process = &state.foreground_process;
        view.remote = state.remote_session.as_ref();
        view.local_cwd = &state.working_directory;
        view.remote_cwd = state.remote_session.as_ref().and(state.remote_working_directory.as_deref());
        view.cwd = match (&state.remote_session, &state.remote_working_directory) {
            (Some(_), Some(remote)) => remote,
            _ => &state.working_directory,
        };
        view
    }

    /// Whether `context` already holds exactly this (its `git_root` and
    /// `last_exit_code` are not part of the view).
    pub(super) fn matches(&self, context: &TerminalContext) -> bool {
        context.tab == self.tab
            && context.pane == Some(self.pane)
            && context.workspace_id == Some(self.workspace_id)
            && context.workspace_folder == self.folder
            && context.workspace_name == self.name
            && context.title == self.title
            && context.process == self.process
            && context.remote.as_ref() == self.remote
            && context.local_cwd == self.local_cwd
            && context.remote_cwd.as_deref() == self.remote_cwd
            && context.cwd == self.cwd
    }

    fn to_context(&self) -> TerminalContext {
        TerminalContext {
            workspace_folder: self.folder.to_owned(),
            workspace_id: Some(self.workspace_id),
            workspace_name: self.name.to_owned(),
            pane: Some(self.pane),
            tab: self.tab,
            title: self.title.to_owned(),
            process: self.process.to_owned(),
            remote: self.remote.cloned(),
            local_cwd: self.local_cwd.to_owned(),
            remote_cwd: self.remote_cwd.map(str::to_owned),
            cwd: self.cwd.to_owned(),
            ..TerminalContext::default()
        }
    }
}

/// The focused terminal of `ws`.
/// `last` is the tab the previous context held.
pub fn terminal_context(ws: &Workspace, last: Option<Id>) -> TerminalContext {
    ContextView::of(ws, last).to_context()
}

/// The pane holding terminal tab `last`, when no pane shows a terminal.
fn last_terminal(ws: &Workspace, last: Option<Id>) -> Option<Id> {
    let last = last?;
    ws.panes()
        .values()
        .find(|p| p.tabs().iter().any(|t| t.id == last && t.content_type() == ContentType::Terminal))
        .map(|p| p.id)
}

/// The events that lead from `old` to `new`.
pub fn diff(old: &TerminalContext, new: &TerminalContext) -> Vec<PluginEvent> {
    let mut events = Vec::new();
    if old.workspace_folder != new.workspace_folder {
        events.push(PluginEvent::WorkspaceChanged { folder: new.workspace_folder.clone() });
    }
    let Some(tab) = new.tab else { return events };
    if old.tab != new.tab {
        events.push(PluginEvent::FocusChanged { tab });
    }
    if old.cwd != new.cwd || old.tab != new.tab {
        events.push(PluginEvent::CwdChanged { tab, cwd: new.cwd.clone() });
    }
    if old.remote != new.remote {
        events.push(PluginEvent::RemoteSessionChanged { tab, session: new.remote.clone() });
    }
    if old.process != new.process {
        events.push(PluginEvent::ProcessChanged { tab, process: new.process.clone() });
    }
    events
}

/// The nearest folder at or above `cwd` holding `.git` (a folder, or a file
/// in a linked worktree).
pub(super) fn git_root(cwd: &str) -> Option<String> {
    if cwd.is_empty() {
        return None;
    }
    std::path::Path::new(cwd)
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(|dir| dir.to_string_lossy().into_owned())
}

#[cfg(test)]
pub(super) fn to_color(rgb: boo_term::Rgb) -> egui::Color32 {
    egui::Color32::from_rgb(rgb.r, rgb.g, rgb.b)
}

/// The plugin theme for a bare terminal palette, with no theme selected:
/// its chrome is generated from the palette's own colors. The app uses
/// [`crate::visuals::current`], which also knows the theme's accent.
pub fn theme_from(palette: &Palette) -> Theme {
    use boo_app::themes::{ChromeContrast, Color, TerminalTheme};
    let rgb = |c: boo_term::Rgb| (c.r, c.g, c.b);
    let theme = TerminalTheme {
        name: String::new(),
        foreground: rgb(palette.foreground()),
        background: rgb(palette.background()),
        cursor: rgb(palette.cursor()),
        selection: Color::from_rgb8(rgb(palette.foreground())).with_alpha(0.25),
        ansi: std::array::from_fn(|i| rgb(palette.get(i))),
        accent_override: None,
        is_custom: false,
        contrast: ChromeContrast::Balanced,
    };
    crate::visuals::plugin_theme(&theme, &theme.chrome(), false)
}

/// Shows `path` in the system file manager.
pub(crate) fn reveal(path: &str) -> std::io::Result<()> {
    use std::process::Command;
    #[cfg(target_os = "macos")]
    let child = Command::new("open").args(["-R", path]).spawn();
    #[cfg(target_os = "windows")]
    let child = Command::new("explorer").arg(format!("/select,{path}")).spawn();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let child = {
        let folder = std::path::Path::new(path).parent().map_or(path.to_string(), |p| p.to_string_lossy().into_owned());
        Command::new("xdg-open").arg(folder).spawn()
    };
    child.map(|_| ())
}

/// A desktop notification.
#[cfg(not(target_os = "windows"))]
pub(crate) fn notify(title: &str, body: &str) -> std::io::Result<()> {
    use std::process::Command;
    #[cfg(target_os = "macos")]
    let child = {
        let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display notification \"{}\" with title \"{}\"", quote(body), quote(title));
        Command::new("osascript").args(["-e", &script]).spawn()
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let child = Command::new("notify-send").args([title, body]).spawn();
    child.map(|_| ())
}

/// A desktop notification: none on Windows yet.
#[cfg(target_os = "windows")]
pub(crate) fn notify(_title: &str, _body: &str) -> std::io::Result<()> {
    Ok(())
}
