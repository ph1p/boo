//! The one keymap: every shortcut the app answers to, built from the
//! command table (`app_commands`, the default keys per platform) and the
//! user's overrides (`shortcutOverrides` in the settings).
//!
//! Key presses (`keys::shortcut`, `chrome::input::resolve_key`), the native
//! menu accelerators and the key hint badges all read it, so a label is
//! always the key that works. It is rebuilt when the settings that shape it
//! change ([`sync`], once per frame and cheap when nothing changed) and read
//! through [`current`].
//!
//! Matching rules:
//! - Modifiers match exactly. Cmd+D and Cmd+Shift+D are two keys, and a
//!   shifted chord never fires the unshifted action.
//! - `Primary` is Cmd on macOS and Ctrl+Shift elsewhere; plain Ctrl stays
//!   with the shell.
//! - Keys QWERTZ moves (`[ ] \ ; ' ` and friends) match by their US position
//!   only, never by the character typed, so AltGr+8 (`[`) is not a shortcut.
//! - Digits match by their US position too, so layouts whose digit row needs
//!   Shift (AZERTY) still work.
//! - The font keys keep `keys::font_shortcut`'s layout handling.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use boo_plugin::Shortcut;
use eframe::egui::{Key, Modifiers};

use crate::app_commands::{self, Row};
use crate::core::GuiCore;
use crate::keys::{font_shortcut, Action};

/// Everything the keymap depends on. Two equal configs build the same keymap.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// Whether Primary is Cmd (macOS) rather than Ctrl+Shift.
    pub mac: bool,
    /// `digitKeysSelect` is `tab`: Cmd+1..9 selects tabs, Cmd+Shift+1..9 workspaces.
    pub digits_tab: bool,
    /// `digitKeysSelect` is `auto`: the app picks the level per context
    /// (`crate::digits`).
    pub smart_digits: bool,
    /// `bookmarkDigitShortcuts`: Ctrl+1..9 jumps to bookmarks (macOS).
    pub bookmark_digits: bool,
    /// `shortcutOverrides`: command id to spec; an empty spec unbinds.
    pub overrides: BTreeMap<String, String>,
    /// The plugins' commands, as the plugin host lists them (see [`sync`]).
    pub plugin_commands: Vec<PluginCommand>,
}

/// A plugin command as the keymap sees it: what it needs to bind, list and
/// check it. The override rule is [`effective_spec`], applied once, here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginCommand {
    pub id: String,
    pub title: String,
    /// The menu it is listed under; empty when it has none.
    pub menu: String,
    /// The shortcut the plugin declares; empty when none.
    pub declared: String,
}

impl PluginCommand {
    fn of(command: &boo_plugin::Command) -> Self {
        PluginCommand {
            id: command.id.clone(),
            title: command.title.clone(),
            menu: command.menu.clone().unwrap_or_default(),
            declared: command.shortcut.clone().unwrap_or_default(),
        }
    }
}

/// The spec command `id` runs on: its override (empty unbinds) else the one it
/// declares. `app.*` commands keep their declared spec here; the keymap's
/// app rows own their overrides.
pub fn effective_spec<'a>(id: &str, declared: Option<&'a str>, over: Option<&'a str>) -> Option<&'a str> {
    match over {
        Some(spec) if !id.starts_with("app.") => (!spec.is_empty()).then_some(spec),
        _ => declared,
    }
}

impl Config {
    /// The defaults for a platform: no overrides, workspaces on the digits.
    pub fn defaults(mac: bool) -> Self {
        Config {
            mac,
            digits_tab: false,
            smart_digits: true,
            bookmark_digits: true,
            overrides: BTreeMap::new(),
            plugin_commands: Vec::new(),
        }
    }

    /// The config the settings describe, for this platform.
    pub fn from_settings(s: &boo_core::settings::AppSettings<boo_core::settings::MemoryStore>) -> Self {
        Config {
            mac: cfg!(target_os = "macos"),
            digits_tab: s.digit_keys_select() == boo_core::settings::DigitKeysSelect::Tab,
            smart_digits: s.digit_keys_select() == boo_core::settings::DigitKeysSelect::Auto,
            bookmark_digits: s.bookmark_digit_shortcuts(),
            overrides: s.shortcut_overrides(),
            plugin_commands: Vec::new(),
        }
    }
}

/// How a chord's key is compared with an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Via {
    /// By the key the layout produced: letters, arrows, Page keys, F keys.
    Logical,
    /// By the digit's US position, falling back to the key.
    Digit,
    /// By the US position only: keys QWERTZ moves.
    Physical,
    /// The default font keys, answered by [`font_shortcut`].
    Font,
}

/// A key and the exact modifiers that press it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Chord {
    cmd: bool,
    ctrl: bool,
    shift: bool,
    alt: bool,
    key: Key,
    via: Via,
}

impl Chord {
    fn of(shortcut: &Shortcut, mac: bool, via: Via) -> Chord {
        let (cmd, ctrl, shift) = match (shortcut.primary, mac) {
            (true, true) => (true, false, false),
            (true, false) => (false, true, true),
            (false, _) => (false, false, false),
        };
        Chord {
            cmd,
            ctrl: ctrl || shortcut.ctrl,
            shift: shift || shortcut.shift,
            alt: shortcut.alt,
            key: shortcut.key,
            via,
        }
    }

    /// The same keys, whatever [`Via`] matches them.
    fn same_keys(&self, other: &Chord) -> bool {
        (self.cmd, self.ctrl, self.shift, self.alt, self.key)
            == (other.cmd, other.ctrl, other.shift, other.alt, other.key)
    }

    fn matches(&self, key: Key, physical: Option<Key>, mods: Modifiers) -> bool {
        if mods.mac_cmd != self.cmd || mods.ctrl != self.ctrl || mods.shift != self.shift || mods.alt != self.alt {
            return false;
        }
        match self.via {
            Via::Logical | Via::Font => key == self.key,
            Via::Physical => physical == Some(self.key),
            Via::Digit => digit_of(physical).or_else(|| digit_of(Some(key))) == Some(self.key),
        }
    }
}

fn digit_of(key: Option<Key>) -> Option<Key> {
    key.filter(|k| {
        matches!(
            k,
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
    })
}

/// Keys a German (QWERTZ) layout moves: US `[ ] \ ; ' ` / = -`. A shortcut on
/// one is matched by position, never by the character.
pub fn moved_on_qwertz(key: Key) -> bool {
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

fn via_of(key: Key) -> Via {
    if digit_of(Some(key)).is_some() {
        Via::Digit
    } else if moved_on_qwertz(key) {
        Via::Physical
    } else {
        Via::Logical
    }
}

/// One bound chord of a command.
#[derive(Clone, Debug)]
struct Binding {
    id: &'static str,
    /// None for a plugin command: the plugin host runs it.
    action: Option<Action>,
    chord: Chord,
    /// The spec this chord came from.
    spec: String,
}

/// One command as the shortcuts settings list it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The command id (`app.split_right`).
    pub id: &'static str,
    /// The command's title.
    pub title: &'static str,
    /// The menu group the command is listed under (`File`, `Terminal`...).
    pub menu: &'static str,
    /// The shortcut spec it has without an override; empty when none.
    pub default_spec: String,
    /// The shortcut spec it has now; empty when unbound.
    pub spec: String,
}

/// The keymap for one [`Config`].
#[derive(Clone, Debug)]
pub struct Keymap {
    config: Config,
    bindings: Vec<Binding>,
    /// Each command's own spec (empty when unbound), by id.
    specs: HashMap<&'static str, String>,
    /// Whether any default font key is bound (see [`Via::Font`]).
    font: bool,
}

/// The default spec of `row` under `config`: the digit rows swap when digits
/// select tabs, and the bookmark digits go when switched off.
fn effective_default(row: &Row, config: &Config) -> &'static str {
    let rows = app_commands::rows();
    let swap = |other: fn(u8) -> Action, n: u8| {
        rows.iter().find(|r| r.action == other(n)).map_or("", |r| r.default_spec(config.mac))
    };
    match row.action {
        Action::SwitchWorkspace(n) if config.digits_tab => swap(Action::SelectTab, n),
        Action::SelectTab(n) if config.digits_tab => swap(Action::SwitchWorkspace, n),
        Action::JumpToBookmark(_) if !config.bookmark_digits => "",
        _ => row.default_spec(config.mac),
    }
}

impl Keymap {
    /// Builds the keymap: each command's default, replaced by its override
    /// when it has one. An empty override unbinds. An override that is not a
    /// spec, or names no command, is ignored.
    pub fn build(config: &Config) -> Keymap {
        let mut bindings = Vec::new();
        let mut specs = HashMap::new();
        let mut font = false;
        for row in app_commands::rows() {
            let default = effective_default(row, config);
            let overridden = config
                .overrides
                .get(row.id)
                .map(String::as_str)
                .filter(|spec| spec.is_empty() || parse_spec(spec).is_some());
            let spec = overridden.unwrap_or(default);
            specs.insert(row.id, spec.to_string());
            let is_font = matches!(row.action, Action::FontBigger | Action::FontSmaller | Action::FontReset);
            let mut add = |spec: &str, via: Option<Via>| {
                let Some(shortcut) = parse_spec(spec) else { return };
                let via = via.unwrap_or_else(|| via_of(shortcut.key));
                bindings.push(Binding {
                    id: row.id,
                    action: Some(row.action),
                    chord: Chord::of(&shortcut, config.mac, via),
                    spec: spec.to_string(),
                });
            };
            if !spec.is_empty() {
                let default_font = is_font && overridden.is_none();
                font |= default_font;
                add(spec, default_font.then_some(Via::Font));
            }
            if overridden.is_none() {
                for alias in app_commands::aliases(row.id, config.mac) {
                    add(alias, None);
                }
            }
        }
        // Plugin commands bind after the app's: on a shared key the app wins.
        for command in &config.plugin_commands {
            if app_commands::action(&command.id).is_some() {
                continue;
            }
            let declared = Some(command.declared.as_str()).filter(|s| !s.is_empty());
            let over = config.overrides.get(&command.id).map(String::as_str);
            let spec = effective_spec(&command.id, declared, over).unwrap_or_default();
            let id = intern(&command.id);
            specs.insert(id, spec.to_string());
            if let Some(shortcut) = parse_spec(spec) {
                let chord = Chord::of(&shortcut, config.mac, via_of(shortcut.key));
                bindings.push(Binding { id, action: None, chord, spec: spec.to_string() });
            }
        }
        Keymap { config: config.clone(), bindings, specs, font }
    }

    /// The keymap with no overrides.
    pub fn defaults(mac: bool) -> Keymap {
        Keymap::build(&Config::defaults(mac))
    }

    /// The config this keymap was built from.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Whether Cmd+1..9 pick their level per context: `digitKeysSelect` is
    /// `auto` and no digit command has a key of the user's own.
    pub fn smart_digits(&self) -> bool {
        self.config.smart_digits
            && !app_commands::rows()
                .iter()
                .any(|row| is_digit_row(row.action) && self.config.overrides.contains_key(row.id))
    }

    /// The action a key press runs. `physical` is the key's US position when
    /// the event carries it; keys QWERTZ moves match only through it.
    pub fn resolve(&self, key: Key, physical: Option<Key>, mods: Modifiers) -> Option<Action> {
        if self.font {
            if let Some(action) = font_shortcut(key, physical, mods, self.config.mac) {
                if self.bindings.iter().any(|b| b.chord.via == Via::Font && b.action == Some(action)) {
                    return Some(action);
                }
            }
        }
        self.bindings
            .iter()
            .find(|b| b.action.is_some() && b.chord.via != Via::Font && b.chord.matches(key, physical, mods))
            .and_then(|b| b.action)
    }

    /// Command `id`'s own spec; empty when unbound, `None` for an unknown id.
    pub fn spec(&self, id: &str) -> Option<&str> {
        self.specs.get(id).map(String::as_str)
    }

    /// The spec of the command that runs `action`: its own, if it has one.
    pub fn spec_of_action(&self, action: Action) -> Option<&str> {
        let row = app_commands::rows().iter().find(|row| row.action == action)?;
        self.spec(row.id).filter(|spec| !spec.is_empty())
    }

    /// Every spec that runs `action`: its own first, then the extra chords.
    pub fn specs_of(&self, action: Action) -> Vec<&str> {
        self.bindings.iter().filter(|b| b.action == Some(action)).map(|b| b.spec.as_str()).collect()
    }

    /// The stored override for command `id`: `Some("")` is unbound, `None` no
    /// override. Covers plugin commands too.
    pub fn override_for(&self, id: &str) -> Option<&str> {
        self.config.overrides.get(id).map(String::as_str)
    }

    /// Every command with its default and current spec, in table order, for
    /// the shortcuts settings.
    pub fn entries(&self) -> Vec<Entry> {
        let app = app_commands::rows().iter().map(|row| Entry {
            id: row.id,
            title: row.title,
            menu: row.menu,
            default_spec: effective_default(row, &self.config).to_string(),
            spec: self.specs.get(row.id).cloned().unwrap_or_default(),
        });
        let plugins = self.config.plugin_commands.iter().filter(|c| app_commands::action(&c.id).is_none()).map(|c| {
            let id = intern(&c.id);
            Entry {
                id,
                title: intern(&c.title),
                menu: intern(if c.menu.is_empty() { "Plugins" } else { &c.menu }),
                default_spec: c.declared.clone(),
                spec: self.specs.get(id).cloned().unwrap_or_default(),
            }
        });
        app.chain(plugins).collect()
    }
}

fn is_digit_row(action: Action) -> bool {
    matches!(action, Action::SwitchWorkspace(_) | Action::SelectTab(_))
}

/// Chords two commands share: `(first id, second id, spec)`. A key held twice
/// runs only the first, so the settings flag these. A command's own extra
/// chords count too.
pub fn conflicts(keymap: &Keymap) -> Vec<(&'static str, &'static str, String)> {
    let mut found = Vec::new();
    for (i, a) in keymap.bindings.iter().enumerate() {
        for b in &keymap.bindings[i + 1..] {
            if a.id != b.id && a.chord.same_keys(&b.chord) {
                found.push((a.id, b.id, a.spec.clone()));
            }
        }
    }
    found
}

/// Parses a shortcut spec (`Primary+Shift+D`); `None` when it is not one.
pub fn parse_spec(spec: &str) -> Option<Shortcut> {
    Shortcut::parse(spec)
}

/// A spec as shown to the user: `⇧⌘D` on macOS, `Ctrl+Shift+D` elsewhere.
pub fn format_spec(spec: &str, mac: bool) -> String {
    boo_plugin::menu::shortcut_label(spec, mac)
}

/// The spec a key press records as, for the shortcuts recorder: Cmd is
/// `Primary` on macOS, Ctrl+Shift is `Primary` elsewhere. Keys QWERTZ moves
/// and the digits record by their position. `None` when the key has no name
/// a spec can hold.
pub fn spec_from_event(key: Key, physical: Option<Key>, mods: Modifiers, mac: bool) -> Option<String> {
    let key = match physical {
        Some(p) if moved_on_qwertz(p) || digit_of(Some(p)).is_some() => p,
        _ => key,
    };
    let mut parts: Vec<&str> = Vec::new();
    let (primary, ctrl, shift) = if mac {
        (mods.mac_cmd, mods.ctrl, mods.shift)
    } else if mods.ctrl && mods.shift && !mods.mac_cmd {
        (true, false, false)
    } else {
        (false, mods.ctrl, mods.shift)
    };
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
    parse_spec(&spec).map(|_| spec)
}

static CURRENT: RwLock<Option<Arc<Keymap>>> = RwLock::new(None);

/// The default keymap of a platform, built once.
fn defaults_for(mac: bool) -> Arc<Keymap> {
    static DEFAULTS: OnceLock<[Arc<Keymap>; 2]> = OnceLock::new();
    DEFAULTS.get_or_init(|| [Arc::new(Keymap::defaults(false)), Arc::new(Keymap::defaults(true))])[mac as usize].clone()
}

/// The keymap in force: the installed one, else this platform's defaults.
pub fn current() -> Arc<Keymap> {
    let installed = CURRENT.read().ok().and_then(|guard| guard.clone());
    installed.unwrap_or_else(|| defaults_for(cfg!(target_os = "macos")))
}

/// The keymap for platform `mac`: the one in force when it is for that
/// platform, else the defaults. Lets tests resolve macOS keys on any host.
pub fn keymap_for(mac: bool) -> Arc<Keymap> {
    let keymap = current();
    if keymap.config.mac == mac {
        keymap
    } else {
        defaults_for(mac)
    }
}

/// Makes `keymap` the one in force.
pub fn install(keymap: Keymap) {
    if let Ok(mut guard) = CURRENT.write() {
        *guard = Some(Arc::new(keymap));
    }
}

/// Rebuilds the keymap when the settings that shape it changed since the
/// last call. `true` when it did: the menu bar then refreshes its
/// accelerators. Cheap when nothing changed.
pub fn sync(core: &GuiCore, plugin_commands: &[boo_plugin::Command]) -> bool {
    let mut config = core.read_settings(Config::from_settings);
    config.plugin_commands = plugin_commands.iter().map(PluginCommand::of).collect();
    if current().config == config {
        return false;
    }
    install(Keymap::build(&config));
    true
}

/// The spec that runs `action` on platform `mac`, if any.
pub fn spec_for(action: Action, mac: bool) -> Option<String> {
    keymap_for(mac).spec_of_action(action).map(str::to_string)
}

/// Saves command `id`'s shortcut: `Some(spec)` binds it (an empty spec
/// unbinds), `None` drops the override so the default applies again.
pub fn set_override(core: &GuiCore, id: &str, spec: Option<&str>) {
    core.write_settings(|s| {
        let mut overrides = s.shortcut_overrides();
        match spec {
            Some(spec) => overrides.insert(id.to_string(), spec.to_string()),
            None => overrides.remove(id),
        };
        s.set_shortcut_overrides(&overrides);
    });
}

/// Saves `overrides` as the whole set of shortcut overrides.
pub fn persist(core: &GuiCore, overrides: &BTreeMap<String, String>) {
    core.write_settings(|s| s.set_shortcut_overrides(overrides));
}

/// Drops every override: all shortcuts are the defaults again.
pub fn reset_all(core: &GuiCore) {
    persist(core, &BTreeMap::new());
}

/// `text` as a `&'static str`, shared: the same text is leaked once. The
/// menu and the palette hold specs as static strings.
pub fn intern(text: &str) -> &'static str {
    static POOL: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    let Ok(mut guard) = POOL.lock() else { return "" };
    let pool = guard.get_or_insert_with(HashSet::new);
    if let Some(found) = pool.get(text) {
        return found;
    }
    let leaked: &'static str = Box::leak(text.to_string().into_boxed_str());
    pool.insert(leaked);
    leaked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac_mods(cmd: bool, ctrl: bool, alt: bool, shift: bool) -> Modifiers {
        Modifiers { mac_cmd: cmd, command: cmd, ctrl, alt, shift }
    }

    fn with(mac: bool, edit: impl FnOnce(&mut Config)) -> Keymap {
        let mut config = Config::defaults(mac);
        edit(&mut config);
        Keymap::build(&config)
    }

    fn press(map: &Keymap, key: Key, mods: Modifiers) -> Option<Action> {
        map.resolve(key, Some(key), mods)
    }

    #[test]
    fn no_two_commands_share_a_key_on_either_platform() {
        for mac in [true, false] {
            for digits_tab in [false, true] {
                for bookmark_digits in [false, true] {
                    let map = with(mac, |c| {
                        c.digits_tab = digits_tab;
                        c.bookmark_digits = bookmark_digits;
                    });
                    assert_eq!(conflicts(&map), vec![], "mac={mac} digits_tab={digits_tab}");
                }
            }
        }
    }

    #[test]
    fn every_default_binding_parses() {
        for row in app_commands::rows() {
            for mac in [true, false] {
                let spec = row.default_spec(mac);
                assert!(spec.is_empty() || parse_spec(spec).is_some(), "{} {spec}", row.id);
                for alias in app_commands::aliases(row.id, mac) {
                    assert!(parse_spec(alias).is_some(), "{} {alias}", row.id);
                }
            }
        }
    }

    /// QWERTZ hides `[ ] \ ; ' ` / = -` behind Shift or AltGr, and Ctrl+Alt
    /// is AltGr off macOS: such a key only counts by its position, and no
    /// binding sits on Ctrl+Alt with a key that types.
    #[test]
    fn no_binding_relies_on_a_character_qwertz_shifts() {
        for mac in [true, false] {
            let map = Keymap::defaults(mac);
            for b in &map.bindings {
                let chord = b.chord;
                if moved_on_qwertz(chord.key) {
                    assert!(
                        matches!(chord.via, Via::Physical | Via::Font),
                        "{} {} matches {:?} by character",
                        b.id,
                        b.spec,
                        chord.key
                    );
                }
                let altgr = !mac && chord.ctrl && chord.alt && !chord.shift && !chord.cmd;
                let types = chord.key.name().chars().count() == 1;
                assert!(!(altgr && types), "{} {} is AltGr plus a character", b.id, b.spec);
            }
        }
    }

    #[test]
    fn plain_ctrl_letters_stay_with_the_shell_off_macos() {
        let map = Keymap::defaults(false);
        for key in Key::ALL
            .iter()
            .copied()
            .filter(|k| k.name().len() == 1 && k.name().chars().all(|c| c.is_ascii_alphabetic()))
        {
            assert_eq!(press(&map, key, Modifiers { ctrl: true, ..Modifiers::NONE }), None, "{key:?}");
            assert_eq!(press(&map, key, Modifiers { ctrl: true, alt: true, ..Modifiers::NONE }), None, "{key:?}");
        }
    }

    #[test]
    fn override_for_covers_plugin_ids() {
        let map = with(true, |c| {
            c.overrides.insert("git.pull".into(), "Primary+Alt+Y".into());
            c.overrides.insert("docker.up".into(), String::new());
        });
        assert_eq!(map.override_for("git.pull"), Some("Primary+Alt+Y"));
        assert_eq!(map.override_for("docker.up"), Some(""));
        assert_eq!(map.override_for("git.push"), None);
    }

    #[test]
    fn overrides_take_effect() {
        let map = with(true, |c| {
            c.overrides.insert("app.new_tab".into(), "Primary+Alt+Y".into());
        });
        assert_eq!(press(&map, Key::Y, mac_mods(true, false, true, false)), Some(Action::NewTab));
        assert_eq!(press(&map, Key::T, mac_mods(true, false, false, false)), None);
        assert_eq!(map.spec("app.new_tab"), Some("Primary+Alt+Y"));
        // A command with no default can be given a key.
        let map = with(true, |c| {
            c.overrides.insert("app.float_pane".into(), "Primary+Shift+Y".into());
        });
        assert_eq!(press(&map, Key::Y, mac_mods(true, false, false, true)), Some(Action::FloatPane));
    }

    #[test]
    fn an_override_drops_the_commands_extra_chords() {
        let default = Keymap::defaults(true);
        assert_eq!(press(&default, Key::E, mac_mods(true, false, false, false)), Some(Action::SplitDown));
        let map = with(true, |c| {
            c.overrides.insert("app.split_down".into(), "Primary+Alt+Y".into());
        });
        assert_eq!(press(&map, Key::E, mac_mods(true, false, false, false)), None);
    }

    #[test]
    fn an_empty_override_unbinds() {
        let map = with(true, |c| {
            c.overrides.insert("app.close_tab".into(), String::new());
        });
        assert_eq!(press(&map, Key::W, mac_mods(true, false, false, false)), None);
        assert_eq!(map.spec("app.close_tab"), Some(""));
        assert_eq!(map.spec_of_action(Action::CloseTab), None);
    }

    #[test]
    fn bad_overrides_are_ignored() {
        let map = with(true, |c| {
            c.overrides.insert("app.close_tab".into(), "Hyper+W".into());
            c.overrides.insert("app.nope".into(), "Primary+Y".into());
        });
        assert_eq!(press(&map, Key::W, mac_mods(true, false, false, false)), Some(Action::CloseTab));
        assert_eq!(press(&map, Key::Y, mac_mods(true, false, false, false)), None);
    }

    #[test]
    fn shift_is_matched_exactly() {
        let map = Keymap::defaults(true);
        let cmd = mac_mods(true, false, false, false);
        let cmd_shift = mac_mods(true, false, false, true);
        assert_eq!(press(&map, Key::D, cmd), Some(Action::SplitRight));
        assert_eq!(press(&map, Key::D, cmd_shift), Some(Action::SplitDown));
        assert_eq!(press(&map, Key::E, cmd), Some(Action::SplitDown));
        assert_eq!(press(&map, Key::W, cmd), Some(Action::CloseTab));
        assert_eq!(press(&map, Key::W, cmd_shift), Some(Action::CloseWindow));
        assert_eq!(press(&map, Key::T, cmd), Some(Action::NewTab));
        assert_eq!(press(&map, Key::T, cmd_shift), Some(Action::UndoClose));
        assert_eq!(press(&map, Key::T, mac_mods(true, false, true, false)), Some(Action::NewBrowserTab));
        // Shift does not turn Find, the sidebar or Copy into something else.
        assert_eq!(press(&map, Key::F, cmd_shift), None);
        assert_eq!(press(&map, Key::B, cmd_shift), None);
        assert_eq!(press(&map, Key::C, cmd), Some(Action::Copy));
        assert_eq!(press(&map, Key::C, cmd_shift), Some(Action::CopyMode));
    }

    #[test]
    fn off_macos_a_shifted_variant_does_not_fire_the_plain_action() {
        let map = Keymap::defaults(false);
        let ctrl_shift = Modifiers { ctrl: true, shift: true, command: true, ..Modifiers::NONE };
        let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
        let ctrl_shift_alt = Modifiers { alt: true, ..ctrl_shift };
        assert_eq!(press(&map, Key::T, ctrl_shift), Some(Action::NewTab));
        assert_eq!(press(&map, Key::T, ctrl), None);
        assert_eq!(press(&map, Key::T, ctrl_shift_alt), Some(Action::NewBrowserTab));
        assert_eq!(press(&map, Key::Q, ctrl_shift), Some(Action::CloseWindow));
        assert_eq!(press(&map, Key::W, ctrl_shift), Some(Action::CloseTab));
        assert_eq!(press(&map, Key::W, ctrl_shift_alt), Some(Action::ClosePane));
    }

    #[test]
    fn tab_brackets_match_by_position_only() {
        let map = Keymap::defaults(true);
        let cmd_shift = mac_mods(true, false, false, true);
        // The ö and ä keys of a German layout: US [ and ].
        assert_eq!(map.resolve(Key::OpenBracket, Some(Key::OpenBracket), cmd_shift), Some(Action::PreviousTab));
        assert_eq!(map.resolve(Key::CloseBracket, Some(Key::CloseBracket), cmd_shift), Some(Action::NextTab));
        // AltGr+8 types `[` on QWERTZ: the character is not a shortcut.
        assert_ne!(map.resolve(Key::OpenBracket, Some(Key::Num8), cmd_shift), Some(Action::PreviousTab));
        assert_eq!(map.resolve(Key::OpenBracket, None, cmd_shift), None);
        assert_eq!(map.resolve(Key::CloseBracket, None, cmd_shift), None);
        // Cmd+Opt+Arrow steps tabs too.
        let cmd_opt = mac_mods(true, false, true, false);
        assert_eq!(press(&map, Key::ArrowLeft, cmd_opt), Some(Action::PreviousTab));
        assert_eq!(press(&map, Key::ArrowRight, cmd_opt), Some(Action::NextTab));
    }

    #[test]
    fn digits_follow_the_setting_and_the_position() {
        let cmd = mac_mods(true, false, false, false);
        let hud = mac_mods(true, false, true, false);
        let cmd_shift = mac_mods(true, false, false, true);
        let by_workspace = Keymap::defaults(true);
        assert_eq!(press(&by_workspace, Key::Num3, cmd), Some(Action::SwitchWorkspace(3)));
        assert_eq!(press(&by_workspace, Key::Num3, cmd_shift), Some(Action::SelectTab(3)));
        assert_eq!(press(&by_workspace, Key::Num3, hud), Some(Action::SelectTab(3)));
        assert!(by_workspace.smart_digits());
        let by_tab = with(true, |c| {
            c.digits_tab = true;
            c.smart_digits = false;
        });
        assert!(!by_tab.smart_digits());
        assert_eq!(press(&by_tab, Key::Num3, cmd), Some(Action::SelectTab(3)));
        assert_eq!(press(&by_tab, Key::Num3, cmd_shift), Some(Action::SwitchWorkspace(3)));
        // The HUD digits select tabs at either setting.
        assert_eq!(press(&by_tab, Key::Num3, hud), Some(Action::SelectTab(3)));
        // A digit key of the user's own turns the smart routing off.
        let own = with(true, |c| {
            c.overrides.insert("app.workspace_2".into(), "Primary+Alt+Y".into());
        });
        assert!(!own.smart_digits());
        assert_eq!(by_tab.spec_of_action(Action::SelectTab(9)), Some("Primary+9"));
        // The position holds where Shift is needed to type the digit.
        assert_eq!(by_workspace.resolve(Key::A, Some(Key::Num1), cmd), Some(Action::SwitchWorkspace(1)));
        // Off macOS the workspaces take plain Ctrl and the tabs the HUD keys.
        let other = Keymap::defaults(false);
        let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
        assert_eq!(press(&other, Key::Num2, ctrl), Some(Action::SwitchWorkspace(2)));
    }

    #[test]
    fn bookmark_digits_can_be_switched_off() {
        let ctrl = mac_mods(false, true, false, false);
        let on = Keymap::defaults(true);
        assert_eq!(press(&on, Key::Num2, ctrl), Some(Action::JumpToBookmark(2)));
        let off = with(true, |c| c.bookmark_digits = false);
        assert_eq!(press(&off, Key::Num2, ctrl), None);
        assert_eq!(off.spec_of_action(Action::JumpToBookmark(2)), None);
    }

    #[test]
    fn the_font_keys_keep_their_layout_handling() {
        let map = Keymap::defaults(true);
        let cmd = mac_mods(true, false, false, false);
        assert_eq!(press(&map, Key::Plus, cmd), Some(Action::FontBigger));
        assert_eq!(press(&map, Key::Equals, cmd), Some(Action::FontBigger));
        assert_eq!(press(&map, Key::Minus, cmd), Some(Action::FontSmaller));
        // Cmd+0 goes back a workspace; Cmd+Shift+0 (`=` on QWERTZ) resets.
        assert_eq!(map.resolve(Key::Num0, Some(Key::Num0), cmd), Some(Action::WorkspaceBack));
        assert_eq!(
            map.resolve(Key::Equals, Some(Key::Num0), mac_mods(true, false, false, true)),
            Some(Action::FontReset)
        );
        // An override replaces the default keys.
        let map = with(true, |c| {
            c.overrides.insert("app.font_bigger".into(), "Primary+Alt+Y".into());
        });
        assert_eq!(press(&map, Key::Plus, cmd), None);
        assert_eq!(press(&map, Key::Y, mac_mods(true, false, true, false)), Some(Action::FontBigger));
    }

    #[test]
    fn the_new_bindings_resolve() {
        let map = Keymap::defaults(true);
        let cmd_shift = mac_mods(true, false, false, true);
        let cmd_opt = mac_mods(true, false, true, false);
        assert_eq!(press(&map, Key::Enter, cmd_shift), Some(Action::ZoomPane));
        assert_eq!(press(&map, Key::W, cmd_opt), Some(Action::ClosePane));
        assert_eq!(press(&map, Key::E, cmd_opt), Some(Action::EqualizeSplits));
        assert_eq!(press(&map, Key::I, cmd_opt), Some(Action::ToggleBroadcast));
        assert_eq!(press(&map, Key::Home, mac_mods(true, false, false, false)), Some(Action::ScrollToTop));
        assert_eq!(press(&map, Key::End, mac_mods(true, false, false, false)), Some(Action::ScrollToBottom));
        assert_eq!(press(&map, Key::F, mac_mods(true, true, false, false)), Some(Action::ToggleFullScreen));
        assert_eq!(
            press(&map, Key::ArrowLeft, mac_mods(true, true, false, false)),
            Some(Action::FocusHistory { back: true })
        );
    }

    #[test]
    fn recorded_specs_parse_back() {
        let cmd_shift = mac_mods(true, false, false, true);
        assert_eq!(spec_from_event(Key::D, Some(Key::D), cmd_shift, true).as_deref(), Some("Primary+Shift+D"));
        assert_eq!(
            spec_from_event(Key::O, Some(Key::OpenBracket), cmd_shift, true).as_deref(),
            Some("Primary+Shift+OpenBracket")
        );
        assert_eq!(
            spec_from_event(Key::A, Some(Key::Num1), mac_mods(true, false, true, false), true).as_deref(),
            Some("Primary+Alt+1")
        );
        let ctrl_shift = Modifiers { ctrl: true, shift: true, command: true, ..Modifiers::NONE };
        assert_eq!(spec_from_event(Key::D, None, ctrl_shift, false).as_deref(), Some("Primary+D"));
        assert_eq!(
            spec_from_event(Key::Num2, None, Modifiers { ctrl: true, ..Modifiers::NONE }, false).as_deref(),
            Some("Ctrl+2")
        );
        for key in [Key::ArrowLeft, Key::PageUp, Key::Home, Key::Enter, Key::F11, Key::Tab, Key::Space] {
            let spec = spec_from_event(key, Some(key), cmd_shift, true).unwrap();
            assert_eq!(parse_spec(&spec).unwrap().key, key, "{spec}");
        }
    }

    #[test]
    fn entries_list_every_command_with_default_and_current() {
        let map = with(false, |c| {
            c.overrides.insert("app.new_tab".into(), String::new());
        });
        let entries = map.entries();
        assert_eq!(entries.len(), app_commands::rows().len());
        let tab = entries.iter().find(|e| e.id == "app.new_tab").unwrap();
        assert_eq!((tab.default_spec.as_str(), tab.spec.as_str()), ("Primary+T", ""));
        assert_eq!(format_spec("Primary+T", false), "Ctrl+Shift+T");
    }

    fn plugin(id: &str, declared: &str) -> PluginCommand {
        PluginCommand { id: id.into(), title: format!("Title {id}"), menu: "Git".into(), declared: declared.into() }
    }

    #[test]
    fn plugin_commands_are_listed_overridden_and_checked_for_conflicts() {
        let map = with(true, |c| {
            c.plugin_commands = vec![plugin("zz.one", "Primary+Alt+9"), plugin("zz.two", "Primary+Alt+8")];
            c.overrides.insert("zz.two".into(), "Primary+Alt+9".into());
        });
        let entries = map.entries();
        assert_eq!(entries.len(), app_commands::rows().len() + 2);
        let one = entries.iter().find(|e| e.id == "zz.one").unwrap();
        assert_eq!((one.menu, one.spec.as_str(), one.default_spec.as_str()), ("Git", "Primary+Alt+9", "Primary+Alt+9"));
        let two = entries.iter().find(|e| e.id == "zz.two").unwrap();
        assert_eq!((two.spec.as_str(), two.default_spec.as_str()), ("Primary+Alt+9", "Primary+Alt+8"));
        assert!(conflicts(&map).iter().any(|(a, b, _)| (*a, *b) == ("zz.one", "zz.two")));
        // Unbound by an empty override: listed, no conflict.
        let map = with(true, |c| {
            c.plugin_commands = vec![plugin("zz.one", "Primary+Alt+9")];
            c.overrides.insert("zz.one".into(), String::new());
        });
        assert_eq!(map.spec("zz.one"), Some(""));
        assert!(conflicts(&map).is_empty());
    }

    #[test]
    fn interning_shares_one_string() {
        assert!(std::ptr::eq(intern("Primary+Q"), intern("Primary+Q")));
        assert_eq!(intern(""), "");
    }
}
