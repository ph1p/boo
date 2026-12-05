//! The Shortcuts page: effective shortcuts (default plus the user's
//! `shortcutOverrides`), conflicts, and the recorder cell that captures a
//! chord. The logic is pure; only [`record_cell`] and [`capture`] draw or
//! read input.
//!
//! `shortcutOverrides` is a JSON object `{command id: spec}`. A missing key
//! means the default, an empty string means unbound. Every command id
//! honours an override: `app.` ones through the keymap, plugin ones when the
//! host matches their key.

use std::collections::{BTreeMap, HashMap};

use boo_plugin::egui::{self, Event, Key, Modifiers, Sense};
use boo_plugin::serde_json::{Map, Value};
use boo_plugin::style::{Radius, Space, Type};
use boo_plugin::{Command, Host, Shortcut, Theme};

/// The app setting that holds the overrides.
pub const SETTING: &str = "shortcutOverrides";

/// Command id to spec; an empty spec unbinds.
pub type Overrides = BTreeMap<String, String>;

/// What a cell shows for no shortcut.
pub const NOT_SET: &str = "Not set";

/// The overrides in `value`; entries that are not strings are dropped.
pub fn parse_overrides(value: Option<&Value>) -> Overrides {
    let Some(Value::Object(map)) = value else { return Overrides::new() };
    map.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()
}

/// `overrides` as the stored JSON object.
pub fn overrides_value(overrides: &Overrides) -> Value {
    Value::Object(overrides.iter().map(|(k, v)| (k.clone(), Value::from(v.as_str()))).collect::<Map<_, _>>())
}

/// The stored overrides.
pub fn read_overrides(host: &dyn Host) -> Overrides {
    parse_overrides(host.app_setting(SETTING).as_ref())
}

/// Stores `overrides`; an empty set clears the setting's contents.
pub fn write_overrides(host: &mut dyn Host, overrides: &Overrides) {
    host.set_app_setting(SETTING, overrides_value(overrides));
}

/// One command on the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    /// `Menu \u{25B8} Title`, or just the title.
    pub title: String,
    menu: String,
    /// The shortcut the command ships with.
    pub default: Option<String>,
    /// The shortcut in force: the override, else the default.
    pub spec: Option<String>,
    /// An override is stored.
    pub modified: bool,
}

/// Every app command (bound or not) and every other command that has a
/// shortcut or an override, sorted by menu (palette-only last), then title.
pub fn entries(commands: &[Command], overrides: &Overrides) -> Vec<Entry> {
    let mut out: Vec<Entry> = commands
        .iter()
        .filter_map(|c| {
            let over = overrides.get(&c.id);
            if !c.id.starts_with("app.") && c.shortcut.is_none() && over.is_none() {
                return None;
            }
            let default = c.shortcut.clone();
            let spec = match over {
                Some(s) if s.is_empty() => None,
                Some(s) => Some(s.clone()),
                None => default.clone(),
            };
            let menu = c.menu.clone().unwrap_or_default();
            let title = if menu.is_empty() { c.title.clone() } else { format!("{menu} \u{25B8} {}", c.title) };
            Some(Entry { id: c.id.clone(), title, menu, default, spec, modified: over.is_some() })
        })
        .collect();
    out.sort_by(|a, b| (a.menu.is_empty(), &a.menu, &a.title).cmp(&(b.menu.is_empty(), &b.menu, &b.title)));
    out
}

/// A spec as shown: `\u{2318}D` on macOS, `Ctrl+Shift+D` elsewhere. An
/// unparsable spec shows as written.
pub fn label(spec: &str, mac: bool) -> String {
    Shortcut::parse(spec).map_or_else(|| spec.to_string(), |s| s.label(mac))
}

/// The label of an entry's shortcut; [`NOT_SET`] when unbound.
pub fn entry_label(entry: &Entry, mac: bool) -> String {
    entry.spec.as_deref().map_or_else(|| NOT_SET.to_string(), |s| label(s, mac))
}

/// Whether `entry` matches the lowercase `query` by title or label.
pub fn matches(entry: &Entry, query: &str, mac: bool) -> bool {
    query.is_empty()
        || entry.title.to_lowercase().contains(query)
        || entry.spec.is_some() && entry_label(entry, mac).to_lowercase().contains(query)
}

/// Two specs are the same chord when they render the same (`Primary` on a
/// non-mac platform is Ctrl+Shift).
fn same_chord(a: &str, b: &str, mac: bool) -> bool {
    match (Shortcut::parse(a), Shortcut::parse(b)) {
        (Some(a), Some(b)) => a.label(mac) == b.label(mac),
        _ => a == b,
    }
}

/// For each command whose effective shortcut another command also has, the
/// titles of those others, by command id.
pub fn conflicts(entries: &[Entry], mac: bool) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (i, a) in entries.iter().enumerate() {
        let Some(spec_a) = a.spec.as_deref() else { continue };
        for (j, b) in entries.iter().enumerate() {
            let Some(spec_b) = b.spec.as_deref() else { continue };
            if i != j && same_chord(spec_a, spec_b, mac) {
                out.entry(a.id.clone()).or_default().push(b.title.clone());
            }
        }
    }
    out
}

/// The warning line of a conflicted row.
pub fn conflict_line(others: &[String]) -> String {
    format!("Also used by {}", others.join(", "))
}

/// Applies the user's choice for command `id` to `overrides`: `Some(spec)`
/// binds it, `None` unbinds it. Choosing the default removes the key; so
/// does unbinding a command that has no default.
pub fn apply_override(overrides: &mut Overrides, id: &str, default: Option<&str>, chosen: Option<&str>, mac: bool) {
    match (chosen, default) {
        (Some(spec), Some(d)) if same_chord(spec, d, mac) => {
            overrides.remove(id);
        }
        (Some(spec), _) => {
            overrides.insert(id.to_string(), spec.to_string());
        }
        (None, Some(_)) => {
            overrides.insert(id.to_string(), String::new());
        }
        (None, None) => {
            overrides.remove(id);
        }
    }
}

/// Which chords the recorder accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// An in-app command shortcut, `Primary+Shift+P`. Needs a modifier or a
    /// function key, so typing in the terminal keeps working.
    Command,
    /// A system-wide hotkey in the `cmd+shift+t` syntax. Needs a modifier.
    Hotkey,
}

/// What a key press means to the recorder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Capture {
    Cancel,
    Unbind,
    Chord(String),
    /// The chord cannot be used; the text says why. Recording goes on.
    Rejected(String),
}

/// Keys QWERTZ moves (US `[ ] \ ; ' ` / = -`): recorded by position.
fn moved_on_qwertz(key: Key) -> bool {
    matches!(
        key,
        Key::OpenBracket
            | Key::CloseBracket
            | Key::Backslash
            | Key::Semicolon
            | Key::Quote
            | Key::Backtick
            | Key::Slash
            | Key::Equals
            | Key::Minus
    )
}

fn is_digit(key: Key) -> bool {
    matches!(
        key,
        Key::Num0
            | Key::Num1
            | Key::Num2
            | Key::Num3
            | Key::Num4
            | Key::Num5
            | Key::Num6
            | Key::Num7
            | Key::Num8
            | Key::Num9
    )
}

/// The key to record: the physical one for digits and keys QWERTZ moves,
/// else the one the layout produced.
fn recorded_key(key: Key, physical: Option<Key>) -> Key {
    match physical {
        Some(p) if moved_on_qwertz(p) || is_digit(p) => p,
        _ => key,
    }
}

fn is_function_key(key: Key) -> bool {
    key.name().strip_prefix('F').is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

fn has_modifier(mods: Modifiers) -> bool {
    mods.mac_cmd || mods.ctrl || mods.alt || mods.shift
}

/// The command spec for a key press, like boo-gui's `keymap::spec_from_event`:
/// Cmd is `Primary` on macOS, Ctrl+Shift is `Primary` elsewhere.
pub fn spec_from_event(key: Key, physical: Option<Key>, mods: Modifiers, mac: bool) -> Option<String> {
    let key = recorded_key(key, physical);
    let (primary, ctrl, shift) = if mac {
        (mods.mac_cmd, mods.ctrl, mods.shift)
    } else if mods.ctrl && mods.shift && !mods.mac_cmd {
        (true, false, false)
    } else {
        (false, mods.ctrl, mods.shift)
    };
    let mut parts: Vec<&str> = Vec::new();
    if primary {
        parts.push("Primary");
    }
    if ctrl {
        parts.push("Ctrl");
    }
    if mods.alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    parts.push(key.name());
    let spec = parts.join("+");
    Shortcut::parse(&spec).map(|_| spec)
}

/// The token a hotkey spec uses for `key` (`space`, `t`, `1`, `f5`, `` ` ``).
fn hotkey_token(key: Key) -> Option<String> {
    let name = key.name();
    let token = match key {
        Key::Space => "space".to_string(),
        Key::Tab => "tab".to_string(),
        Key::Enter => "return".to_string(),
        Key::Escape => "escape".to_string(),
        Key::Backtick => "`".to_string(),
        Key::Minus => "-".to_string(),
        Key::Equals => "=".to_string(),
        Key::OpenBracket => "[".to_string(),
        Key::CloseBracket => "]".to_string(),
        Key::Semicolon => ";".to_string(),
        Key::Quote => "'".to_string(),
        Key::Comma => ",".to_string(),
        Key::Period => ".".to_string(),
        Key::Slash => "/".to_string(),
        Key::Backslash => "\\".to_string(),
        _ if is_digit(key) => name.trim_start_matches("Num").to_string(),
        _ if is_function_key(key) => name.to_ascii_lowercase(),
        _ if name.len() == 1 && name.chars().all(|c| c.is_ascii_alphabetic()) => name.to_ascii_lowercase(),
        _ => return None,
    };
    Some(token)
}

/// The hotkey spec for a key press: `cmd+shift+t`, `opt+space`. A hotkey
/// needs a modifier; `None` without one or for a key it cannot name.
pub fn hotkey_from_event(key: Key, physical: Option<Key>, mods: Modifiers) -> Option<String> {
    if !has_modifier(mods) {
        return None;
    }
    let token = hotkey_token(recorded_key(key, physical))?;
    let mut parts: Vec<&str> = Vec::new();
    if mods.mac_cmd {
        parts.push("cmd");
    }
    if mods.ctrl {
        parts.push("ctrl");
    }
    if mods.alt {
        parts.push("opt");
    }
    if mods.shift {
        parts.push("shift");
    }
    let mut spec = parts.join("+");
    spec.push('+');
    spec.push_str(&token);
    Some(spec)
}

/// A hotkey spec as shown: `\u{2325}Space` on macOS, `Alt+Space` elsewhere.
/// An unrecognised modifier leaves the text as written.
pub fn hotkey_label(spec: &str, mac: bool) -> String {
    let tokens: Vec<String> = spec.split('+').map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect();
    let Some((key, mods)) = tokens.split_last() else { return spec.to_string() };
    let (mut cmd, mut ctrl, mut alt, mut shift) = (false, false, false, false);
    for m in mods {
        match m.as_str() {
            "cmd" | "command" | "\u{2318}" => cmd = true,
            "ctrl" | "control" | "\u{2303}" => ctrl = true,
            "opt" | "option" | "alt" | "\u{2325}" => alt = true,
            "shift" | "\u{21e7}" => shift = true,
            _ => return spec.to_string(),
        }
    }
    let mut key_text = key.clone();
    if key_text.chars().count() > 1 || key_text.chars().all(|c| c.is_ascii_alphabetic()) {
        key_text = key_text[..1].to_uppercase() + &key_text[1..];
    }
    if mac {
        let glyphs = [(ctrl, "\u{2303}"), (alt, "\u{2325}"), (shift, "\u{21E7}"), (cmd, "\u{2318}")];
        let mut s: String = glyphs.iter().filter(|(on, _)| *on).map(|(_, g)| *g).collect();
        s.push_str(&key_text);
        return s;
    }
    let names = [(cmd, "Win"), (ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift")];
    let mut parts: Vec<&str> = names.iter().filter(|(on, _)| *on).map(|(_, n)| *n).collect();
    parts.push(&key_text);
    parts.join("+")
}

/// What one key press means under `rule`.
pub fn classify(key: Key, physical: Option<Key>, mods: Modifiers, mac: bool, rule: Rule) -> Capture {
    if !has_modifier(mods) {
        match key {
            Key::Escape => return Capture::Cancel,
            Key::Backspace | Key::Delete => return Capture::Unbind,
            _ => {}
        }
    }
    match rule {
        Rule::Command => {
            let bare_ok = is_function_key(key);
            if !has_modifier(mods) && !bare_ok {
                return Capture::Rejected("Hold a modifier key with it (Cmd, Ctrl, Alt or Shift)".into());
            }
            match spec_from_event(key, physical, mods, mac) {
                Some(spec) => Capture::Chord(spec),
                None => Capture::Rejected("That key cannot be a shortcut".into()),
            }
        }
        Rule::Hotkey => {
            if !has_modifier(mods) {
                return Capture::Rejected("A global hotkey needs a modifier key (Cmd, Ctrl, Opt or Shift)".into());
            }
            match hotkey_from_event(key, physical, mods) {
                Some(spec) => Capture::Chord(spec),
                None => Capture::Rejected("That key cannot be a global hotkey".into()),
            }
        }
    }
}

/// The first key press this frame, as the recorder reads it. Every key and
/// text event is consumed, so nothing else in the app sees the keys.
pub fn capture(ui: &mut egui::Ui, mac: bool, rule: Rule) -> Option<Capture> {
    ui.input_mut(|i| {
        let mut found = None;
        for event in &i.events {
            if let Event::Key { key, physical_key, pressed: true, modifiers, .. } = event {
                found = Some(classify(*key, *physical_key, *modifiers, mac, rule));
                break;
            }
        }
        i.events.retain(|e| !matches!(e, Event::Key { .. } | Event::Text(_)));
        found
    })
}

/// The cell being recorded and the reason its last chord was rejected. One
/// cell records at a time, so this is process-wide rather than per `Ui`.
#[derive(Default)]
struct Recording {
    key: Option<String>,
    error: Option<String>,
}

static RECORDING: std::sync::Mutex<Recording> = std::sync::Mutex::new(Recording { key: None, error: None });

fn state() -> std::sync::MutexGuard<'static, Recording> {
    RECORDING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the cell `key` is recording.
pub fn is_recording(key: &str) -> bool {
    state().key.as_deref() == Some(key)
}

/// Why the last chord for cell `key` was rejected, while it records.
pub fn problem(key: &str) -> Option<String> {
    let s = state();
    if s.key.as_deref() == Some(key) {
        s.error.clone()
    } else {
        None
    }
}

fn start_recording(key: &str) {
    *state() = Recording { key: Some(key.to_string()), error: None };
}

fn stop_recording() {
    *state() = Recording::default();
}

/// The recorder cell: a key cap that records on click. `label` is what it
/// shows while idle. Returns [`Capture::Chord`] or [`Capture::Unbind`] when
/// the user picked one; Escape, a click elsewhere and a rejected chord are
/// handled here.
pub fn record_cell(ui: &mut egui::Ui, theme: &Theme, key: &str, label: &str, rule: Rule, mac: bool) -> Option<Capture> {
    let ctx = ui.ctx().clone();
    let recording = is_recording(key);
    let shown = if recording { "Press shortcut\u{2026}" } else { label };
    let unset = !recording && label == NOT_SET;
    let font = Type::MonoBody.font();
    let color = if recording {
        theme.accent
    } else if unset {
        theme.text_tertiary
    } else {
        theme.foreground
    };
    let galley = ui.painter().layout_no_wrap(shown.to_string(), font, color);
    let pad = egui::vec2(Space::SM, Space::XXS);
    let min_width = 84.0;
    let size = egui::vec2((galley.size().x + 2.0 * pad.x).max(min_width), galley.size().y + 2.0 * pad.y);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let stroke_color = if recording { theme.accent } else { theme.border };
        let fill = if response.hovered() && !recording { theme.hover_fill } else { theme.highlight };
        let radius = Radius::corners(Radius::SM);
        ui.painter().rect_filled(rect, radius, fill);
        ui.painter().rect_stroke(rect, radius, egui::Stroke::new(1.0, stroke_color), egui::StrokeKind::Inside);
        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    }
    if response.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let response = response.on_hover_text(if recording {
        "Esc cancels, Backspace removes the shortcut"
    } else {
        "Click to record a shortcut"
    });
    if response.clicked() {
        if recording {
            stop_recording();
        } else {
            start_recording(key);
        }
        return None;
    }
    if !recording {
        return None;
    }
    if ui.input(|i| i.pointer.any_pressed()) && !response.contains_pointer() {
        stop_recording();
        return None;
    }
    match capture(ui, mac, rule)? {
        Capture::Cancel => {
            stop_recording();
            None
        }
        Capture::Rejected(msg) => {
            state().error = Some(msg);
            ctx.request_repaint();
            None
        }
        done => {
            stop_recording();
            Some(done)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::json;

    fn cmd() -> Modifiers {
        Modifiers { mac_cmd: true, command: true, ..Modifiers::NONE }
    }

    fn cmd_shift() -> Modifiers {
        Modifiers { mac_cmd: true, command: true, shift: true, ..Modifiers::NONE }
    }

    fn ctrl_shift() -> Modifiers {
        Modifiers { ctrl: true, command: true, shift: true, ..Modifiers::NONE }
    }

    fn alt() -> Modifiers {
        Modifiers { alt: true, ..Modifiers::NONE }
    }

    fn sample() -> Vec<Command> {
        vec![
            Command::new("app.split", "Split Right").menu("Pane").shortcut("Primary+D"),
            Command::new("app.close", "Close Pane").menu("Pane").shortcut("Primary+W"),
            Command::new("app.zoom", "Zoom"),
            Command::new("git.refresh", "Refresh").menu("Git").shortcut("Primary+R"),
            Command::new("git.palette", "Palette only"),
        ]
    }

    #[test]
    fn entries_sort_by_menu_and_include_unbound_app_commands() {
        let rows = entries(&sample(), &Overrides::new());
        let titles: Vec<_> = rows.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["Git \u{25B8} Refresh", "Pane \u{25B8} Close Pane", "Pane \u{25B8} Split Right", "Zoom"]
        );
        let zoom = rows.iter().find(|e| e.id == "app.zoom").unwrap();
        assert_eq!(zoom.spec, None);
        assert_eq!(entry_label(zoom, true), NOT_SET);
    }

    #[test]
    fn overrides_replace_unbind_and_fall_back() {
        let mut o = Overrides::new();
        o.insert("app.split".into(), "Primary+Shift+D".into());
        o.insert("app.close".into(), String::new());
        o.insert("git.refresh".into(), "Primary+Q".into());
        let rows = entries(&sample(), &o);
        let by = |id: &str| rows.iter().find(|e| e.id == id).unwrap().clone();
        assert_eq!(by("app.split").spec.as_deref(), Some("Primary+Shift+D"));
        assert!(by("app.split").modified);
        assert_eq!(by("app.close").spec, None);
        assert!(by("app.close").modified);
        // Plugin commands honour an override too.
        assert_eq!(by("git.refresh").spec.as_deref(), Some("Primary+Q"));
        assert!(by("git.refresh").modified);

        // An unbound plugin command shows once it has an override.
        let mut o = Overrides::new();
        o.insert("git.palette".into(), "Primary+J".into());
        let rows = entries(&sample(), &o);
        let palette = rows.iter().find(|e| e.id == "git.palette").unwrap();
        assert_eq!(palette.spec.as_deref(), Some("Primary+J"));
    }

    #[test]
    fn labels_follow_the_platform() {
        assert_eq!(label("Primary+Shift+P", true), "\u{21E7}\u{2318}P");
        assert_eq!(label("Primary+Shift+P", false), "Ctrl+Shift+P");
        assert_eq!(label("nonsense", true), "nonsense");
    }

    #[test]
    fn search_matches_title_and_label() {
        let rows = entries(&sample(), &Overrides::new());
        let split = rows.iter().find(|e| e.id == "app.split").unwrap();
        assert!(matches(split, "split", true));
        assert!(matches(split, "\u{2318}d", true));
        assert!(!matches(split, "zoom", true));
        let zoom = rows.iter().find(|e| e.id == "app.zoom").unwrap();
        assert!(!matches(zoom, "not set", true), "an unbound row has no label to match");
        assert!(matches(zoom, "", true));
    }

    #[test]
    fn same_effective_spec_is_a_conflict_naming_the_other() {
        let mut o = Overrides::new();
        o.insert("app.zoom".into(), "Primary+D".into());
        let rows = entries(&sample(), &o);
        let c = conflicts(&rows, true);
        assert_eq!(c["app.zoom"], vec!["Pane \u{25B8} Split Right".to_string()]);
        assert_eq!(c["app.split"], vec!["Zoom".to_string()]);
        assert!(!c.contains_key("app.close"));
        assert_eq!(conflict_line(&c["app.split"]), "Also used by Zoom");
    }

    #[test]
    fn conflicts_ignore_spelling_and_unbound() {
        let commands = vec![
            Command::new("app.a", "A").shortcut("Primary+Shift+K"),
            Command::new("app.b", "B"),
            Command::new("app.c", "C"),
        ];
        let mut o = Overrides::new();
        o.insert("app.b".into(), "primary+shift+k".into());
        let rows = entries(&commands, &o);
        assert_eq!(conflicts(&rows, true).len(), 2);
        // Two unbound commands never conflict.
        assert!(conflicts(&entries(&commands[1..], &Overrides::new()), true).is_empty());
        // Primary is Ctrl+Shift away from macOS.
        let mut o = Overrides::new();
        o.insert("app.b".into(), "Ctrl+Shift+K".into());
        let rows = entries(&commands, &o);
        assert_eq!(conflicts(&rows, false).len(), 2);
        assert!(conflicts(&rows, true).is_empty());
    }

    #[test]
    fn apply_override_stores_clears_and_unbinds() {
        let mut o = Overrides::new();
        apply_override(&mut o, "app.split", Some("Primary+D"), Some("Primary+Shift+D"), true);
        assert_eq!(o["app.split"], "Primary+Shift+D");
        // Recording the default removes the key.
        apply_override(&mut o, "app.split", Some("Primary+D"), Some("Primary+D"), true);
        assert!(o.is_empty());
        apply_override(&mut o, "app.split", Some("Primary+D"), None, true);
        assert_eq!(o["app.split"], "");
        // Unbinding what has no default stores nothing.
        apply_override(&mut o, "app.zoom", None, None, true);
        assert!(!o.contains_key("app.zoom"));
        apply_override(&mut o, "app.zoom", None, Some("Primary+Z"), true);
        assert_eq!(o["app.zoom"], "Primary+Z");
    }

    #[test]
    fn overrides_round_trip_through_json() {
        let value = json!({"app.a": "Primary+A", "app.b": "", "app.c": 5});
        let o = parse_overrides(Some(&value));
        assert_eq!(o.len(), 2);
        assert_eq!(overrides_value(&o), json!({"app.a": "Primary+A", "app.b": ""}));
        assert!(parse_overrides(None).is_empty());
        assert!(parse_overrides(Some(&json!("x"))).is_empty());
    }

    #[test]
    fn specs_from_events_follow_the_platform() {
        assert_eq!(spec_from_event(Key::D, None, cmd_shift(), true).as_deref(), Some("Primary+Shift+D"));
        assert_eq!(spec_from_event(Key::D, None, ctrl_shift(), false).as_deref(), Some("Primary+D"));
        assert_eq!(spec_from_event(Key::D, None, alt(), false).as_deref(), Some("Alt+D"));
        assert_eq!(spec_from_event(Key::F5, None, Modifiers::NONE, true).as_deref(), Some("F5"));
    }

    #[test]
    fn qwertz_brackets_and_digits_record_by_position() {
        // Cmd+[ on a German layout: logical key is Ö-ish / none, physical is the bracket.
        assert_eq!(
            spec_from_event(Key::Num0, Some(Key::OpenBracket), cmd(), true).as_deref(),
            Some("Primary+OpenBracket")
        );
        assert_eq!(
            spec_from_event(Key::Plus, Some(Key::CloseBracket), cmd(), true).as_deref(),
            Some("Primary+CloseBracket")
        );
        assert_eq!(
            spec_from_event(Key::Backtick, Some(Key::Backtick), cmd(), true).as_deref(),
            Some("Primary+Backtick")
        );
        assert_eq!(spec_from_event(Key::OpenBracket, Some(Key::Num5), cmd(), true).as_deref(), Some("Primary+5"));
        // Without a physical key the logical one is all there is.
        assert_eq!(spec_from_event(Key::A, None, cmd(), true).as_deref(), Some("Primary+A"));
        // Every recorded spec parses.
        for key in [Key::OpenBracket, Key::CloseBracket, Key::Backtick, Key::Num5] {
            let spec = spec_from_event(Key::A, Some(key), cmd(), true).unwrap();
            assert!(Shortcut::parse(&spec).is_some(), "{spec}");
        }
    }

    #[test]
    fn classify_handles_control_keys() {
        let n = Modifiers::NONE;
        assert_eq!(classify(Key::Escape, None, n, true, Rule::Command), Capture::Cancel);
        assert_eq!(classify(Key::Backspace, None, n, true, Rule::Command), Capture::Unbind);
        assert_eq!(classify(Key::Delete, None, n, true, Rule::Hotkey), Capture::Unbind);
        // Cmd+Escape is a chord, not a cancel.
        assert_eq!(classify(Key::Escape, None, cmd(), true, Rule::Command), Capture::Chord("Primary+Escape".into()));
        assert!(matches!(classify(Key::A, None, n, true, Rule::Command), Capture::Rejected(_)));
        assert_eq!(classify(Key::F5, None, n, true, Rule::Command), Capture::Chord("F5".into()));
        assert_eq!(classify(Key::D, None, cmd(), true, Rule::Command), Capture::Chord("Primary+D".into()));
    }

    #[test]
    fn hotkeys_need_a_modifier() {
        let n = Modifiers::NONE;
        assert!(matches!(classify(Key::Space, None, n, true, Rule::Hotkey), Capture::Rejected(_)));
        assert!(matches!(classify(Key::F5, None, n, true, Rule::Hotkey), Capture::Rejected(_)));
        assert_eq!(classify(Key::Space, None, alt(), true, Rule::Hotkey), Capture::Chord("opt+space".into()));
        assert_eq!(classify(Key::T, None, cmd_shift(), true, Rule::Hotkey), Capture::Chord("cmd+shift+t".into()));
        assert_eq!(classify(Key::Num1, None, alt(), true, Rule::Hotkey), Capture::Chord("opt+1".into()));
        assert_eq!(classify(Key::F12, None, alt(), true, Rule::Hotkey), Capture::Chord("opt+f12".into()));
        assert_eq!(classify(Key::Num0, Some(Key::Backtick), alt(), true, Rule::Hotkey), Capture::Chord("opt+`".into()));
        assert!(matches!(classify(Key::ArrowUp, None, alt(), true, Rule::Hotkey), Capture::Rejected(_)));
    }

    #[test]
    fn hotkey_labels() {
        assert_eq!(hotkey_label("opt+space", true), "\u{2325}Space");
        assert_eq!(hotkey_label("cmd+shift+t", true), "\u{21E7}\u{2318}T");
        assert_eq!(hotkey_label("opt+space", false), "Alt+Space");
        assert_eq!(hotkey_label("ctrl+f12", false), "Ctrl+F12");
        assert_eq!(hotkey_label("weird+thing", true), "weird+thing");
    }
}
