//! Keyboard input to PTY bytes, and the app's own shortcuts.
//!
//! Printable characters come from egui's `Text` events, which carry what the
//! keyboard layout produced (AltGr on QWERTZ gives `@ [ ] { }`). `Key` events only
//! encode keys without text: Enter, arrows, function keys and Ctrl combinations.

use boo_core::PaneDirection;
use boo_term::{KeyMods, TermKey};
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

/// `key` with `mods` as the terminal core takes it, for keys
/// [`encode_key`] encodes too: named keys always, letters, digits and space
/// only under Ctrl (otherwise they arrive as text). `None` under Cmd, which
/// never reaches the program.
pub fn term_key(key: Key, mods: Modifiers) -> Option<(TermKey, KeyMods)> {
    if mods.mac_cmd {
        return None;
    }
    let key = match key {
        Key::Enter => TermKey::Enter,
        Key::Tab => TermKey::Tab,
        Key::Backspace => TermKey::Backspace,
        Key::Escape => TermKey::Escape,
        Key::ArrowUp => TermKey::Up,
        Key::ArrowDown => TermKey::Down,
        Key::ArrowLeft => TermKey::Left,
        Key::ArrowRight => TermKey::Right,
        Key::Home => TermKey::Home,
        Key::End => TermKey::End,
        Key::Insert => TermKey::Insert,
        Key::Delete => TermKey::Delete,
        Key::PageUp => TermKey::PageUp,
        Key::PageDown => TermKey::PageDown,
        Key::F1 => TermKey::F(1),
        Key::F2 => TermKey::F(2),
        Key::F3 => TermKey::F(3),
        Key::F4 => TermKey::F(4),
        Key::F5 => TermKey::F(5),
        Key::F6 => TermKey::F(6),
        Key::F7 => TermKey::F(7),
        Key::F8 => TermKey::F(8),
        Key::F9 => TermKey::F(9),
        Key::F10 => TermKey::F(10),
        Key::F11 => TermKey::F(11),
        Key::F12 => TermKey::F(12),
        Key::Space if mods.ctrl => TermKey::Char(' '),
        _ if mods.ctrl => {
            let mut chars = key.name().chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii_alphanumeric() => TermKey::Char(c.to_ascii_lowercase()),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some((key, KeyMods { shift: mods.shift, ctrl: mods.ctrl, alt: mods.alt, super_: false }))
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
    /// Pick a folder and open it as a new workspace.
    OpenFolder,
    /// Search the focused terminal's output.
    Find,
    /// Write a multiline script over the focused terminal, then run it.
    ComposeScript,
    /// Show the workspace for Ctrl/Cmd+digit `1..=9` (see `workspaces::workspace_for_digit`).
    SwitchWorkspace(u8),
    /// Show the workspace shown before this one; again toggles back.
    WorkspaceBack,
    /// Move a cursor over the output with vi keys, select and yank.
    CopyMode,
    /// Label the URLs, paths, hashes, IPs and UUIDs in view to copy one.
    QuickSelect,
    /// Move the focused pane into a window of its own (`detached-panes`).
    DetachPane,
    /// Put the pane detached last back in the main window.
    AttachPane,
    /// Show, focus or hide the quick terminal (`quick-terminal`).
    ToggleQuickTerminal,
    /// Show or hide the frame-time HUD (fps, p50/p99 frame time).
    ToggleFrameHud,
    /// Show or hide the shortcut cheatsheet (`chrome::cheatsheet`).
    ToggleCheatsheet,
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
    /// Open the home page in a new browser tab.
    NewBrowserTab,
    /// Close the focused pane with its tabs, unless it is the only one.
    ClosePane,
    /// Fill the workspace with the focused pane, or restore the splits.
    ZoomPane,
    /// Give every split in the workspace equal room.
    EqualizeSplits,
    /// Lift the focused pane out of the layout into a floating one.
    FloatPane,
    /// Put the focused floating pane back in the layout.
    DockPane,
    /// Fold the focused pane away to the strip at the bottom.
    MinimisePane,
    /// Bring every minimised pane back.
    RestoreMinimised,
    ToggleFullScreen,
    /// Close the window (asks first when it has running work).
    CloseWindow,
    /// Scroll the focused terminal to the top of its history.
    ScrollToTop,
    /// Scroll the focused terminal back to the live screen.
    ScrollToBottom,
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
    /// Reopen the tab or pane closed last.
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
    /// New workspaces in this folder (or, `global`, in any folder without
    /// its own) open with this layout, islands included.
    SaveLayout {
        global: bool,
    },
    /// Drop the layout `SaveLayout` saved: new workspaces open plain.
    ForgetLayout {
        global: bool,
    },
    /// Put the sidebar column back as last saved, for this folder and the
    /// global one.
    RevertLayout,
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

/// The app shortcut for a key press, if any, from the keymap (see
/// [`crate::keymap`]): the defaults of the platform and the user's overrides.
/// Modifiers match exactly, so Cmd+D and Cmd+Shift+D are two keys. Keys QWERTZ
/// moves only match through their physical position, which this entry point
/// does not have: use `chrome::input::resolve_key` for those.
pub fn shortcut(key: Key, mods: Modifiers, mac: bool) -> Option<Action> {
    crate::keymap::keymap_for(mac).resolve(key, None, mods)
}

/// Workspace switching (Cmd+1..9, Ctrl+1..9 elsewhere, or the HUD digits when
/// `digitKeysSelect` is `tab`), from the keymap. The digit comes from the key's
/// US position when known, so layouts whose digit row needs Shift (AZERTY)
/// still switch.
pub fn workspace_shortcut(key: Key, physical: Option<Key>, mods: Modifiers, mac: bool) -> Option<Action> {
    crate::keymap::keymap_for(mac)
        .resolve(key, physical, mods)
        .filter(|action| matches!(action, Action::SwitchWorkspace(_)))
}

/// Font size shortcuts: Ctrl+Shift+`=`/`-`/`0`, and on macOS Cmd+`+`/`-` and
/// Cmd+Shift+`0`.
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
    // Reset needs Shift on both: Cmd+0 shows the previous workspace.
    if physical == Some(Key::Num0) || (key == Key::Num0 && physical.is_none()) {
        return mods.shift.then_some(Action::FontReset);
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

    #[test]
    fn term_key_takes_named_keys_and_ctrl_combos_only() {
        let ctrl = Modifiers { ctrl: true, ..NONE };
        assert_eq!(term_key(Key::Enter, ctrl), Some((TermKey::Enter, KeyMods { ctrl: true, ..KeyMods::default() })));
        assert_eq!(term_key(Key::A, ctrl).map(|k| k.0), Some(TermKey::Char('a')));
        assert_eq!(term_key(Key::Num5, ctrl).map(|k| k.0), Some(TermKey::Char('5')));
        assert_eq!(term_key(Key::Space, ctrl).map(|k| k.0), Some(TermKey::Char(' ')));
        assert_eq!(term_key(Key::A, NONE), None, "plain letters arrive as text");
        assert_eq!(term_key(Key::OpenBracket, ctrl), None, "left to the legacy encoder");
        assert_eq!(term_key(Key::Enter, Modifiers { mac_cmd: true, ..NONE }), None);
    }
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

    const CMD: Modifiers = Modifiers { mac_cmd: true, command: true, ctrl: false, alt: false, shift: false };
    const CTRL_SHIFT: Modifiers = Modifiers { ctrl: true, shift: true, command: true, mac_cmd: false, alt: false };

    #[test]
    fn shortcuts() {
        let cmd = CMD;
        assert_eq!(shortcut(Key::T, CTRL_SHIFT, false), Some(Action::NewTab));
        assert_eq!(shortcut(Key::W, CTRL_SHIFT, false), Some(Action::CloseTab));
        assert_eq!(shortcut(Key::D, CTRL_SHIFT, false), Some(Action::SplitRight));
        assert_eq!(shortcut(Key::E, CTRL_SHIFT, false), Some(Action::SplitDown));
        assert_eq!(shortcut(Key::V, CTRL_SHIFT, false), Some(Action::Paste));
        assert_eq!(shortcut(Key::ArrowLeft, CTRL_SHIFT, false), Some(Action::Focus(PaneDirection::Left)));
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
    fn shift_picks_a_different_command() {
        let cmd_shift = Modifiers { shift: true, ..CMD };
        assert_eq!(shortcut(Key::D, CMD, true), Some(Action::SplitRight));
        assert_eq!(shortcut(Key::D, cmd_shift, true), Some(Action::SplitDown));
        assert_eq!(shortcut(Key::E, CMD, true), Some(Action::SplitDown));
        assert_eq!(shortcut(Key::W, CMD, true), Some(Action::CloseTab));
        assert_eq!(shortcut(Key::W, cmd_shift, true), Some(Action::CloseWindow));
        assert_eq!(shortcut(Key::T, cmd_shift, true), Some(Action::UndoClose));
        assert_eq!(shortcut(Key::T, Modifiers { alt: true, ..CMD }, true), Some(Action::NewBrowserTab));
        // Shift does not turn Find or the sidebar toggle into themselves.
        assert_eq!(shortcut(Key::F, cmd_shift, true), None);
        assert_eq!(shortcut(Key::B, cmd_shift, true), None);
        // Off macOS the unshifted Ctrl chord is not the shifted one's action.
        assert_eq!(shortcut(Key::D, ctrl(), false), None);
        assert_eq!(shortcut(Key::W, ctrl(), false), None);
    }

    #[test]
    fn frame_hud_shortcut() {
        let cmd_opt = Modifiers { alt: true, ..CMD };
        let ctrl_shift_alt = Modifiers { alt: true, ..CTRL_SHIFT };
        assert_eq!(shortcut(Key::F, cmd_opt, true), Some(Action::ToggleFrameHud));
        assert_eq!(shortcut(Key::F, ctrl_shift_alt, false), Some(Action::ToggleFrameHud));
        // Cmd+F stays Find; Cmd+Opt+F needs the Mac.
        assert_eq!(shortcut(Key::F, CMD, true), Some(Action::Find));
        assert_eq!(shortcut(Key::F, cmd_opt, false), None);
    }

    #[test]
    fn terminal_shortcuts_dodge_quick_terminal_and_focus() {
        let cmd_opt = Modifiers { alt: true, ..CMD };
        let cmd_shift = Modifiers { shift: true, ..CMD };
        let ctrl_shift_alt = Modifiers { alt: true, ..CTRL_SHIFT };
        assert_eq!(shortcut(Key::K, CMD, true), Some(Action::ClearScreen));
        assert_eq!(shortcut(Key::K, cmd_shift, true), Some(Action::ToggleQuickTerminal));
        assert_eq!(shortcut(Key::K, cmd_opt, true), Some(Action::ClearScrollback));
        assert_eq!(shortcut(Key::C, cmd_opt, true), Some(Action::CopyLastOutput));
        assert_eq!(shortcut(Key::ArrowUp, cmd_shift, true), Some(Action::JumpToPrompt { back: true }));
        assert_eq!(shortcut(Key::ArrowDown, cmd_shift, true), Some(Action::JumpToPrompt { back: false }));
        assert_eq!(shortcut(Key::ArrowUp, CMD, true), Some(Action::Focus(PaneDirection::Up)));
        assert_eq!(shortcut(Key::K, CTRL_SHIFT, false), Some(Action::ToggleQuickTerminal));
        assert_eq!(shortcut(Key::L, ctrl_shift_alt, false), Some(Action::ClearScreen));
        assert_eq!(shortcut(Key::K, ctrl_shift_alt, false), Some(Action::ClearScrollback));
        assert_eq!(shortcut(Key::C, ctrl_shift_alt, false), Some(Action::CopyLastOutput));
        assert_eq!(shortcut(Key::ArrowUp, ctrl_shift_alt, false), Some(Action::JumpToPrompt { back: true }));
        assert_eq!(shortcut(Key::ArrowUp, CTRL_SHIFT, false), Some(Action::Focus(PaneDirection::Up)));
        // Plain Ctrl+L stays the shell's.
        assert_eq!(shortcut(Key::L, ctrl(), false), None);
    }

    #[test]
    fn workspace_navigation_shortcuts() {
        let ctrl = Modifiers { ctrl: true, command: true, ..NONE };
        let mac_ctrl = Modifiers { ctrl: true, ..NONE };
        // Quick switcher: Cmd+P on macOS, Ctrl+Shift+G elsewhere.
        assert_eq!(shortcut(Key::P, CMD, true), Some(Action::QuickSwitcher));
        assert_eq!(shortcut(Key::G, CTRL_SHIFT, false), Some(Action::QuickSwitcher));
        // Ctrl+P stays the shell's; Cmd+Shift+P and Ctrl+Shift+P stay the palette's.
        assert_eq!(shortcut(Key::P, ctrl, false), None);
        assert_eq!(shortcut(Key::P, Modifiers { shift: true, ..CMD }, true), None);
        assert_eq!(shortcut(Key::P, CTRL_SHIFT, false), None);
        // Ctrl+Tab cycles forward, Ctrl+Shift+Tab back, on every platform.
        assert_eq!(shortcut(Key::Tab, ctrl, false), Some(Action::CycleWorkspaces { back: false }));
        assert_eq!(shortcut(Key::Tab, mac_ctrl, true), Some(Action::CycleWorkspaces { back: false }));
        assert_eq!(shortcut(Key::Tab, CTRL_SHIFT, false), Some(Action::CycleWorkspaces { back: true }));
        assert_eq!(
            shortcut(Key::Tab, Modifiers { shift: true, ..mac_ctrl }, true),
            Some(Action::CycleWorkspaces { back: true })
        );
        assert_eq!(shortcut(Key::Tab, NONE, false), None);
        assert_eq!(shortcut(Key::Tab, CMD, true), None);
        // Next tab keeps Ctrl+PageDown.
        assert_eq!(shortcut(Key::PageDown, ctrl, false), Some(Action::NextTab));
        // Move workspace: Cmd+Opt+Up/Down on macOS, Ctrl+Alt+Up/Down elsewhere.
        let cmd_opt = Modifiers { alt: true, ..CMD };
        let ctrl_alt = Modifiers { alt: true, ..ctrl };
        assert_eq!(shortcut(Key::ArrowUp, cmd_opt, true), Some(Action::MoveWorkspace { down: false }));
        assert_eq!(shortcut(Key::ArrowDown, cmd_opt, true), Some(Action::MoveWorkspace { down: true }));
        assert_eq!(shortcut(Key::ArrowUp, ctrl_alt, false), Some(Action::MoveWorkspace { down: false }));
        assert_eq!(shortcut(Key::ArrowDown, ctrl_alt, false), Some(Action::MoveWorkspace { down: true }));
        // Cmd+Up still focuses the pane above.
        assert_eq!(shortcut(Key::ArrowUp, CMD, true), Some(Action::Focus(PaneDirection::Up)));
        assert_eq!(shortcut(Key::ArrowUp, cmd_opt, false), None);
    }

    #[test]
    fn workspace_shortcuts() {
        let cmd = CMD;
        let cmd_shift = Modifiers { shift: true, ..cmd };
        assert_eq!(shortcut(Key::N, CTRL_SHIFT, false), Some(Action::NewWorkspace));
        assert_eq!(shortcut(Key::N, cmd_shift, true), Some(Action::NewWorkspace));
        assert_eq!(shortcut(Key::N, ctrl(), false), None);
        assert_eq!(shortcut(Key::B, CTRL_SHIFT, false), Some(Action::ToggleSidebar));
        assert_eq!(shortcut(Key::B, cmd, true), Some(Action::ToggleSidebar));
        assert_eq!(shortcut(Key::O, CTRL_SHIFT, false), Some(Action::OpenFolder));
        assert_eq!(shortcut(Key::O, cmd_shift, true), Some(Action::OpenFolder));
        assert_eq!(shortcut(Key::O, cmd, true), None);
        assert_eq!(shortcut(Key::F, CTRL_SHIFT, false), Some(Action::Find));
        assert_eq!(shortcut(Key::F, cmd, true), Some(Action::Find));
        assert_eq!(shortcut(Key::F, ctrl(), false), None);
        assert_eq!(shortcut(Key::B, ctrl(), false), None);

        let ws = |key, physical, mods, mac| workspace_shortcut(key, physical, mods, mac);
        assert_eq!(ws(Key::Num1, Some(Key::Num1), ctrl(), false), Some(Action::SwitchWorkspace(1)));
        assert_eq!(ws(Key::Num9, None, ctrl(), false), Some(Action::SwitchWorkspace(9)));
        assert_eq!(ws(Key::Num3, Some(Key::Num3), cmd, true), Some(Action::SwitchWorkspace(3)));
        // A layout without digits on that row still switches by position.
        assert_eq!(ws(Key::A, Some(Key::Num2), ctrl(), false), Some(Action::SwitchWorkspace(2)));
        // On macOS Ctrl+digit is a bookmark, not a workspace; elsewhere Cmd does nothing.
        assert_eq!(ws(Key::Num1, Some(Key::Num1), ctrl(), true), None);
        assert_eq!(ws(Key::Num1, Some(Key::Num1), cmd, false), None);
        assert_eq!(ws(Key::Num0, Some(Key::Num0), ctrl(), false), None);
        assert_eq!(ws(Key::Num1, Some(Key::Num1), CTRL_SHIFT, false), None);
        assert_eq!(ws(Key::Num1, Some(Key::Num1), Modifiers { alt: true, ..ctrl() }, false), None);
        assert_eq!(ws(Key::Num1, Some(Key::Num1), NONE, false), None);
    }

    #[test]
    fn copy_and_scroll_shortcuts() {
        let cmd = CMD;
        assert_eq!(shortcut(Key::C, CTRL_SHIFT, false), Some(Action::Copy));
        assert_eq!(shortcut(Key::C, cmd, true), Some(Action::Copy));
        assert_eq!(shortcut(Key::C, Modifiers { shift: true, ..cmd }, true), Some(Action::CopyMode));
        assert_eq!(shortcut(Key::Space, Modifiers { shift: true, ..cmd }, true), Some(Action::QuickSelect));
        assert_eq!(shortcut(Key::Space, CTRL_SHIFT, false), Some(Action::QuickSelect));
        assert_eq!(shortcut(Key::X, CTRL_SHIFT, false), Some(Action::CopyMode));
        assert_eq!(shortcut(Key::Space, cmd, true), None);
        assert_eq!(shortcut(Key::PageUp, Modifiers::SHIFT, false), Some(Action::ScrollPageUp));
        assert_eq!(shortcut(Key::PageDown, Modifiers::SHIFT, true), Some(Action::ScrollPageDown));
        assert_eq!(shortcut(Key::Home, cmd, true), Some(Action::ScrollToTop));
        assert_eq!(shortcut(Key::End, cmd, true), Some(Action::ScrollToBottom));
        // Ctrl+Shift+PageUp still switches tabs; plain PageUp goes to the program.
        assert_eq!(shortcut(Key::PageUp, CTRL_SHIFT, false), Some(Action::PreviousTab));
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
        // Cmd+0 is Workspace Back: the reset takes Shift.
        assert_eq!(font(Key::Num0, Key::Num0, cmd, true), None);
        assert_eq!(font(Key::Num0, Key::Num0, cmd_shift, true), Some(Action::FontReset));
        assert_eq!(font(Key::Equals, Key::Num0, cmd_shift, true), Some(Action::FontReset));
        assert_eq!(font(Key::Equals, Key::Equals, cmd, false), None);
        assert_eq!(font_shortcut(Key::Num0, None, ctrl_shift, false), Some(Action::FontReset));
        assert_eq!(font(Key::Plus, Key::Equals, Modifiers { alt: true, ..ctrl_shift }, false), None);
    }
}
