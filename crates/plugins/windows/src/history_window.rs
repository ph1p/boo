//! Command history search: the shell history files merged with what Boo
//! recorded itself (where a command ran, how it ended). Each command once,
//! newest first, the ones from the current folder ahead. Enter types the
//! command at the prompt; Primary+Enter runs it; Tab shows it in full.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use boo_plugin::egui::{self, Key, Modifiers};
use boo_plugin::picker::{self, alt_enter_label, Event, Hint, Picker};
use boo_plugin::style::Icon;
use boo_plugin::{PluginContext, Task, Theme, Window};

use crate::history::{self, Entry, Shell};
use crate::recorder::{self, Record};

pub const ID: &str = "history";
const LIMIT: usize = 10_000;
/// The section of commands run in the current folder.
const HERE: &str = "This Folder";
/// The section of the rest.
const ELSEWHERE: &str = "All History";
/// How much a command from the current folder gains over equal matches.
const HERE_BOOST: i32 = 8;

/// A command as the window lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub command: String,
    /// Unix seconds, when known.
    pub time: Option<i64>,
    /// The folder it ran in (`""` if unknown).
    pub cwd: String,
    pub exit: Option<i32>,
    /// The history file it came from; `None` for one Boo recorded only.
    pub shell: Option<Shell>,
}

/// Boo's records (newest first) and the shell history (newest first) as
/// one list, each command once, newest first. A command in both keeps the
/// record's folder and exit status and the newer time.
pub fn combine(records: Vec<Record>, entries: Vec<Entry>, limit: usize) -> Vec<Command> {
    let mut out: Vec<Command> = Vec::with_capacity(records.len() + entries.len());
    let mut at: HashMap<String, usize> = HashMap::new();
    for record in records {
        if at.contains_key(&record.command) {
            continue;
        }
        at.insert(record.command.clone(), out.len());
        out.push(Command {
            command: record.command,
            time: (record.time > 0).then_some(record.time),
            cwd: record.cwd,
            exit: record.exit,
            shell: None,
        });
    }
    // Shell entries without a time take their place after the timed ones,
    // in history order.
    let mut rank: Vec<(i64, usize)> = out.iter().enumerate().map(|(i, c)| (c.time.unwrap_or(0), i)).collect();
    for entry in entries {
        if let Some(&i) = at.get(&entry.command) {
            let found = &mut out[i];
            found.shell = Some(entry.shell);
            if entry.time > found.time {
                found.time = entry.time;
                rank[i].0 = entry.time.unwrap_or(0);
            }
            continue;
        }
        at.insert(entry.command.clone(), out.len());
        rank.push((entry.time.unwrap_or(0), out.len()));
        out.push(Command {
            command: entry.command,
            time: entry.time,
            cwd: String::new(),
            exit: None,
            shell: Some(entry.shell),
        });
    }
    rank.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut slots: Vec<Option<Command>> = out.into_iter().map(Some).collect();
    rank.into_iter().filter_map(|(_, i)| slots[i].take()).take(limit).collect()
}

/// `then` relative to `now` (unix seconds): `now`, `5m`, `3h`, `2d`, `6w`.
pub fn relative_time(now: i64, then: i64) -> String {
    let secs = (now - then).max(0);
    match secs {
        0..=59 => "now".into(),
        60..=3_599 => format!("{}m", secs / 60),
        3_600..=86_399 => format!("{}h", secs / 3_600),
        86_400..=1_209_599 => format!("{}d", secs / 86_400),
        _ => format!("{}w", secs / 604_800),
    }
}

/// `path` with the home folder as `~`.
pub fn tilde(path: &str, home: &str) -> String {
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// The picker rows for `commands`, for a terminal in `cwd`.
pub fn entries(commands: &[Command], cwd: &str, now: i64, home: &str, theme: &Theme) -> Vec<picker::Item> {
    let cwd = cwd.trim_end_matches('/');
    let mut items: Vec<(bool, picker::Item)> = commands
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let here = !cwd.is_empty() && c.cwd.trim_end_matches('/') == cwd;
            let subtitle = if c.cwd.is_empty() {
                c.shell.map(Shell::name).unwrap_or_default().to_string()
            } else {
                tilde(&c.cwd, home)
            };
            let item = picker::Item::new(i.to_string(), &c.command)
                .subtitle(subtitle)
                .detail(c.time.map(|t| relative_time(now, t)).unwrap_or_default())
                .section(if here { HERE } else { ELSEWHERE })
                .boost(if here { HERE_BOOST } else { 0 });
            let item = match c.exit {
                Some(0) => item.icon(Icon::CircleCheck).tint(theme.success),
                Some(_) => item.icon(Icon::CircleX).tint(theme.error),
                None => item.icon(Icon::Terminal),
            };
            (here, item)
        })
        .collect();
    // This folder's section first; a stable sort keeps the time order.
    items.sort_by_key(|(here, _)| !*here);
    items.into_iter().map(|(_, item)| item).collect()
}

/// The Tab preview of a command: in full, then where and how it ran.
pub fn preview(command: &Command, now: i64, home: &str) -> String {
    let mut facts = Vec::new();
    if !command.cwd.is_empty() {
        facts.push(tilde(&command.cwd, home));
    }
    match command.exit {
        Some(0) => facts.push("exit 0".into()),
        Some(code) => facts.push(format!("exit {code}")),
        None => {}
    }
    if let Some(t) = command.time {
        facts.push(match relative_time(now, t).as_str() {
            "now" => "just now".to_string(),
            ago => format!("{ago} ago"),
        });
    }
    if let Some(shell) = command.shell {
        facts.push(shell.name().into());
    }
    format!("{}\n\n{}", command.command, facts.join("  \u{b7}  "))
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

pub struct HistoryWindow {
    picker: Picker,
    commands: Vec<Command>,
    load: Option<Task<Vec<Command>>>,
    stale: bool,
    /// The rows need building again (new commands, a new folder).
    dirty: bool,
    cwd: String,
}

impl Default for HistoryWindow {
    fn default() -> Self {
        let mut picker = Picker::new(ID);
        picker.placeholder = "Search command history\u{2026}".into();
        picker.hints = vec![
            Hint::new("\u{21B5}", "Insert"),
            Hint::new(alt_enter_label(cfg!(target_os = "macos")), "Run"),
            Hint::new("Tab", "Details"),
        ];
        picker.width = 24.0 * boo_plugin::style::Size::ROW;
        Self { picker, commands: Vec::new(), load: None, stale: false, dirty: false, cwd: String::new() }
    }
}

enum Action {
    Insert(String),
    Run(String),
}

impl HistoryWindow {
    /// Starts reading the history when the list is stale, and takes the
    /// result once it is in.
    fn poll(&mut self, ctx: &egui::Context) {
        if self.stale && self.load.is_none() {
            self.stale = false;
            let waker = Some(boo_plugin::poll::waker(ctx));
            self.load = Some(Task::spawn(waker, || {
                let records = recorder::path().map(|p| recorder::load(&p)).unwrap_or_default();
                combine(records, history::load(LIMIT), LIMIT)
            }));
        }
        if let Some(commands) = self.load.as_mut().and_then(Task::take) {
            self.load = None;
            self.set_commands(commands);
        }
    }

    fn loading(&self) -> bool {
        self.load.as_ref().is_some_and(Task::running)
    }

    fn command(&self, item: usize) -> Option<&Command> {
        let key = &self.picker.items().get(item)?.key;
        self.commands.get(key.parse::<usize>().ok()?)
    }

    fn set_commands(&mut self, commands: Vec<Command>) {
        self.commands = commands;
        self.dirty = true;
    }
}

impl Window for HistoryWindow {
    fn id(&self) -> &'static str {
        ID
    }

    fn title(&self) -> &'static str {
        "Command History"
    }

    fn command_title(&self) -> Option<&'static str> {
        Some("Search Command History")
    }

    fn shortcut(&self) -> Option<&'static str> {
        Some("Ctrl+R")
    }

    fn menu(&self) -> Option<&'static str> {
        Some("Edit")
    }

    fn opened(&mut self, cx: &mut PluginContext) {
        self.picker.open();
        self.stale = true;
        self.dirty = true;
        let terminal = &cx.terminal;
        self.cwd = if terminal.local_cwd.is_empty() { terminal.cwd.clone() } else { terminal.local_cwd.clone() };
    }

    fn show(&mut self, ctx: &egui::Context, open: &mut bool, cx: &mut PluginContext) {
        self.poll(ctx);
        let now = now();
        let home = home();
        if self.dirty {
            self.dirty = false;
            self.picker.set_items(entries(&self.commands, &self.cwd, now, &home, cx.theme));
            self.picker.status = match self.commands.len() {
                0 => String::new(),
                1 => "1 command".into(),
                n => format!("{n} commands"),
            };
        }
        self.picker.loading = self.loading() && self.commands.is_empty();
        self.picker.empty =
            if self.commands.is_empty() { "No shell history found".into() } else { "No matching commands".into() };

        // Ctrl+R again goes further back, Ctrl+S forward, as in a shell.
        let (older, newer) = ctx.input_mut(|i| {
            (i.count_and_consume_key(Modifiers::CTRL, Key::R), i.count_and_consume_key(Modifiers::CTRL, Key::S))
        });
        if older + newer > 0 {
            self.picker.move_by(older as isize - newer as isize, false);
            if self.picker.preview.is_some() {
                self.picker.preview =
                    self.picker.selected_index().and_then(|i| self.command(i)).map(|c| preview(c, now, &home));
            }
        }

        let mut action = None;
        match self.picker.show(ctx) {
            Some(Event::Pick { item, alt }) => {
                if let Some(command) = self.command(item) {
                    let command = command.command.clone();
                    action = Some(if alt { Action::Run(command) } else { Action::Insert(command) });
                }
                *open = false;
            }
            Some(Event::Preview(item)) => {
                self.picker.preview = match self.picker.preview {
                    Some(_) => None,
                    None => self.command(item).map(|c| preview(c, now, &home)),
                };
            }
            Some(Event::Select(item)) if self.picker.preview.is_some() => {
                self.picker.preview = self.command(item).map(|c| preview(c, now, &home));
            }
            Some(Event::Close) => *open = false,
            _ => {}
        }
        if !*open {
            self.picker.closed(ctx);
        }
        match action {
            Some(Action::Insert(command)) => cx.host.send_text(&command),
            Some(Action::Run(command)) => cx.host.exec(&command),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{RecordingHost, TerminalContext};

    fn shell(commands: &[(&str, Option<i64>)]) -> Vec<Entry> {
        commands.iter().map(|(c, time)| Entry { command: c.to_string(), time: *time, shell: Shell::Zsh }).collect()
    }

    fn record(command: &str, cwd: &str, exit: i32, time: i64) -> Record {
        Record { command: command.into(), cwd: cwd.into(), exit: Some(exit), time }
    }

    fn plain(commands: &[&str]) -> Vec<Command> {
        combine(Vec::new(), shell(&commands.iter().map(|c| (*c, None)).collect::<Vec<_>>()), LIMIT)
    }

    fn names(commands: &[Command]) -> Vec<&str> {
        commands.iter().map(|c| c.command.as_str()).collect()
    }

    #[test]
    fn combine_dedupes_and_keeps_record_details() {
        let records =
            vec![record("make test", "/src", 1, 100), record("ls", "/src", 0, 90), record("make test", "/x", 0, 50)];
        let entries = shell(&[("git push", Some(120)), ("make test", Some(110)), ("ls", Some(10)), ("vim", None)]);
        let all = combine(records, entries, LIMIT);
        assert_eq!(names(&all), ["git push", "make test", "ls", "vim"]);
        let make = &all[1];
        assert_eq!((make.cwd.as_str(), make.exit, make.time), ("/src", Some(1), Some(110)));
        assert_eq!(make.shell, Some(Shell::Zsh));
        assert_eq!(all[2].time, Some(90), "a newer record wins over an older shell time");
        assert_eq!(all[0].cwd, "");
        assert_eq!(combine(Vec::new(), shell(&[("a", None), ("b", None), ("c", None)]), 2).len(), 2);
    }

    #[test]
    fn current_folder_leads_and_shows_status() {
        let theme = Theme::default();
        let all =
            combine(vec![record("ok", "/src", 0, 50), record("bad", "/other", 2, 60)], shell(&[("old", None)]), LIMIT);
        let items = entries(&all, "/src/", 100, "/home", &theme);
        let hits = picker::filter(&items, "", None);
        let order: Vec<&str> = hits.iter().map(|h| items[h.item].title.as_str()).collect();
        assert_eq!(order, ["ok", "bad", "old"]);
        assert_eq!(items[0].section, HERE);
        assert_eq!(items[0].icon, Some(Icon::CircleCheck));
        assert_eq!(items[1].icon, Some(Icon::CircleX));
        assert_eq!(items[2].icon, Some(Icon::Terminal));
        assert_eq!(items[2].subtitle, "zsh");
        assert_eq!(items[1].detail, "now");
    }

    #[test]
    fn query_prefers_the_current_folder() {
        let theme = Theme::default();
        let all = combine(vec![record("make", "/a", 0, 100), record("make ", "/src", 0, 50)], Vec::new(), LIMIT);
        let items = entries(&all, "/src", 100, "", &theme);
        let hits = picker::filter(&items, "make", None);
        assert_eq!(items[hits[0].item].subtitle, "/src");
    }

    #[test]
    fn tilde_shortens_home() {
        assert_eq!(tilde("/Users/me/src", "/Users/me"), "~/src");
        assert_eq!(tilde("/Users/me", "/Users/me"), "~");
        assert_eq!(tilde("/Users/meg", "/Users/me"), "/Users/meg");
        assert_eq!(tilde("/x", ""), "/x");
    }

    #[test]
    fn preview_lists_the_details() {
        let c = Command {
            command: "make".into(),
            time: Some(40),
            cwd: "/h/src".into(),
            exit: Some(2),
            shell: Some(Shell::Fish),
        };
        assert_eq!(preview(&c, 100, "/h"), "make\n\n~/src  \u{b7}  exit 2  \u{b7}  1m ago  \u{b7}  fish");
        let c = Command { time: Some(99), ..c };
        assert!(preview(&c, 100, "/h").contains("just now"));
    }

    #[test]
    fn relative_times() {
        assert_eq!(relative_time(1000, 990), "now");
        assert_eq!(relative_time(10_000, 10_000 - 300), "5m");
        assert_eq!(relative_time(100_000, 100_000 - 7_200), "2h");
        assert_eq!(relative_time(1_000_000, 1_000_000 - 3 * 86_400), "3d");
        assert_eq!(relative_time(10_000_000, 10_000_000 - 21 * 86_400), "3w");
        assert_eq!(relative_time(0, 100), "now", "future times clamp");
    }

    fn frame(window: &mut HistoryWindow, host: &mut RecordingHost, events: Vec<egui::Event>) -> bool {
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let ctx = boo_plugin::style::context();
        let mut open = true;
        let mut cx = PluginContext::new("windows", &terminal, &theme, host);
        let input = egui::RawInput { events, ..Default::default() };
        crate::style::test_pass(&ctx, input, |ctx| window.show(ctx, &mut open, &mut cx));
        open
    }

    fn key(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn loaded(commands: &[&str]) -> HistoryWindow {
        let mut window = HistoryWindow::default();
        window.set_commands(plain(commands));
        window
    }

    #[test]
    fn enter_inserts_the_selected_command() {
        let mut host = RecordingHost::new();
        let mut window = loaded(&["ls", "make test"]);
        let open =
            frame(&mut window, &mut host, vec![key(Key::ArrowDown, Modifiers::NONE), key(Key::Enter, Modifiers::NONE)]);
        assert!(!open);
        assert_eq!(host.calls_to("control send_text"), vec![r#"control send_text {"text":"make test"}"#]);
    }

    #[test]
    fn primary_enter_runs_it() {
        let mut host = RecordingHost::new();
        let mut window = loaded(&["ls"]);
        frame(&mut window, &mut host, vec![key(Key::Enter, Modifiers::COMMAND)]);
        assert_eq!(host.calls_to("control send_text"), vec![r#"control send_text {"text":"ls\r"}"#]);
    }

    #[test]
    fn ctrl_r_moves_to_older() {
        let mut host = RecordingHost::new();
        let mut window = loaded(&["a", "b", "c"]);
        frame(&mut window, &mut host, vec![key(Key::R, Modifiers::CTRL), key(Key::R, Modifiers::CTRL)]);
        assert_eq!(window.picker.selection(), 2);
        frame(&mut window, &mut host, vec![key(Key::S, Modifiers::CTRL)]);
        assert_eq!(window.picker.selection(), 1);
        assert!(host.calls.is_empty());
    }

    #[test]
    fn tab_toggles_the_preview() {
        let mut host = RecordingHost::new();
        let mut window = loaded(&["ls -la"]);
        frame(&mut window, &mut host, vec![key(Key::Tab, Modifiers::NONE)]);
        assert_eq!(window.picker.preview.as_deref(), Some("ls -la\n\nzsh"));
        frame(&mut window, &mut host, vec![key(Key::Tab, Modifiers::NONE)]);
        assert_eq!(window.picker.preview, None);
    }
}
