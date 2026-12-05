//! Keyboard input to PTY bytes, and the app's own shortcuts.
//!
//! Printable characters come from egui's `Text` events, which carry what the
//! keyboard layout produced (AltGr on QWERTZ gives `@ [ ] { }`). `Key` events only
//! encode keys without text: Enter, arrows, function keys and Ctrl combinations.

use boo_core::PaneDirection;
use eframe::egui::{Key, Modifiers};

/// Terminal and platform state that changes how keys encode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyMode {
    /// DECCKM: arrows and Home/End send `ESC O x` instead of `ESC [ x`.
    pub app_cursor: bool,
    /// macOS: Option composes characters and Cmd never reaches the program.
    pub mac: bool,
}

/// xterm's modifier parameter: 1 + shift + 2·alt + 4·ctrl.
fn modifier_param(mods: Modifiers) -> u8 {
    1 + mods.shift as u8 + 2 * mods.alt as u8 + 4 * mods.ctrl as u8
}

fn has_modifier(mods: Modifiers) -> bool {
    mods.shift || mods.alt || mods.ctrl
}

/// `ESC [ 1 ; m x` with modifiers, else `ESC [ x` (or `ESC O x` in application mode).
fn cursor_key(final_byte: char, mods: Modifiers, app: bool) -> Vec<u8> {
    if has_modifier(mods) {
        format!("\x1b[1;{}{final_byte}", modifier_param(mods)).into_bytes()
    } else if app {
        format!("\x1bO{final_byte}").into_bytes()
    } else {
        format!("\x1b[{final_byte}").into_bytes()
    }
}

/// `ESC [ n ~`, or `ESC [ n ; m ~` with modifiers.
fn tilde_key(number: u8, mods: Modifiers) -> Vec<u8> {
    if has_modifier(mods) {
        format!("\x1b[{number};{}~", modifier_param(mods)).into_bytes()
    } else {
        format!("\x1b[{number}~").into_bytes()
    }
}

/// F1..F4 as SS3 (`ESC O P`..), with modifiers `ESC [ 1 ; m P`.
fn ss3_key(final_byte: char, mods: Modifiers) -> Vec<u8> {
    if has_modifier(mods) {
        format!("\x1b[1;{}{final_byte}", modifier_param(mods)).into_bytes()
    } else {
        format!("\x1bO{final_byte}").into_bytes()
    }
}

/// Prefixes ESC when Alt is held (meta sends escape).
fn with_alt(mods: Modifiers, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 1);
    if mods.alt {
        out.push(0x1b);
    }
    out.extend_from_slice(bytes);
    out
}

/// The control code for Ctrl+`key`, if it has one.
fn control_code(key: Key) -> Option<u8> {
    let name = key.name();
    let mut chars = name.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return match key {
            Key::Space => Some(0),
            Key::OpenBracket => Some(0x1b),
            Key::Backslash => Some(0x1c),
            Key::CloseBracket => Some(0x1d),
            Key::Slash | Key::Minus => Some(0x1f),
            _ => None,
        };
    };
    match c.to_ascii_lowercase() {
        c @ 'a'..='z' => Some(c as u8 - b'a' + 1),
        '2' | '@' => Some(0),
        '3' | '[' => Some(0x1b),
        '4' | '\\' => Some(0x1c),
        '5' | ']' => Some(0x1d),
        '6' | '^' => Some(0x1e),
        '7' | '/' | '-' => Some(0x1f),
        '8' => Some(0x7f),
        _ => None,
    }
}

/// Bytes for a key press, or `None` when the key produces text (sent via
/// [`encode_text`]) or does nothing.
pub fn encode_key(key: Key, mods: Modifiers, mode: KeyMode) -> Option<Vec<u8>> {
    if mods.mac_cmd {
        return None;
    }
    let bytes = match key {
        Key::Enter => with_alt(mods, b"\r"),
        Key::Backspace if mods.ctrl => with_alt(mods, b"\x08"),
        Key::Backspace => with_alt(mods, b"\x7f"),
        Key::Tab if mods.shift => b"\x1b[Z".to_vec(),
        Key::Tab => with_alt(mods, b"\t"),
        Key::Escape => with_alt(mods, b"\x1b"),
        Key::ArrowUp => cursor_key('A', mods, mode.app_cursor),
        Key::ArrowDown => cursor_key('B', mods, mode.app_cursor),
        Key::ArrowRight => cursor_key('C', mods, mode.app_cursor),
        Key::ArrowLeft => cursor_key('D', mods, mode.app_cursor),
        Key::Home => cursor_key('H', mods, mode.app_cursor),
        Key::End => cursor_key('F', mods, mode.app_cursor),
        Key::Insert => tilde_key(2, mods),
        Key::Delete => tilde_key(3, mods),
        Key::PageUp => tilde_key(5, mods),
        Key::PageDown => tilde_key(6, mods),
        Key::F1 => ss3_key('P', mods),
        Key::F2 => ss3_key('Q', mods),
        Key::F3 => ss3_key('R', mods),
        Key::F4 => ss3_key('S', mods),
        Key::F5 => tilde_key(15, mods),
        Key::F6 => tilde_key(17, mods),
        Key::F7 => tilde_key(18, mods),
        Key::F8 => tilde_key(19, mods),
        Key::F9 => tilde_key(20, mods),
        Key::F10 => tilde_key(21, mods),
        Key::F11 => tilde_key(23, mods),
        Key::F12 => tilde_key(24, mods),
        // Ctrl+key: egui sends no Text while Ctrl is held, so the code comes from here.
        // winit reports AltGr without Ctrl/Alt, so Ctrl+Alt here means both were held.
        _ if mods.ctrl => with_alt(mods, &[control_code(key)?]),
        _ => return None,
    };
    Some(bytes)
}

/// Bytes for typed text. Off macOS, Alt prefixes ESC (meta); on macOS Option
/// composes characters, so the text is sent as is.
pub fn encode_text(text: &str, mods: Modifiers, mode: KeyMode) -> Vec<u8> {
    if mods.alt && !mods.ctrl && !mode.mac {
        with_alt(mods, text.as_bytes())
    } else {
        text.as_bytes().to_vec()
    }
}

const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";

/// Pasted text: line breaks become CR like typed Enter; with bracketed paste the
/// text is wrapped in `ESC [ 200 ~ … ESC [ 201 ~` and may not end the bracket early.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let inner = text.replace(PASTE_END, "").replace(PASTE_START, "");
        format!("{PASTE_START}{inner}{PASTE_END}").into_bytes()
    } else {
        text.replace('\x1b', "").into_bytes()
    }
}

/// What a shortcut does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    NewTab,
    CloseTab,
    SplitRight,
    SplitDown,
    Paste,
    NextTab,
    PreviousTab,
    Focus(PaneDirection),
    /// Copy the selection to the clipboard.
    Copy,
    /// Scroll history by a page (in a full-screen program the key goes to it instead).
    ScrollPageUp,
    ScrollPageDown,
    FontBigger,
    FontSmaller,
    FontReset,
    NewWorkspace,
    ToggleSidebar,
    /// Pick a folder and open it as a new workspace (Swift: Open Folder…).
    OpenFolder,
    /// Search the focused terminal's output (Swift: Find…).
    Find,
    /// Show the workspace for Ctrl/Cmd+digit `1..=9` (see `workspaces::workspace_for_digit`).
    SwitchWorkspace(u8),
    /// Move a cursor over the output with vi keys, select and yank (Swift: Copy Mode).
    CopyMode,
    /// Label the URLs, paths, hashes, IPs and UUIDs in view to copy one (Swift: Quick Select).
    QuickSelect,
    /// Move the focused pane into a window of its own (`detached-panes`).
    DetachPane,
    /// Put the pane detached last back in the main window.
    AttachPane,
    /// Show, focus or hide the quick terminal (`quick-terminal`).
    ToggleQuickTerminal,
    /// Show or hide the frame-time HUD (fps, p50/p99 frame time).
    ToggleFrameHud,
    /// Search the workspaces by name and branch (the quick switcher).
    QuickSwitcher,
    /// Step through the workspaces in recently used order while Ctrl is held
    /// (Ctrl+Tab); releasing Ctrl shows the one selected.
    CycleWorkspaces {
        back: bool,
    },
    /// Move the shown workspace one place up or down in the workspace order.
    MoveWorkspace {
        down: bool,
    },
    /// The welcome tour (`chrome::onboarding`); `splash`: first launch, open
    /// with the icon splash before the welcome card.
    Welcome {
        splash: bool,
    },
    /// Start or stop recording the focused terminal to an asciicast file.
    ToggleRecording,
    /// Record the front terminal of every pane in the workspace.
    RecordAllPanes,
    /// Drop a marker into the focused terminal's recording.
    AddRecordingMarker,
    StopAllRecordings,
    ShowRecordingsFolder,
    /// Open the home page in a new browser tab (Swift: Cmd+Shift+T).
    NewBrowserTab,
    /// Close the focused pane with its tabs, unless it is the only one.
    ClosePane,
    /// Fill the workspace with the focused pane, or restore the splits.
    ZoomPane,
    /// Give every split in the workspace equal room.
    EqualizeSplits,
    ToggleFullScreen,
    /// Open a new window with one workspace (shown in place: one window at a time).
    NewWindow,
    /// Move the shown workspace into a window of its own.
    MoveWorkspaceToNewWindow,
    /// Fold every window's workspaces into the shown one.
    MergeAllWindows,
    /// Show the next or previous window.
    CycleWindows {
        back: bool,
    },
    /// Reopen the tab or pane closed last (Swift: Undo Close Tab).
    UndoClose,
    /// Type into every plain terminal pane of the workspace at once.
    ToggleBroadcast,
    /// Label the panes with letters and focus the one typed.
    PickPane,
    /// Focus the next or previous pane in layout order.
    CyclePanes {
        back: bool,
    },
    /// Show the next or previous workspace in sidebar order, wrapping.
    StepWorkspace {
        back: bool,
    },
    /// Go back or forward through the panes and tabs focused before.
    FocusHistory {
        back: bool,
    },
    /// Select tab `1..=9` of the focused pane; 9 is the last.
    SelectTab(u8),
    /// Save the workspace layout as a recipe.
    SaveAsRecipe,
    /// Show or hide the agents' orchestrator window.
    ToggleOrchestrator,
    /// Bookmark the focused terminal's folder, or remove its bookmark.
    BookmarkFolder,
    /// Open bookmark `1..=9` (bookmarks plugin).
    JumpToBookmark(u8),
    /// Clear the screen as Ctrl+L does: the shell redraws its prompt on top.
    ClearScreen,
    /// Drop the history and keep the prompt line on screen.
    ClearScrollback,
    /// Scroll the previous or next shell prompt to the top of the view.
    JumpToPrompt {
        back: bool,
    },
    /// Copy what the last finished command printed.
    CopyLastOutput,
    /// Turn Secure Keyboard Entry on or off (macOS).
    ToggleSecureKeyboardEntry,
}

/// The app shortcut for a key press, if any: Ctrl+Shift+letter everywhere, and on
/// macOS also Cmd(+Shift)+letter. None of them needs `[ ] \``, which QWERTZ hides.
pub fn shortcut(key: Key, mods: Modifiers, mac: bool) -> Option<Action> {
    // The frame HUD: Cmd+Opt+F on macOS, Ctrl+Shift+Alt+F elsewhere. F sits
    // in the same place on QWERTY and QWERTZ, and egui reports it as F even
    // when Option makes the key type another character.
    let hud =
        if mac { mods.mac_cmd && mods.alt && !mods.ctrl && !mods.shift } else { mods.ctrl && mods.shift && mods.alt };
    if hud && key == Key::F {
        return Some(Action::ToggleFrameHud);
    }
    // A recording marker on the same modifiers; M too sits still on QWERTZ.
    if hud && key == Key::M {
        return Some(Action::AddRecordingMarker);
    }
    // A browser tab: Cmd+Shift+T on macOS; elsewhere Ctrl+Shift+T is New Tab, so Ctrl+Shift+Alt+T.
    if !mac && mods.ctrl && mods.shift && mods.alt && key == Key::T {
        return Some(Action::NewBrowserTab);
    }
    // Move the shown workspace: Cmd+Opt+Up/Down on macOS, Ctrl+Alt+Up/Down
    // elsewhere. Arrows sit in the same place on QWERTY and QWERTZ.
    let reorder = if mac { mods.mac_cmd && mods.alt && !mods.ctrl } else { mods.ctrl && mods.alt } && !mods.shift;
    if reorder && matches!(key, Key::ArrowUp | Key::ArrowDown) {
        return Some(Action::MoveWorkspace { down: key == Key::ArrowDown });
    }
    // The terminal's own keys on the HUD's modifiers: Cmd+Opt+K/C on macOS,
    // Ctrl+Shift+Alt+K/C/L/Up/Down elsewhere. Swift's Cmd+Shift+K is the
    // quick terminal here, and Cmd+Up/Down focus a pane.
    if hud {
        match key {
            Key::K => return Some(Action::ClearScrollback),
            Key::C => return Some(Action::CopyLastOutput),
            Key::L if !mac => return Some(Action::ClearScreen),
            Key::ArrowUp | Key::ArrowDown if !mac => {
                return Some(Action::JumpToPrompt { back: key == Key::ArrowUp });
            }
            _ => {}
        }
    }
    let ctrl_shift = mods.ctrl && mods.shift && !mods.alt && !mods.mac_cmd;
    let cmd = mac && mods.mac_cmd && !mods.ctrl && !mods.alt;
    if ctrl_shift || cmd {
        let action = match key {
            Key::T if cmd && mods.shift => Action::NewBrowserTab,
            Key::T => Action::NewTab,
            Key::W => Action::CloseTab,
            Key::D => Action::SplitRight,
            Key::E => Action::SplitDown,
            Key::V => Action::Paste,
            // Cmd+Shift+C on mac; on Linux Ctrl+Shift+C stays Copy.
            Key::C if cmd && mods.shift => Action::CopyMode,
            // Off macOS Ctrl+Shift+C is Copy, so Copy Mode moves to Ctrl+Shift+X.
            Key::X if !mac && ctrl_shift => Action::CopyMode,
            Key::C => Action::Copy,
            Key::Space if mods.shift => Action::QuickSelect,
            Key::N if mods.shift => Action::NewWorkspace,
            Key::B => Action::ToggleSidebar,
            Key::O if mods.shift => Action::OpenFolder,
            Key::F => Action::Find,
            Key::J if mods.shift => Action::DetachPane,
            Key::M if mods.shift => Action::AttachPane,
            Key::K if mods.shift => Action::ToggleQuickTerminal,
            // Cmd+K as in Swift; off macOS Ctrl+Shift+K is the quick terminal.
            Key::K if cmd => Action::ClearScreen,
            // Cmd+Shift+Up/Down on macOS: plain Cmd+Up/Down focus a pane.
            Key::ArrowUp | Key::ArrowDown if cmd && mods.shift => Action::JumpToPrompt { back: key == Key::ArrowUp },
            // The quick switcher: Cmd+P on macOS. Elsewhere Ctrl+P is the
            // shell's history-up and Ctrl+Shift+P the palette: Ctrl+Shift+G.
            Key::P if cmd && !mods.shift => Action::QuickSwitcher,
            Key::G if !mac && ctrl_shift => Action::QuickSwitcher,
            // Ctrl+Shift+Tab steps back through recent workspaces.
            Key::Tab if ctrl_shift => Action::CycleWorkspaces { back: true },
            Key::ArrowLeft => Action::Focus(PaneDirection::Left),
            Key::ArrowRight => Action::Focus(PaneDirection::Right),
            Key::ArrowUp => Action::Focus(PaneDirection::Up),
            Key::ArrowDown => Action::Focus(PaneDirection::Down),
            Key::PageDown => Action::NextTab,
            Key::PageUp => Action::PreviousTab,
            _ => return None,
        };
        return Some(action);
    }
    if mods.ctrl && !mods.alt && !mods.shift {
        return match key {
            Key::PageDown => Some(Action::NextTab),
            Key::PageUp => Some(Action::PreviousTab),
            // Ctrl+Tab on every platform, like a browser's recent tabs.
            Key::Tab if !mods.mac_cmd => Some(Action::CycleWorkspaces { back: false }),
            _ => None,
        };
    }
    if mods.shift && !mods.ctrl && !mods.alt && !mods.mac_cmd {
        return match key {
            Key::Insert => Some(Action::Paste),
            Key::PageUp => Some(Action::ScrollPageUp),
            Key::PageDown => Some(Action::ScrollPageDown),
            _ => None,
        };
    }
    None
}

/// Workspace switching: Ctrl+1..9, on macOS Cmd+1..9, without Shift or Alt.
/// The digit comes from the key's US position when known, so layouts whose
/// digit row needs Shift (AZERTY) still switch.
pub fn workspace_shortcut(key: Key, physical: Option<Key>, mods: Modifiers, mac: bool) -> Option<Action> {
    if mods.alt || mods.shift {
        return None;
    }
    let held = if mac { mods.mac_cmd && !mods.ctrl } else { mods.ctrl && !mods.mac_cmd };
    if !held {
        return None;
    }
    let digit = |key: Key| match key {
        Key::Num1 => Some(1),
        Key::Num2 => Some(2),
        Key::Num3 => Some(3),
        Key::Num4 => Some(4),
        Key::Num5 => Some(5),
        Key::Num6 => Some(6),
        Key::Num7 => Some(7),
        Key::Num8 => Some(8),
        Key::Num9 => Some(9),
        _ => None,
    };
    physical.and_then(digit).or_else(|| digit(key)).map(Action::SwitchWorkspace)
}

/// Font size shortcuts: Ctrl+Shift+`=`/`-`/`0`, and on macOS Cmd+`+`/`-`/`0`.
///
/// `key` is the layout's key (egui falls back to the physical key when the
/// character has no `Key`), `physical` the key's US position. On QWERTZ `+` has
/// its own unshifted key, so Ctrl+Plus counts without Shift; Ctrl+Shift+0 types
/// `=` there, so `0` is matched by position first; Ctrl+Shift+`-` types `_`, which
/// egui has no key for and reports as the physical `/`. Plain Ctrl+`-` stays a
/// control code for the program.
pub fn font_shortcut(key: Key, physical: Option<Key>, mods: Modifiers, mac: bool) -> Option<Action> {
    if mods.alt {
        return None;
    }
    let cmd = mac && mods.mac_cmd && !mods.ctrl;
    let ctrl = mods.ctrl && !mods.mac_cmd;
    if !cmd && !ctrl {
        return None;
    }
    // Ctrl needs Shift, except for the `+` key; Cmd takes either.
    let shifted = cmd || mods.shift;
    if physical == Some(Key::Num0) || (key == Key::Num0 && physical.is_none()) {
        return shifted.then_some(Action::FontReset);
    }
    match key {
        Key::Plus => Some(Action::FontBigger),
        Key::Equals if shifted => Some(Action::FontBigger),
        Key::Minus if shifted => Some(Action::FontSmaller),
        Key::Slash if mods.shift && physical == Some(Key::Slash) => Some(Action::FontSmaller),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers::NONE;
    const PLAIN: KeyMode = KeyMode { app_cursor: false, mac: false };
    const APP: KeyMode = KeyMode { app_cursor: true, mac: false };

    fn ctrl() -> Modifiers {
        Modifiers { ctrl: true, ..NONE }
    }

    fn key(k: Key, mods: Modifiers) -> Option<Vec<u8>> {
        encode_key(k, mods, PLAIN)
    }

    #[test]
    fn editing_keys() {
        assert_eq!(key(Key::Enter, NONE).unwrap(), b"\r");
        assert_eq!(key(Key::Backspace, NONE).unwrap(), b"\x7f");
        assert_eq!(key(Key::Backspace, ctrl()).unwrap(), b"\x08");
        assert_eq!(key(Key::Tab, NONE).unwrap(), b"\t");
        assert_eq!(key(Key::Tab, Modifiers::SHIFT).unwrap(), b"\x1b[Z");
        assert_eq!(key(Key::Escape, NONE).unwrap(), b"\x1b");
        assert_eq!(key(Key::Enter, Modifiers::ALT).unwrap(), b"\x1b\r");
        assert_eq!(key(Key::Delete, NONE).unwrap(), b"\x1b[3~");
        assert_eq!(key(Key::PageUp, NONE).unwrap(), b"\x1b[5~");
        assert_eq!(key(Key::PageDown, NONE).unwrap(), b"\x1b[6~");
        assert_eq!(key(Key::Insert, NONE).unwrap(), b"\x1b[2~");
    }

    #[test]
    fn cursor_keys_follow_application_mode() {
        assert_eq!(key(Key::ArrowUp, NONE).unwrap(), b"\x1b[A");
        assert_eq!(key(Key::ArrowLeft, NONE).unwrap(), b"\x1b[D");
        assert_eq!(key(Key::Home, NONE).unwrap(), b"\x1b[H");
        assert_eq!(key(Key::End, NONE).unwrap(), b"\x1b[F");
        assert_eq!(encode_key(Key::ArrowUp, NONE, APP).unwrap(), b"\x1bOA");
        assert_eq!(encode_key(Key::ArrowRight, NONE, APP).unwrap(), b"\x1bOC");
        assert_eq!(encode_key(Key::End, NONE, APP).unwrap(), b"\x1bOF");
        // Modifiers always use the CSI form.
        assert_eq!(encode_key(Key::ArrowUp, ctrl(), APP).unwrap(), b"\x1b[1;5A");
        assert_eq!(key(Key::ArrowRight, Modifiers::SHIFT).unwrap(), b"\x1b[1;2C");
        assert_eq!(key(Key::ArrowLeft, Modifiers::ALT).unwrap(), b"\x1b[1;3D");
        assert_eq!(key(Key::Delete, ctrl()).unwrap(), b"\x1b[3;5~");
    }

    #[test]
    fn function_keys() {
        assert_eq!(key(Key::F1, NONE).unwrap(), b"\x1bOP");
        assert_eq!(key(Key::F4, NONE).unwrap(), b"\x1bOS");
        assert_eq!(key(Key::F1, Modifiers::SHIFT).unwrap(), b"\x1b[1;2P");
        assert_eq!(key(Key::F5, NONE).unwrap(), b"\x1b[15~");
        assert_eq!(key(Key::F12, NONE).unwrap(), b"\x1b[24~");
    }

    #[test]
    fn control_letters() {
        assert_eq!(key(Key::C, ctrl()).unwrap(), [3]);
        assert_eq!(key(Key::A, ctrl()).unwrap(), [1]);
        assert_eq!(key(Key::Z, ctrl()).unwrap(), [26]);
        assert_eq!(key(Key::Space, ctrl()).unwrap(), [0]);
        assert_eq!(key(Key::OpenBracket, ctrl()).unwrap(), [0x1b]);
        assert_eq!(key(Key::C, Modifiers { ctrl: true, alt: true, ..NONE }).unwrap(), b"\x1b\x03");
        // Letters without Ctrl arrive as Text.
        assert_eq!(key(Key::C, NONE), None);
        assert_eq!(key(Key::C, Modifiers::SHIFT), None);
        // Cmd combinations on macOS belong to the app.
        assert_eq!(key(Key::C, Modifiers { mac_cmd: true, command: true, ..NONE }), None);
    }

    #[test]
    fn text_and_meta() {
        assert_eq!(encode_text("@", NONE, PLAIN), b"@");
        assert_eq!(encode_text("ö", NONE, PLAIN), "ö".as_bytes());
        assert_eq!(encode_text("x", Modifiers::ALT, PLAIN), b"\x1bx");
        // macOS Option+L is "@" on a German layout: no ESC.
        assert_eq!(encode_text("@", Modifiers::ALT, KeyMode { mac: true, ..PLAIN }), b"@");
    }

    #[test]
    fn paste() {
        assert_eq!(encode_paste("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(encode_paste("x", true), b"\x1b[200~x\x1b[201~");
        assert_eq!(encode_paste("a\x1b[201~b", true), b"\x1b[200~ab\x1b[201~");
        assert_eq!(encode_paste("a\x1bb", false), b"ab");
    }

    #[test]
    fn shortcuts() {
        let ctrl_shift = Modifiers { ctrl: true, shift: true, ..NONE };
        let cmd = Modifiers { mac_cmd: true, command: true, ..NONE };
        assert_eq!(shortcut(Key::T, ctrl_shift, false), Some(Action::NewTab));
        assert_eq!(shortcut(Key::W, ctrl_shift, false), Some(Action::CloseTab));
        assert_eq!(shortcut(Key::D, ctrl_shift, false), Some(Action::SplitRight));
        assert_eq!(shortcut(Key::E, ctrl_shift, false), Some(Action::SplitDown));
        assert_eq!(shortcut(Key::V, ctrl_shift, false), Some(Action::Paste));
        assert_eq!(shortcut(Key::ArrowLeft, ctrl_shift, false), Some(Action::Focus(PaneDirection::Left)));
        assert_eq!(shortcut(Key::PageDown, ctrl(), false), Some(Action::NextTab));
        assert_eq!(shortcut(Key::Insert, Modifiers::SHIFT, false), Some(Action::Paste));
        assert_eq!(shortcut(Key::T, cmd, true), Some(Action::NewTab));
        assert_eq!(shortcut(Key::V, cmd, true), Some(Action::Paste));
        assert_eq!(shortcut(Key::T, cmd, false), None);
        // Plain Ctrl+letters stay with the program.
        assert_eq!(shortcut(Key::T, ctrl(), false), None);
        assert_eq!(shortcut(Key::V, ctrl(), false), None);
        assert_eq!(shortcut(Key::C, ctrl(), false), None);
    }

    #[test]
    fn frame_hud_shortcut() {
        let cmd_opt = Modifiers { mac_cmd: true, command: true, alt: true, ..NONE };
        let ctrl_shift_alt = Modifiers { ctrl: true, shift: true, alt: true, ..NONE };
        assert_eq!(shortcut(Key::F, cmd_opt, true), Some(Action::ToggleFrameHud));
        assert_eq!(shortcut(Key::F, ctrl_shift_alt, false), Some(Action::ToggleFrameHud));
        // Cmd+F stays Find; Cmd+Opt+F needs the Mac.
        assert_eq!(shortcut(Key::F, Modifiers { alt: false, ..cmd_opt }, true), Some(Action::Find));
        assert_eq!(shortcut(Key::F, cmd_opt, false), None);
    }

    #[test]
    fn terminal_shortcuts_dodge_quick_terminal_and_focus() {
        let cmd = Modifiers { mac_cmd: true, command: true, ..NONE };
        let cmd_opt = Modifiers { alt: true, ..cmd };
        let cmd_shift = Modifiers { shift: true, ..cmd };
        let ctrl_shift = Modifiers { ctrl: true, shift: true, ..NONE };
        let ctrl_shift_alt = Modifiers { alt: true, ..ctrl_shift };
        assert_eq!(shortcut(Key::K, cmd, true), Some(Action::ClearScreen));
        assert_eq!(shortcut(Key::K, cmd_shift, true), Some(Action::ToggleQuickTerminal));
        assert_eq!(shortcut(Key::K, cmd_opt, true), Some(Action::ClearScrollback));
        assert_eq!(shortcut(Key::C, cmd_opt, true), Some(Action::CopyLastOutput));
        assert_eq!(shortcut(Key::ArrowUp, cmd_shift, true), Some(Action::JumpToPrompt { back: true }));
        assert_eq!(shortcut(Key::ArrowDown, cmd_shift, true), Some(Action::JumpToPrompt { back: false }));
        assert_eq!(shortcut(Key::ArrowUp, cmd, true), Some(Action::Focus(PaneDirection::Up)));
        assert_eq!(shortcut(Key::K, ctrl_shift, false), Some(Action::ToggleQuickTerminal));
        assert_eq!(shortcut(Key::L, ctrl_shift_alt, false), Some(Action::ClearScreen));
        assert_eq!(shortcut(Key::K, ctrl_shift_alt, false), Some(Action::ClearScrollback));
        assert_eq!(shortcut(Key::C, ctrl_shift_alt, false), Some(Action::CopyLastOutput));
        assert_eq!(shortcut(Key::ArrowUp, ctrl_shift_alt, false), Some(Action::JumpToPrompt { back: true }));
        assert_eq!(shortcut(Key::ArrowUp, ctrl_shift, false), Some(Action::Focus(PaneDirection::Up)));
        // Plain Ctrl+L stays the shell's.
        assert_eq!(shortcut(Key::L, ctrl(), false), None);
    }

    #[test]
    fn workspace_navigation_shortcuts() {
        let cmd = Modifiers { mac_cmd: true, command: true, ..NONE };
        let ctrl = Modifiers { ctrl: true, command: true, ..NONE };
        let ctrl_shift = Modifiers { shift: true, ..ctrl };
        let mac_ctrl = Modifiers { ctrl: true, ..NONE };
        // Quick switcher: Cmd+P on macOS, Ctrl+Shift+G elsewhere.
        assert_eq!(shortcut(Key::P, cmd, true), Some(Action::QuickSwitcher));
        assert_eq!(shortcut(Key::G, ctrl_shift, false), Some(Action::QuickSwitcher));
        // Ctrl+P stays the shell's; Cmd+Shift+P and Ctrl+Shift+P stay the palette's.
        assert_eq!(shortcut(Key::P, ctrl, false), None);
        assert_eq!(shortcut(Key::P, Modifiers { shift: true, ..cmd }, true), None);
        assert_eq!(shortcut(Key::P, ctrl_shift, false), None);
        // Ctrl+Tab cycles forward, Ctrl+Shift+Tab back, on every platform.
        assert_eq!(shortcut(Key::Tab, ctrl, false), Some(Action::CycleWorkspaces { back: false }));
        assert_eq!(shortcut(Key::Tab, mac_ctrl, true), Some(Action::CycleWorkspaces { back: false }));
        assert_eq!(shortcut(Key::Tab, ctrl_shift, false), Some(Action::CycleWorkspaces { back: true }));
        assert_eq!(
            shortcut(Key::Tab, Modifiers { shift: true, ..mac_ctrl }, true),
            Some(Action::CycleWorkspaces { back: true })
        );
        assert_eq!(shortcut(Key::Tab, NONE, false), None);
        assert_eq!(shortcut(Key::Tab, cmd, true), None);
        // Next tab keeps Ctrl+PageDown.
        assert_eq!(shortcut(Key::PageDown, ctrl, false), Some(Action::NextTab));
        // Move workspace: Cmd+Opt+Up/Down on macOS, Ctrl+Alt+Up/Down elsewhere.
        let cmd_opt = Modifiers { alt: true, ..cmd };
        let ctrl_alt = Modifiers { alt: true, ..ctrl };
        assert_eq!(shortcut(Key::ArrowUp, cmd_opt, true), Some(Action::MoveWorkspace { down: false }));
        assert_eq!(shortcut(Key::ArrowDown, cmd_opt, true), Some(Action::MoveWorkspace { down: true }));
        assert_eq!(shortcut(Key::ArrowUp, ctrl_alt, false), Some(Action::MoveWorkspace { down: false }));
        assert_eq!(shortcut(Key::ArrowDown, ctrl_alt, false), Some(Action::MoveWorkspace { down: true }));
        // Cmd+Up still focuses the pane above.
        assert_eq!(shortcut(Key::ArrowUp, cmd, true), Some(Action::Focus(PaneDirection::Up)));
        assert_eq!(shortcut(Key::ArrowUp, cmd_opt, false), None);
    }

    #[test]
    fn workspace_shortcuts() {
        let ctrl_shift = Modifiers { ctrl: true, shift: true, ..NONE };
        let cmd = Modifiers { mac_cmd: true, command: true, ..NONE };
        let cmd_shift = Modifiers { shift: true, ..cmd };
        assert_eq!(shortcut(Key::N, ctrl_shift, false), Some(Action::NewWorkspace));
        assert_eq!(shortcut(Key::N, cmd_shift, true), Some(Action::NewWorkspace));
        assert_eq!(shortcut(Key::N, cmd, true), None);
        assert_eq!(shortcut(Key::N, ctrl(), false), None);
        assert_eq!(shortcut(Key::B, ctrl_shift, false), Some(Action::ToggleSidebar));
        assert_eq!(shortcut(Key::B, cmd, true), Some(Action::ToggleSidebar));
        assert_eq!(shortcut(Key::O, ctrl_shift, false), Some(Action::OpenFolder));
        assert_eq!(shortcut(Key::O, cmd_shift, true), Some(Action::OpenFolder));
        assert_eq!(shortcut(Key::O, cmd, true), None);
        assert_eq!(shortcut(Key::F, ctrl_shift, false), Some(Action::Find));
        assert_eq!(shortcut(Key::F, cmd, true), Some(Action::Find));
        assert_eq!(shortcut(Key::F, ctrl(), false), None);
        assert_eq!(shortcut(Key::B, ctrl(), false), None);

        let ws = |key, physical, mods, mac| workspace_shortcut(key, physical, mods, mac);
        assert_eq!(ws(Key::Num1, Some(Key::Num1), ctrl(), false), Some(Action::SwitchWorkspace(1)));
        assert_eq!(ws(Key::Num9, None, ctrl(), false), Some(Action::SwitchWorkspace(9)));
        assert_eq!(ws(Key::Num3, Some(Key::Num3), cmd, true), Some(Action::SwitchWorkspace(3)));
        // A layout without digits on that row still switches by position.
        assert_eq!(ws(Key::A, Some(Key::Num2), ctrl(), false), Some(Action::SwitchWorkspace(2)));
        // On macOS Ctrl+digit stays with the program; elsewhere Cmd does nothing.
        assert_eq!(ws(Key::Num1, Some(Key::Num1), ctrl(), true), None);
        assert_eq!(ws(Key::Num1, Some(Key::Num1), cmd, false), None);
        assert_eq!(ws(Key::Num0, Some(Key::Num0), ctrl(), false), None);
        assert_eq!(ws(Key::Num1, Some(Key::Num1), ctrl_shift, false), None);
        assert_eq!(ws(Key::Num1, Some(Key::Num1), Modifiers { alt: true, ..ctrl() }, false), None);
        assert_eq!(ws(Key::Num1, Some(Key::Num1), NONE, false), None);
    }

    #[test]
    fn copy_and_scroll_shortcuts() {
        let ctrl_shift = Modifiers { ctrl: true, shift: true, ..NONE };
        let cmd = Modifiers { mac_cmd: true, command: true, ..NONE };
        assert_eq!(shortcut(Key::C, ctrl_shift, false), Some(Action::Copy));
        assert_eq!(shortcut(Key::C, cmd, true), Some(Action::Copy));
        assert_eq!(shortcut(Key::C, Modifiers { shift: true, ..cmd }, true), Some(Action::CopyMode));
        assert_eq!(shortcut(Key::Space, Modifiers { shift: true, ..cmd }, true), Some(Action::QuickSelect));
        assert_eq!(shortcut(Key::Space, ctrl_shift, false), Some(Action::QuickSelect));
        assert_eq!(shortcut(Key::X, ctrl_shift, false), Some(Action::CopyMode));
        assert_eq!(shortcut(Key::X, Modifiers { shift: true, ..cmd }, true), None);
        assert_eq!(shortcut(Key::Space, cmd, true), None);
        assert_eq!(shortcut(Key::PageUp, Modifiers::SHIFT, false), Some(Action::ScrollPageUp));
        assert_eq!(shortcut(Key::PageDown, Modifiers::SHIFT, true), Some(Action::ScrollPageDown));
        // Ctrl+Shift+PageUp still switches tabs; plain PageUp goes to the program.
        assert_eq!(shortcut(Key::PageUp, ctrl_shift, false), Some(Action::PreviousTab));
        assert_eq!(shortcut(Key::PageUp, NONE, false), None);
    }

    #[test]
    fn font_shortcuts_on_us_and_qwertz() {
        let ctrl_shift = Modifiers { ctrl: true, shift: true, ..NONE };
        let cmd = Modifiers { mac_cmd: true, command: true, ..NONE };
        let cmd_shift = Modifiers { shift: true, ..cmd };
        let font = |key, physical, mods, mac| font_shortcut(key, Some(physical), mods, mac);

        // US: Ctrl+Shift+= types "+"; Ctrl+Shift+- types "_" and Ctrl+Shift+0 types ")",
        // which egui has no key for, so they arrive as the physical Minus and Num0.
        assert_eq!(font(Key::Plus, Key::Equals, ctrl_shift, false), Some(Action::FontBigger));
        assert_eq!(font(Key::Equals, Key::Equals, ctrl_shift, false), Some(Action::FontBigger));
        assert_eq!(font(Key::Minus, Key::Minus, ctrl_shift, false), Some(Action::FontSmaller));
        assert_eq!(font(Key::Num0, Key::Num0, ctrl_shift, false), Some(Action::FontReset));

        // QWERTZ: "+" sits at US "]", "-" at US "/", Shift+0 types "=".
        assert_eq!(font(Key::Plus, Key::CloseBracket, ctrl(), false), Some(Action::FontBigger));
        assert_eq!(font(Key::Plus, Key::CloseBracket, ctrl_shift, false), Some(Action::FontBigger));
        assert_eq!(font(Key::Slash, Key::Slash, ctrl_shift, false), Some(Action::FontSmaller));
        assert_eq!(font(Key::Equals, Key::Num0, ctrl_shift, false), Some(Action::FontReset));
        // Ctrl+- without Shift is the program's control code.
        assert_eq!(font(Key::Minus, Key::Slash, ctrl(), false), None);
        assert_eq!(font(Key::Num0, Key::Num0, ctrl(), false), None);
        // US Ctrl+Shift+/ types "?": not a font key.
        assert_eq!(font(Key::Questionmark, Key::Slash, ctrl_shift, false), None);

        // macOS Cmd, with or without Shift, either layout.
        assert_eq!(font(Key::Equals, Key::Equals, cmd, true), Some(Action::FontBigger));
        assert_eq!(font(Key::Plus, Key::CloseBracket, cmd, true), Some(Action::FontBigger));
        assert_eq!(font(Key::Minus, Key::Slash, cmd, true), Some(Action::FontSmaller));
        assert_eq!(font(Key::Num0, Key::Num0, cmd, true), Some(Action::FontReset));
        assert_eq!(font(Key::Equals, Key::Num0, cmd_shift, true), Some(Action::FontReset));
        assert_eq!(font(Key::Equals, Key::Equals, cmd, false), None);
        assert_eq!(font_shortcut(Key::Num0, None, ctrl_shift, false), Some(Action::FontReset));
        assert_eq!(font(Key::Plus, Key::Equals, Modifiers { alt: true, ..ctrl_shift }, false), None);
    }
}
