//! One tmux control-mode client: the protocol, the panes it shows and the
//! commands it sends.

use super::{lock, HostAction, NewPane, Options, SessionPrompt, SessionView, WindowChoice};
use crate::pty::{Waker, SCROLLBACK};
use boo_core::tmux::{self, CellSize, Line, NameSequenceFilter, WindowInfo, WINDOW_FORMAT};
use boo_core::{Id, PaneDirection, SplitTree};
use boo_term::{Session, TermSize, VirtualFeed, VirtualPty};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// Writes a command line to tmux.
pub type Writer = Box<dyn Fn(&[u8]) + Send>;
/// Tells the user something about tmux, in the terminal that runs it.
pub type Notifier = Box<dyn Fn(&str) + Send>;
/// Gets a command's reply lines, or its error text.
type ReplyFn = Box<dyn FnOnce(&mut Client, Result<Vec<String>, String>) + Send>;

/// How long a pane's size must hold before tmux is told.
const SETTLE: Duration = Duration::from_millis(300);

/// A command sent and waiting for its reply; tmux replies in order.
struct Pending {
    command: String,
    reply: Option<ReplyFn>,
    /// Its error is not shown.
    quiet: bool,
}

/// The `%begin` … `%end` block being read.
struct Block {
    number: String,
    /// None for a reply to a command this client did not send.
    owner: Option<Pending>,
    lines: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// The screen is being read: output waits, as the capture may hold it.
    Capturing,
    Live,
}

/// A tmux pane (`%N`) and the Boo pane and terminal that show it.
struct PaneLink {
    window: String,
    pane: Id,
    tab: Id,
    feed: VirtualFeed,
    phase: Phase,
    /// Output that came while the screen was read.
    held: Vec<u8>,
    /// The screen as captured, until the cursor is known.
    captured: Vec<Vec<u8>>,
    filter: NameSequenceFilter,
    /// The size Boo gives it, and when that last changed.
    size: Option<CellSize>,
    resized_at: Option<Instant>,
    /// Its size in tmux's layout.
    tmux_size: CellSize,
    /// The size last asked of tmux.
    requested: Option<CellSize>,
    /// tmux stopped its output (`pause-after`); a key resumes it.
    paused: bool,
}

/// A tmux window (`@N`) shown as a workspace.
struct WindowLink {
    panes: Vec<String>,
    active: Option<String>,
    zoomed: bool,
    name: String,
    /// The workspace showing it, once the model added one.
    workspace: Option<Id>,
}

pub struct Client {
    this: Weak<Mutex<Client>>,
    /// The tab whose terminal runs `tmux -CC`.
    gateway: Id,
    write: Writer,
    notify: Notifier,
    waker: Option<Waker>,
    pub(super) options: Options,
    /// The attached session's id (`$N`) and name.
    session: String,
    name: String,
    /// The server's sessions, by name.
    sessions: Vec<String>,
    /// Windows left closed on attach, in tmux order, as (id, name).
    unopened: Vec<(String, String)>,
    /// The session's windows while the user picks which to open.
    choosing: Option<Vec<WindowInfo>>,
    version: f64,
    started: bool,
    ended: bool,
    reported_end: bool,
    pending: VecDeque<Pending>,
    block: Option<Block>,
    panes: HashMap<String, PaneLink>,
    windows: HashMap<String, WindowLink>,
    actions: Vec<HostAction>,
    /// Windows this client asked for, which open in front.
    own_windows: usize,
    /// The client size last sent; at first the gateway terminal's.
    size: Option<CellSize>,
}

impl Client {
    pub fn new(
        gateway: Id,
        write: Writer,
        notify: Notifier,
        waker: Option<Waker>,
        size: Option<CellSize>,
    ) -> Arc<Mutex<Client>> {
        Arc::new_cyclic(|this| {
            Mutex::new(Client {
                this: this.clone(),
                gateway,
                write,
                notify,
                waker,
                options: super::options(),
                session: String::new(),
                name: String::new(),
                sessions: Vec::new(),
                unopened: Vec::new(),
                choosing: None,
                version: 0.0,
                started: false,
                ended: false,
                reported_end: false,
                pending: VecDeque::new(),
                block: None,
                panes: HashMap::new(),
                windows: HashMap::new(),
                actions: Vec::new(),
                own_windows: 0,
                size,
            })
        })
    }

    pub fn gateway(&self) -> Id {
        self.gateway
    }

    /// Reads one control-mode line; returns what the model should do.
    pub fn line(client: &Arc<Mutex<Client>>, line: &[u8]) -> Vec<HostAction> {
        let mut client = lock(client);
        client.handle(line);
        std::mem::take(&mut client.actions)
    }

    /// Control mode ended: no command goes out from now on.
    pub fn ended(&mut self) -> Vec<HostAction> {
        self.ended = true;
        self.pending.clear();
        self.block = None;
        self.panes.clear();
        self.windows.clear();
        self.unopened.clear();
        self.choosing = None;
        if std::mem::replace(&mut self.reported_end, true) {
            return Vec::new();
        }
        vec![HostAction::Ended]
    }

    /// Leaves the tmux session running; its panes stay.
    pub fn detach(&mut self) {
        self.send_quiet("detach-client");
        self.ended = true;
    }

    fn handle(&mut self, raw: &[u8]) {
        let line = tmux::parse(raw);
        if let Some(block) = &mut self.block {
            match line {
                Line::End { number } if number == block.number => self.finish(true),
                Line::Error { number } if number == block.number => self.finish(false),
                _ => block.lines.push(String::from_utf8_lossy(raw).into_owned()),
            }
            return;
        }
        match line {
            Line::Begin { number, from_client } => {
                let owner = if from_client { self.pending.pop_front() } else { None };
                self.block = Some(Block { number, owner, lines: Vec::new() });
            }
            Line::Output { pane, data } => self.output(&pane, &data),
            Line::SessionChanged { id, name } => self.session_changed(id, name),
            Line::SessionRenamed { id, name } => {
                if id == self.session {
                    self.name = name;
                    self.actions.push(HostAction::Refresh);
                }
            }
            Line::SessionsChanged if self.started => self.list_sessions(),
            Line::LayoutChange { window, layout, zoomed } => self.layout_changed(&window, &layout, zoomed),
            Line::WindowAdd { window } => self.window_added(window),
            Line::WindowClose { window } => {
                if let Some(at) = self.unopened.iter().position(|(id, _)| *id == window) {
                    self.unopened.remove(at);
                    self.actions.push(HostAction::Refresh);
                }
                self.window_closed(&window);
            }
            Line::WindowRenamed { window, name } => {
                if let Some(entry) = self.unopened.iter_mut().find(|(id, _)| *id == window) {
                    entry.1 = name.clone();
                    self.actions.push(HostAction::Refresh);
                }
                if let Some(link) = self.windows.get_mut(&window) {
                    link.name = name.clone();
                    self.actions.push(HostAction::Rename { window, name });
                }
            }
            Line::WindowPaneChanged { window, pane } => self.pane_changed(window, pane),
            Line::SessionWindowChanged { session, window } => {
                if session == self.session && self.windows.contains_key(&window) {
                    self.actions.push(HostAction::ShowWindow { window });
                }
            }
            Line::SubscriptionChanged { name, pane, value } => self.subscription(&name, &pane, value),
            Line::Pause { pane } => self.paused(&pane),
            Line::PasteBufferChanged { name } => self.paste_buffer(&name),
            _ => {}
        }
    }

    fn finish(&mut self, ok: bool) {
        let Some(block) = self.block.take() else { return };
        let Some(owner) = block.owner else { return };
        let result = if ok { Ok(block.lines) } else { Err(block.lines.join(" ")) };
        if let Err(text) = &result {
            if !owner.quiet {
                let verb = owner.command.split(' ').next().unwrap_or_default();
                (self.notify)(&format!("tmux {verb}: {text}"));
            }
        }
        if let Some(reply) = owner.reply {
            reply(self, result);
        }
    }

    // MARK: commands

    fn push(&mut self, commands: &[String], replies: Vec<(Option<ReplyFn>, bool)>) {
        if self.ended {
            return;
        }
        let mut line = commands.join(" ; ").into_bytes();
        line.push(b'\n');
        (self.write)(&line);
        for (command, (reply, quiet)) in commands.iter().zip(replies) {
            self.pending.push_back(Pending { command: command.clone(), reply, quiet });
        }
    }

    fn send(
        &mut self,
        command: impl Into<String>,
        reply: impl FnOnce(&mut Client, Result<Vec<String>, String>) + Send + 'static,
    ) {
        self.push(&[command.into()], vec![(Some(Box::new(reply)), false)]);
    }

    /// Sends a command whose reply and error nobody reads.
    pub fn send_quiet(&mut self, command: impl Into<String>) {
        self.push(&[command.into()], vec![(None, true)]);
    }

    /// Sends a command whose error the user sees.
    fn send_shown(&mut self, command: impl Into<String>) {
        self.push(&[command.into()], vec![(None, false)]);
    }

    // MARK: session

    fn session_changed(&mut self, id: String, name: String) {
        let switched = self.started && id != self.session;
        self.session = id;
        self.name = name;
        self.actions.push(HostAction::Refresh);
        if switched {
            for window in std::mem::take(&mut self.windows).into_keys() {
                self.actions.push(HostAction::CloseWindow { window });
            }
            self.panes.clear();
            self.unopened.clear();
            self.choosing = None;
            self.list_windows();
            return;
        }
        if self.started {
            return;
        }
        self.started = true;
        self.send("display -p '#{version}'", |client, reply| {
            client.version = reply.ok().and_then(|lines| lines.first().map(|line| tmux::version(line))).unwrap_or(0.0);
            client.configure();
        });
    }

    fn configure(&mut self) {
        if let Some(size) = self.size {
            self.send_quiet(format!("refresh-client -C {},{}", size.columns, size.rows));
        }
        if self.version >= tmux::CONTROL_FEATURES_VERSION {
            self.send_quiet("refresh-client -B 'boo-cwd:%*:#{pane_current_path}'");
            self.send_quiet("refresh-client -B 'boo-cmd:%*:#{pane_current_command}'");
            if self.options.pause_after_seconds > 0 {
                self.send_quiet(format!("refresh-client -f pause-after={}", self.options.pause_after_seconds));
            }
        }
        self.list_sessions();
        self.list_windows();
    }

    fn list_sessions(&mut self) {
        let reply: ReplyFn = Box::new(|client, reply| {
            let Ok(lines) = reply else { return };
            client.sessions = lines.into_iter().filter(|line| !line.is_empty()).collect();
            client.actions.push(HostAction::Refresh);
        });
        self.push(&["list-sessions -F '#{session_name}'".into()], vec![(Some(reply), true)]);
    }

    /// Opens the session's windows; with more than the window limit, the
    /// user picks them first ([`Self::choose`]).
    fn list_windows(&mut self) {
        self.send(format!("list-windows -F '{WINDOW_FORMAT}'"), |client, reply| {
            let Ok(lines) = reply else { return };
            let windows: Vec<WindowInfo> = lines.iter().filter_map(|line| tmux::window_info(line)).collect();
            let limit = client.options.window_limit;
            if limit > 0 && windows.len() > limit {
                client.choosing = Some(windows);
                client.actions.push(HostAction::Refresh);
                return;
            }
            client.open_attached(windows, None);
        });
    }

    /// Opens `chosen` of `windows` (None: all), the active one when none
    /// is; the rest wait in the session menu.
    fn open_attached(&mut self, windows: Vec<WindowInfo>, chosen: Option<&[String]>) {
        let (open, rest) = to_open(windows, chosen);
        self.unopened = rest.into_iter().map(|window| (window.id, window.name)).collect();
        for window in open {
            let focus = window.active;
            self.open_window(&window, focus);
        }
        self.actions.push(HostAction::Refresh);
    }

    /// The user picked the windows to open on attach; None opens them all.
    pub fn choose(&mut self, chosen: Option<Vec<String>>) {
        if let Some(windows) = self.choosing.take() {
            self.open_attached(windows, chosen.as_deref());
        }
    }

    /// Opens a window left closed on attach, in front.
    pub fn open_unopened(&mut self, window: &str) {
        let Some(at) = self.unopened.iter().position(|(id, _)| id == window) else { return };
        self.unopened.remove(at);
        self.actions.push(HostAction::Refresh);
        self.send(format!("display -p -t {window} '{WINDOW_FORMAT}'"), |client, reply| {
            let Ok(lines) = reply else { return };
            if let Some(info) = lines.first().and_then(|line| tmux::window_info(line)) {
                client.open_window(&info, true);
            }
        });
    }

    /// Moves this client to session `name`; tmux answers `%session-changed`.
    pub fn switch_session(&mut self, name: &str) {
        if name != self.name {
            self.send_shown(format!("switch-client -t {}", quote(name)));
        }
    }

    /// Ends the session and every program in it; control mode then exits.
    pub fn kill_session(&mut self) {
        self.send_shown("kill-session");
    }

    /// The tmux window shown by `workspace`, as (id, name).
    pub fn window_of(&self, workspace: Id) -> Option<(&str, &str)> {
        self.windows
            .iter()
            .find(|(_, link)| link.workspace == Some(workspace))
            .map(|(id, link)| (id.as_str(), link.name.as_str()))
    }

    /// Kills the tmux window shown by `workspace`; its workspace closes
    /// when tmux says the window went.
    pub fn kill_window(&mut self, workspace: Id) {
        let Some((window, _)) = self.window_of(workspace) else { return };
        let command = format!("kill-window -t {window}");
        self.send_shown(command);
    }

    /// The session's name as tmux knows it.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Names the session `name`; tmux answers `%session-renamed`.
    pub fn rename_session(&mut self, name: &str) {
        let name = name.trim();
        if !name.is_empty() && name != self.name {
            self.send_shown(format!("rename-session -- {}", quote(name)));
        }
    }

    /// Runs `text` as typed after the prefix and `:`. What it prints, or
    /// its error, shows in a dialog ([`super::prompt`]). Each command of a
    /// `a ; b` list goes on its own line, so every reply has its block.
    pub fn run(&mut self, text: &str) {
        let commands = split_commands(text);
        let Some(last) = commands.len().checked_sub(1) else { return };
        let shown = text.trim().to_string();
        let output: Arc<Mutex<(Vec<String>, bool)>> = Arc::default();
        for (index, command) in commands.into_iter().enumerate() {
            let output = Arc::clone(&output);
            let shown = shown.clone();
            let reply: ReplyFn = Box::new(move |client, reply| {
                let mut out = lock(&output);
                match reply {
                    Ok(lines) => out.0.extend(lines),
                    Err(error) => {
                        out.0.push(error);
                        out.1 = true;
                    }
                }
                if index != last {
                    return;
                }
                let (text, error) = (out.0.join("\n").trim().to_string(), out.1);
                drop(out);
                if text.is_empty() && !error {
                    return;
                }
                let text = if text.is_empty() { format!("{shown} failed") } else { text };
                super::set_prompt(client.gateway, Some(SessionPrompt::Output { command: shown, text, error }));
                client.wake();
            });
            self.push(&[command], vec![(Some(reply), true)]);
        }
    }

    /// The model shows `window` as `workspace`.
    pub fn shown_as(&mut self, window: &str, workspace: Id) {
        if let Some(link) = self.windows.get_mut(window) {
            link.workspace = Some(workspace);
            self.actions.push(HostAction::Refresh);
        }
    }

    /// What the session menu and the window chooser show.
    pub fn view(&self) -> SessionView {
        let mut windows: Vec<(&String, &WindowLink)> = self.windows.iter().collect();
        windows.sort_by_key(|(id, _)| order(id));
        SessionView {
            gateway: self.gateway,
            label: label(&self.name),
            windows: windows.into_iter().filter_map(|(_, link)| Some((link.workspace?, link.name.clone()))).collect(),
            unopened: self.unopened.clone(),
            sessions: self.sessions.iter().filter(|name| **name != self.name).cloned().collect(),
            choosing: self.choosing.as_ref().map(|windows| {
                windows
                    .iter()
                    .map(|window| WindowChoice {
                        id: window.id.clone(),
                        name: window.name.clone(),
                        active: window.active,
                    })
                    .collect()
            }),
        }
    }

    /// Takes what the model should do; for calls from outside [`Self::line`].
    pub fn take_actions(&mut self) -> Vec<HostAction> {
        std::mem::take(&mut self.actions)
    }

    /// Wakes the app to apply what [`Self::take_actions`] returned.
    pub fn wake(&self) {
        if let Some(waker) = &self.waker {
            waker();
        }
    }

    // MARK: windows

    fn open_window(&mut self, info: &WindowInfo, focus: bool) {
        if self.windows.contains_key(&info.id) {
            return;
        }
        let Some(layout) = tmux::parse_layout(&info.layout) else { return };
        let sizes = layout.pane_sizes();
        let mut panes = Vec::new();
        let tree = {
            let this = &mut *self;
            tmux::split_tree(&layout, &mut |id| this.link(id, &info.id, sizes[id], &info.name, &mut panes))
        };
        let pane_ids = layout.pane_ids();
        let active = self.panes.get(&info.active_pane).map(|link| link.pane);
        self.windows.insert(
            info.id.clone(),
            WindowLink {
                panes: pane_ids,
                active: Some(info.active_pane.clone()),
                zoomed: info.zoomed,
                name: info.name.clone(),
                workspace: None,
            },
        );
        self.actions.push(HostAction::OpenWindow {
            window: info.id.clone(),
            name: info.name.clone(),
            tree,
            panes,
            active,
            zoomed: active.filter(|_| info.zoomed),
            focus,
        });
    }

    /// The Boo pane of tmux pane `id`, made (with its terminal) when new.
    fn link(&mut self, id: &str, window: &str, size: CellSize, title: &str, new: &mut Vec<NewPane>) -> Id {
        if let Some(link) = self.panes.get_mut(id) {
            link.window = window.to_string();
            link.tmux_size = size;
            return link.pane;
        }
        let (pane, tab) = (Id::new(), Id::new());
        let end = Arc::new(PaneEnd { client: self.this.clone(), pane: id.to_string() });
        let waker = self.waker.clone();
        let wake = move || {
            if let Some(waker) = &waker {
                waker();
            }
        };
        let term_size = TermSize::new(
            size.columns.clamp(1, u16::MAX as usize) as u16,
            size.rows.clamp(1, u16::MAX as usize) as u16,
        );
        let Ok((session, feed)) = Session::start_virtual(end, term_size, SCROLLBACK, wake) else { return pane };
        self.panes.insert(
            id.to_string(),
            PaneLink {
                window: window.to_string(),
                pane,
                tab,
                feed,
                phase: Phase::Capturing,
                held: Vec::new(),
                captured: Vec::new(),
                filter: NameSequenceFilter::default(),
                size: None,
                resized_at: None,
                tmux_size: size,
                requested: None,
                paused: false,
            },
        );
        new.push(NewPane { pane, tab, session: Arc::new(session), title: title.to_string() });
        self.capture(id);
        pane
    }

    fn window_added(&mut self, window: String) {
        if self.windows.contains_key(&window) {
            return;
        }
        let own = self.own_windows > 0;
        self.own_windows = self.own_windows.saturating_sub(1);
        let focus = own || !self.options.external_windows_in_background;
        self.send(format!("display -p -t {window} '{WINDOW_FORMAT}'"), move |client, reply| {
            let Ok(lines) = reply else { return };
            if let Some(info) = lines.first().and_then(|line| tmux::window_info(line)) {
                client.open_window(&info, focus);
            }
        });
    }

    fn window_closed(&mut self, window: &str) {
        let Some(link) = self.windows.remove(window) else { return };
        for pane in link.panes {
            self.panes.remove(&pane);
        }
        self.actions.push(HostAction::CloseWindow { window: window.to_string() });
    }

    fn layout_changed(&mut self, window: &str, layout: &str, zoomed: bool) {
        let Some(known) = self.windows.get(window) else { return };
        let Some(layout) = tmux::parse_layout(layout) else { return };
        let ids = layout.pane_ids();
        let active = known.active.clone();
        for gone in known.panes.iter().filter(|pane| !ids.contains(pane)).cloned().collect::<Vec<_>>() {
            self.panes.remove(&gone);
        }
        let sizes = layout.pane_sizes();
        let mut panes = Vec::new();
        let title = String::new();
        let tree = {
            let this = &mut *self;
            tmux::split_tree(&layout, &mut |id| this.link(id, window, sizes[id], &title, &mut panes))
        };
        if let Some(link) = self.windows.get_mut(window) {
            link.panes = ids;
            link.zoomed = zoomed;
        }
        let zoomed = active.and_then(|pane| self.panes.get(&pane)).map(|link| link.pane).filter(|_| zoomed);
        self.actions.push(HostAction::Layout { window: window.to_string(), tree, panes, zoomed });
    }

    fn pane_changed(&mut self, window: String, pane: String) {
        let Some(known) = self.windows.get_mut(&window) else { return };
        known.active = Some(pane.clone());
        if let Some(link) = self.panes.get(&pane) {
            self.actions.push(HostAction::FocusPane { window, pane: link.pane });
        }
    }

    // MARK: panes

    /// Reads the pane's screen and cursor in one go, so no output comes
    /// between the two replies.
    fn capture(&mut self, pane: &str) {
        let Some(link) = self.panes.get_mut(pane) else { return };
        link.phase = Phase::Capturing;
        let history = self.options.history_lines;
        let start = if history > 0 { format!(" -S -{history}") } else { String::new() };
        let commands = [
            format!("capture-pane -p -e -J -t {pane}{start}"),
            format!("display -p -t {pane} '#{{cursor_x}} #{{cursor_y}}'"),
        ];
        let (screen_pane, cursor_pane) = (pane.to_string(), pane.to_string());
        let screen: ReplyFn = Box::new(move |client: &mut Client, reply| {
            let Some(link) = client.panes.get_mut(&screen_pane) else { return };
            // Output before the capture is in it.
            link.held.clear();
            link.captured = reply.unwrap_or_default().into_iter().map(String::into_bytes).collect();
        });
        let cursor: ReplyFn = Box::new(move |client: &mut Client, reply| {
            let Some(link) = client.panes.get_mut(&cursor_pane) else { return };
            let cursor = reply.ok().and_then(|lines| lines.into_iter().next());
            let mut bytes = tmux::redraw(&std::mem::take(&mut link.captured), cursor.as_deref());
            bytes.append(&mut link.held);
            link.feed.output(bytes);
            link.phase = Phase::Live;
        });
        self.push(&commands, vec![(Some(screen), true), (Some(cursor), true)]);
    }

    fn output(&mut self, pane: &str, data: &[u8]) {
        let Some(link) = self.panes.get_mut(pane) else { return };
        let data = link.filter.filter(data);
        match link.phase {
            Phase::Live => link.feed.output(data),
            Phase::Capturing => link.held.extend(data),
        }
    }

    fn paused(&mut self, pane: &str) {
        if self.options.auto_unpause {
            self.unpause(pane);
            return;
        }
        let Some(link) = self.panes.get_mut(pane) else { return };
        link.paused = true;
        link.feed.output(PAUSED.as_bytes().to_vec());
    }

    fn unpause(&mut self, pane: &str) {
        if let Some(link) = self.panes.get_mut(pane) {
            link.paused = false;
        }
        self.send_quiet(format!("refresh-client -A '{pane}:continue'"));
        self.capture(pane);
    }

    fn subscription(&mut self, name: &str, pane: &str, value: String) {
        let Some(link) = self.panes.get(pane) else { return };
        let tab = link.tab;
        match name {
            "boo-cwd" if !value.is_empty() => self.actions.push(HostAction::Cwd { tab, path: value }),
            "boo-cmd" if !value.is_empty() => self.actions.push(HostAction::Command { tab, command: value }),
            _ => {}
        }
    }

    fn paste_buffer(&mut self, name: &str) {
        if !self.options.mirror_paste_buffer {
            return;
        }
        self.send(format!("show-buffer -b {}", quote(name)), |client, reply| {
            if let Ok(lines) = reply {
                client.actions.push(HostAction::Clipboard { text: lines.join("\n") });
            }
        });
    }

    /// The user typed into tmux pane `pane`.
    fn type_keys(&mut self, pane: &str, bytes: &[u8]) {
        if self.ended || !self.panes.contains_key(pane) {
            return;
        }
        if self.panes.get(pane).is_some_and(|link| link.paused) {
            self.unpause(pane);
        }
        for command in tmux::send_keys(pane, bytes) {
            self.send_quiet(command);
        }
    }

    fn resized(&mut self, pane: &str, size: TermSize) {
        let Some(link) = self.panes.get_mut(pane) else { return };
        let size = CellSize::new(size.cols as usize, size.rows as usize);
        if link.size != Some(size) {
            link.size = Some(size);
            link.resized_at = Some(Instant::now());
        }
    }

    /// Its terminal closed: the tmux pane goes too, unless tmux closed it.
    fn closed(&mut self, pane: &str) {
        if self.ended || self.panes.remove(pane).is_none() {
            return;
        }
        self.send_quiet(format!("kill-pane -t {pane}"));
    }

    // MARK: the user's changes

    fn tmux_pane(&self, pane: Id) -> Option<&str> {
        self.panes.iter().find(|(_, link)| link.pane == pane).map(|(id, _)| id.as_str())
    }

    /// Whether `tab` shows one of this client's tmux panes.
    pub fn owns_tab(&self, tab: Id) -> bool {
        self.panes.values().any(|link| link.tab == tab)
    }

    pub fn split(&mut self, pane: Id, edge: PaneDirection) -> bool {
        let Some(target) = self.tmux_pane(pane).map(str::to_string) else { return false };
        let flags = match edge {
            PaneDirection::Right => "-h",
            PaneDirection::Left => "-h -b",
            PaneDirection::Down => "-v",
            PaneDirection::Up => "-v -b",
        };
        self.send_shown(format!("split-window {flags} -t {target}"));
        true
    }

    pub fn select_pane(&mut self, pane: Id) {
        if let Some(target) = self.tmux_pane(pane).map(str::to_string) {
            if let Some(window) = self.panes.get(&target).map(|link| link.window.clone()) {
                if let Some(known) = self.windows.get_mut(&window) {
                    known.active = Some(target.clone());
                }
            }
            self.send_quiet(format!("select-pane -t {target}"));
        }
    }

    pub fn select_window(&mut self, window: &str) {
        if self.windows.contains_key(window) {
            self.send_quiet(format!("select-window -t {window}"));
        }
    }

    pub fn rename_window(&mut self, window: &str, name: &str) {
        if self.windows.contains_key(window) {
            self.send_shown(format!("rename-window -t {window} -- {}", quote(name)));
        }
    }

    /// Zooms `pane` in or out.
    pub fn toggle_zoom(&mut self, pane: Id) {
        if let Some(target) = self.tmux_pane(pane).map(str::to_string) {
            self.send_quiet(format!("resize-pane -Z -t {target}"));
        }
    }

    /// Opens a tmux window, which shows in front.
    pub fn new_window(&mut self) {
        self.own_windows += 1;
        self.send_shown("new-window");
    }

    /// Tells tmux the sizes Boo gives the panes of `window`, laid out as
    /// `tree`, once they held for a moment: the client size, then each
    /// pane that tmux sized differently.
    pub fn sync_size(&mut self, window: &str, tree: &SplitTree, zoomed: Option<Id>) {
        let Some(known) = self.windows.get(window) else { return };
        let links: Vec<&PaneLink> = known.panes.iter().filter_map(|pane| self.panes.get(pane)).collect();
        if links.iter().any(|link| link.resized_at.is_some_and(|at| at.elapsed() < SETTLE)) {
            return;
        }
        let total = match zoomed {
            Some(zoomed) => links.iter().find(|link| link.pane == zoomed).and_then(|link| link.size),
            None => {
                let sizes: HashMap<Id, CellSize> =
                    links.iter().filter_map(|link| link.size.map(|size| (link.pane, size))).collect();
                tmux::client_size(tree, &sizes)
            }
        };
        let Some(total) = total else { return };
        if self.size != Some(total) {
            self.size = Some(total);
            self.send_quiet(format!("refresh-client -C {},{}", total.columns, total.rows));
            return;
        }
        if zoomed.is_some() || links.len() < 2 {
            return;
        }
        let mut commands = Vec::new();
        for pane in known.panes.clone() {
            let Some(link) = self.panes.get_mut(&pane) else { continue };
            let Some(size) = link.size else { continue };
            if size != link.tmux_size && link.requested != Some(size) {
                link.requested = Some(size);
                commands.push(format!("resize-pane -t {pane} -x {} -y {}", size.columns, size.rows));
            }
        }
        for command in commands {
            self.send_quiet(command);
        }
    }
}

/// Shown in a pane whose output tmux paused.
const PAUSED: &str = "\r\n\x1b[7m tmux paused this pane: press a key to resume \x1b[0m\r\n";

/// The windows to open on attach and the rest: `chosen` (None: all), the
/// active one when nothing is chosen.
fn to_open(windows: Vec<WindowInfo>, chosen: Option<&[String]>) -> (Vec<WindowInfo>, Vec<WindowInfo>) {
    let Some(chosen) = chosen else { return (windows, Vec::new()) };
    windows.into_iter().partition(|window| if chosen.is_empty() { window.active } else { chosen.contains(&window.id) })
}

/// A window id's place in tmux order: `@2` before `@10`.
fn order(id: &str) -> (u64, String) {
    (id.trim_start_matches('@').parse().unwrap_or(u64::MAX), id.to_string())
}

/// The session as the menu names it: tmux numbers unnamed sessions, and a
/// bare "0" says nothing on its own.
fn label(name: &str) -> String {
    if name.is_empty() {
        "tmux".into()
    } else if name.chars().all(|c| c.is_ascii_digit()) {
        format!("session {name}")
    } else {
        name.to_string()
    }
}

/// The commands of a tmux command list: `;` ends one where it ends a word
/// outside quotes, as tmux reads it; `\;` stays text.
fn split_commands(text: &str) -> Vec<String> {
    let mut commands = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = text.chars().map(|c| if c.is_control() { ' ' } else { c }).peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (q, '\\') if q != Some('\'') => {
                current.push(c);
                current.extend(chars.next());
            }
            (Some(q), c) if c == q => {
                quote = None;
                current.push(c);
            }
            (None, '\'' | '"') => {
                quote = Some(c);
                current.push(c);
            }
            (None, ';') if chars.peek().is_none_or(|next| next.is_whitespace()) => {
                commands.extend(Some(current.trim().to_string()).filter(|command| !command.is_empty()));
                current.clear();
            }
            _ => current.push(c),
        }
    }
    commands.extend(Some(current.trim().to_string()).filter(|command| !command.is_empty()));
    commands
}

/// A tmux argument in single quotes.
fn quote(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    format!("'{}'", clean.replace('\'', "'\\''"))
}

/// The far end of a tmux pane's terminal: keys go to `send-keys`, a close
/// to `kill-pane`.
struct PaneEnd {
    client: Weak<Mutex<Client>>,
    pane: String,
}

impl VirtualPty for PaneEnd {
    fn write(&self, bytes: &[u8]) -> io::Result<()> {
        if let Some(client) = self.client.upgrade() {
            lock(&client).type_keys(&self.pane, bytes);
        }
        Ok(())
    }

    fn resize(&self, size: TermSize) {
        if let Some(client) = self.client.upgrade() {
            lock(&client).resized(&self.pane, size);
        }
    }

    fn close(&self) {
        if let Some(client) = self.client.upgrade() {
            lock(&client).closed(&self.pane);
        }
    }
}

#[cfg(test)]
pub(super) fn quote_for_test(text: &str) -> String {
    quote(text)
}

#[cfg(test)]
pub(super) fn to_open_for_test(
    windows: Vec<WindowInfo>,
    chosen: Option<&[String]>,
) -> (Vec<WindowInfo>, Vec<WindowInfo>) {
    to_open(windows, chosen)
}

#[cfg(test)]
pub(super) fn label_for_test(name: &str) -> String {
    label(name)
}

#[cfg(test)]
pub(super) fn split_for_test(text: &str) -> Vec<String> {
    split_commands(text)
}
