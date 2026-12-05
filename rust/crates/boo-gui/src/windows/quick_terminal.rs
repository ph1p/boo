//! The quick terminal (Swift's `QuickTerminalController`): a borderless
//! window on top of everything, hanging from the top of the screen, with one
//! shell that keeps running while it is hidden. A shortcut shows it, focuses
//! it or hides it; with `quickTerminalHideOnResign` it also hides when it
//! loses focus. When its shell exits it hides, and the next show starts a new
//! shell in the home folder.
//!
//! The session file keeps its directory under Swift's `quickTerminal` key
//! (`{"tabs": [dir], "activeIndex": 0}`); after a relaunch the first show
//! starts the shell there, like Swift's pending restore.
//!
//! Pure parts here: the settings, the hotkey spec, the window frame, the
//! show/hide steps and the session entry.

use boo_core::session::QuickTerminalSession;

#[cfg(feature = "quick-terminal-global-hotkey")]
pub mod hotkey;
pub mod view;

/// Swift's quick terminal settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `quickTerminalEnabled`: the shortcut and the hotkey do nothing when off.
    pub enabled: bool,
    /// `quickTerminalHotkey`, like `"opt+space"`.
    pub hotkey: String,
    /// `quickTerminalHeight`: the share of the screen height, 0.2 to 0.9.
    pub height: f64,
    /// `quickTerminalHideOnResign`.
    pub hide_on_resign: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: true, hotkey: "opt+space".into(), height: 0.4, hide_on_resign: true }
    }
}

/// A hotkey from the settings: modifiers and one key, as Swift's
/// `HotKeySpec.parse` reads them (`"opt+space"`, `"cmd+shift+t"`, `"ctrl+f1"`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HotKeySpec {
    pub cmd: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// The key's name in the `global-hotkey` crate (`"Space"`, `"KeyT"`, `"F1"`).
    pub key: String,
}

impl HotKeySpec {
    /// `None` for an empty spec, an unknown name, no key or two keys.
    pub fn parse(spec: &str) -> Option<HotKeySpec> {
        let mut parsed = HotKeySpec::default();
        let mut key = None;
        for token in spec.split('+').map(str::trim).filter(|t| !t.is_empty()) {
            let lower = token.to_lowercase();
            match lower.as_str() {
                "cmd" | "command" | "\u{2318}" => parsed.cmd = true,
                "opt" | "option" | "alt" | "\u{2325}" => parsed.alt = true,
                "ctrl" | "control" | "\u{2303}" => parsed.ctrl = true,
                "shift" | "\u{21e7}" => parsed.shift = true,
                _ if key.is_none() => key = Some(key_name(&lower)?),
                _ => return None,
            }
        }
        parsed.key = key?;
        Some(parsed)
    }

    /// The spec in the `global-hotkey` crate's syntax (`"alt+Space"`).
    pub fn global_string(&self) -> String {
        let mut parts = Vec::new();
        for (on, name) in [(self.cmd, "super"), (self.ctrl, "control"), (self.alt, "alt"), (self.shift, "shift")] {
            if on {
                parts.push(name.to_string());
            }
        }
        parts.push(self.key.clone());
        parts.join("+")
    }
}

/// The crate's name for one key of a Swift hotkey spec.
fn key_name(key: &str) -> Option<String> {
    let named = match key {
        "space" => "Space",
        "tab" => "Tab",
        "return" | "enter" => "Enter",
        "escape" | "esc" => "Escape",
        "`" | "grave" => "Backquote",
        "-" => "Minus",
        "=" => "Equal",
        "[" => "BracketLeft",
        "]" => "BracketRight",
        ";" => "Semicolon",
        "'" => "Quote",
        "," => "Comma",
        "." => "Period",
        "/" => "Slash",
        "\\" => "Backslash",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.to_string());
    }
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_lowercase() => Some(format!("Key{}", c.to_ascii_uppercase())),
        (Some(c), None) if c.is_ascii_digit() => Some(format!("Digit{c}")),
        _ => {
            let n: u8 = key.strip_prefix('f')?.parse().ok()?;
            (1..=20).contains(&n).then(|| format!("F{n}"))
        }
    }
}

/// Where the window goes, in screen points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The quick terminal's frame: the full width of the monitor the main window
/// is on, hanging from its top edge below `top_inset` (the macOS menu bar),
/// `fraction` of the height left below it tall.
///
/// egui reports the monitor's size but not its origin, so the monitor is
/// guessed from the main window's centre, as one of a row of monitors of
/// that size whose top edges line up.
pub fn frame(window_center: Option<(f32, f32)>, monitor: (f32, f32), fraction: f64, top_inset: f32) -> Frame {
    let (width, height) = (monitor.0.max(1.0), monitor.1.max(1.0));
    let column = window_center.map_or(0.0, |(x, _)| (x / width).floor());
    let fraction = fraction.clamp(0.2, 0.9) as f32;
    let visible = (height - top_inset).max(1.0);
    Frame { x: column * width, y: top_inset, width, height: (visible * fraction).round() }
}

/// What the window does after an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Open the window (and start a shell if none runs).
    Show,
    /// Already open but not focused: bring it to the front.
    Focus,
    /// Close the window; the shell keeps running.
    Hide,
    Stay,
}

/// Shown or hidden, and whether it had focus last frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Toggle {
    shown: bool,
    focused: bool,
}

impl Toggle {
    pub fn shown(&self) -> bool {
        self.shown
    }

    /// The shortcut or hotkey: hides a focused window, focuses one in the
    /// back, shows a hidden one (Swift: `isVisible && isKeyWindow`).
    pub fn toggle(&mut self) -> Step {
        if self.shown && self.focused {
            self.hide()
        } else if self.shown {
            Step::Focus
        } else {
            self.shown = true;
            Step::Show
        }
    }

    /// The window's focus this frame. Losing it hides the window when
    /// `hide_on_resign` is set.
    pub fn focus(&mut self, focused: bool, hide_on_resign: bool) -> Step {
        let lost = self.focused && !focused;
        self.focused = focused;
        if self.shown && lost && hide_on_resign {
            self.hide()
        } else {
            Step::Stay
        }
    }

    /// The shell exited (or the window was closed).
    pub fn closed(&mut self) -> Step {
        if self.shown {
            self.hide()
        } else {
            Step::Stay
        }
    }

    fn hide(&mut self) -> Step {
        self.shown = false;
        self.focused = false;
        Step::Hide
    }
}

/// The session entry for a running shell in `directory`. Swift keeps a list
/// of tabs; this port has one shell, so one tab.
pub fn to_session(directory: &str) -> QuickTerminalSession {
    QuickTerminalSession { tabs: vec![directory.to_string()], active_index: 0, extra: Default::default() }
}

/// Where the restored shell starts: the selected saved tab's directory, or
/// the first one that still exists (Swift drops tabs whose folder is gone).
pub fn restored_directory(saved: &QuickTerminalSession, exists: impl Fn(&str) -> bool) -> Option<String> {
    let selected = usize::try_from(saved.active_index).ok().and_then(|index| saved.tabs.get(index));
    selected.into_iter().chain(&saved.tabs).find(|dir| exists(dir)).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_entry_has_one_tab() {
        let saved = to_session("/tmp/work");
        assert_eq!(saved.tabs, vec!["/tmp/work".to_string()]);
        assert_eq!(saved.active_index, 0);
    }

    #[test]
    fn restores_the_selected_tab_when_its_folder_exists() {
        let saved = QuickTerminalSession {
            tabs: vec!["/a".into(), "/b".into(), "/c".into()],
            active_index: 1,
            extra: Default::default(),
        };
        assert_eq!(restored_directory(&saved, |_| true).as_deref(), Some("/b"));
        assert_eq!(restored_directory(&saved, |dir| dir == "/c").as_deref(), Some("/c"));
        assert_eq!(restored_directory(&saved, |_| false), None);
        let odd = QuickTerminalSession { active_index: -4, ..saved.clone() };
        assert_eq!(restored_directory(&odd, |_| true).as_deref(), Some("/a"));
        assert_eq!(restored_directory(&QuickTerminalSession::default(), |_| true), None);
    }

    #[test]
    fn parses_swift_hotkeys() {
        let spec = HotKeySpec::parse("opt+space").unwrap();
        assert_eq!(spec, HotKeySpec { alt: true, key: "Space".into(), ..HotKeySpec::default() });
        assert_eq!(spec.global_string(), "alt+Space");
        let spec = HotKeySpec::parse("Cmd + Shift + T").unwrap();
        assert!(spec.cmd && spec.shift && !spec.alt && !spec.ctrl);
        assert_eq!(spec.global_string(), "super+shift+KeyT");
        assert_eq!(HotKeySpec::parse("ctrl+f12").unwrap().global_string(), "control+F12");
        assert_eq!(HotKeySpec::parse("⌥+`").unwrap().global_string(), "alt+Backquote");
        assert_eq!(HotKeySpec::parse("control+option+1").unwrap().global_string(), "control+alt+Digit1");
    }

    #[test]
    fn rejects_bad_hotkeys() {
        for spec in ["", "opt", "opt+space+t", "opt+nope", "f0", "f21", "cmd+ü"] {
            assert_eq!(HotKeySpec::parse(spec), None, "{spec}");
        }
    }

    #[cfg(feature = "quick-terminal-global-hotkey")]
    #[test]
    fn global_strings_parse_in_the_crate() {
        for spec in ["opt+space", "cmd+shift+t", "ctrl+f1", "opt+`", "ctrl+return", "alt+esc", "shift+tab", "cmd+/"] {
            let text = HotKeySpec::parse(spec).unwrap().global_string();
            assert!(text.parse::<global_hotkey::hotkey::HotKey>().is_ok(), "{spec} -> {text}");
        }
    }

    #[test]
    fn hangs_from_the_top_of_the_main_windows_monitor() {
        let f = frame(Some((400.0, 300.0)), (1440.0, 900.0), 0.4, 25.0);
        assert_eq!(f, Frame { x: 0.0, y: 25.0, width: 1440.0, height: 350.0 });
        // The main window sits on a second monitor to the right.
        let f = frame(Some((2000.0, 300.0)), (1440.0, 900.0), 0.5, 0.0);
        assert_eq!((f.x, f.y, f.height), (1440.0, 0.0, 450.0));
        // ...or to the left.
        assert_eq!(frame(Some((-10.0, 0.0)), (1000.0, 800.0), 0.4, 0.0).x, -1000.0);
        // No window position: the first monitor; the fraction is clamped.
        let f = frame(None, (1000.0, 1000.0), 2.0, 0.0);
        assert_eq!((f.x, f.height), (0.0, 900.0));
    }

    #[test]
    fn toggle_shows_focuses_and_hides() {
        let mut t = Toggle::default();
        assert_eq!(t.toggle(), Step::Show);
        assert!(t.shown());
        // Not focused yet: toggling again brings it forward.
        assert_eq!(t.toggle(), Step::Focus);
        assert_eq!(t.focus(true, true), Step::Stay);
        assert_eq!(t.toggle(), Step::Hide);
        assert!(!t.shown());
        assert_eq!(t.toggle(), Step::Show);
    }

    #[test]
    fn losing_focus_hides_only_when_asked() {
        let mut t = Toggle::default();
        t.toggle();
        t.focus(true, true);
        assert_eq!(t.focus(false, false), Step::Stay);
        assert!(t.shown());
        t.focus(true, true);
        assert_eq!(t.focus(false, true), Step::Hide);
        assert!(!t.shown());
        // Never focused (still opening): no hide.
        t.toggle();
        assert_eq!(t.focus(false, true), Step::Stay);
        assert!(t.shown());
    }

    #[test]
    fn a_closed_shell_hides_the_window() {
        let mut t = Toggle::default();
        assert_eq!(t.closed(), Step::Stay);
        t.toggle();
        assert_eq!(t.closed(), Step::Hide);
        assert_eq!(t.toggle(), Step::Show);
    }

    #[test]
    fn defaults_match_swift() {
        let s = Settings::default();
        assert!(s.enabled && s.hide_on_resign);
        assert_eq!(s.hotkey, "opt+space");
        assert_eq!(s.height, 0.4);
    }
}
