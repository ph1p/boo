//! Key presses encoded by libghostty-vt, from the terminal's own state:
//! cursor and keypad modes, modifyOtherKeys and the Kitty keyboard flags.
//! Ctrl+Enter, Shift+Tab and friends then send what they send in Ghostty.

use std::ffi::c_void;

use super::ffi;
use crate::terminal::key::{KeyMods, TermKey};

/// An encoder and a reused event, both owned.
pub(super) struct KeyEncoder {
    encoder: ffi::KeyEncoder,
    event: ffi::KeyEvent,
}

impl KeyEncoder {
    pub(super) fn new() -> Self {
        let mut encoder: ffi::KeyEncoder = std::ptr::null_mut();
        let mut event: ffi::KeyEvent = std::ptr::null_mut();
        unsafe {
            let result = ffi::ghostty_key_encoder_new(std::ptr::null(), &mut encoder);
            assert!(result == ffi::SUCCESS && !encoder.is_null(), "ghostty_key_encoder_new failed: {result}");
            let result = ffi::ghostty_key_event_new(std::ptr::null(), &mut event);
            assert!(result == ffi::SUCCESS && !event.is_null(), "ghostty_key_event_new failed: {result}");
        }
        KeyEncoder { encoder, event }
    }

    /// The bytes for pressing `key` with `mods` in terminal `t`, or `None`
    /// when Ghostty sends nothing for it.
    pub(super) fn encode(&mut self, t: ffi::Terminal, key: TermKey, mods: KeyMods) -> Option<Vec<u8>> {
        let (code, unshifted) = key_code(key)?;
        let mut bits = 0;
        for (held, bit) in [
            (mods.shift, ffi::MOD_SHIFT),
            (mods.ctrl, ffi::MOD_CTRL),
            (mods.alt, ffi::MOD_ALT),
            (mods.super_, ffi::MOD_SUPER),
        ] {
            if held {
                bits |= bit;
            }
        }
        unsafe {
            ffi::ghostty_key_encoder_set_from_terminal(self.encoder, t);
            // Option composes text on macOS, but that arrives as text, not
            // here: a key that reaches the encoder with Alt means Alt.
            let as_alt = ffi::OPTION_AS_ALT_TRUE;
            ffi::ghostty_key_encoder_set(
                self.encoder,
                ffi::KEY_ENCODER_OPT_MACOS_OPTION_AS_ALT,
                &as_alt as *const i32 as *const c_void,
            );
            ffi::ghostty_key_event_set_action(self.event, ffi::KEY_ACTION_PRESS);
            ffi::ghostty_key_event_set_key(self.event, code);
            ffi::ghostty_key_event_set_mods(self.event, bits);
            ffi::ghostty_key_event_set_utf8(self.event, ffi::GString { ptr: b"".as_ptr(), len: 0 });
            ffi::ghostty_key_event_set_unshifted_codepoint(self.event, unshifted);
            let mut buf = vec![0u8; 64];
            let mut written = 0usize;
            let mut result =
                ffi::ghostty_key_encoder_encode(self.encoder, self.event, buf.as_mut_ptr(), buf.len(), &mut written);
            if result == ffi::OUT_OF_SPACE {
                buf.resize(written, 0);
                result = ffi::ghostty_key_encoder_encode(
                    self.encoder,
                    self.event,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut written,
                );
            }
            if result != ffi::SUCCESS || written == 0 {
                return None;
            }
            buf.truncate(written);
            Some(buf)
        }
    }
}

impl Drop for KeyEncoder {
    fn drop(&mut self) {
        unsafe {
            ffi::ghostty_key_event_free(self.event);
            ffi::ghostty_key_encoder_free(self.encoder);
        }
    }
}

/// The `GhosttyKey` for `key` and the code point it types unshifted (0 for
/// none).
fn key_code(key: TermKey) -> Option<(i32, u32)> {
    Some(match key {
        TermKey::Enter => (ffi::KEY_ENTER, 0),
        TermKey::Tab => (ffi::KEY_TAB, 0),
        TermKey::Backspace => (ffi::KEY_BACKSPACE, 0),
        TermKey::Escape => (ffi::KEY_ESCAPE, 0),
        TermKey::Up => (ffi::KEY_ARROW_UP, 0),
        TermKey::Down => (ffi::KEY_ARROW_DOWN, 0),
        TermKey::Left => (ffi::KEY_ARROW_LEFT, 0),
        TermKey::Right => (ffi::KEY_ARROW_RIGHT, 0),
        TermKey::Home => (ffi::KEY_HOME, 0),
        TermKey::End => (ffi::KEY_END, 0),
        TermKey::Insert => (ffi::KEY_INSERT, 0),
        TermKey::Delete => (ffi::KEY_DELETE, 0),
        TermKey::PageUp => (ffi::KEY_PAGE_UP, 0),
        TermKey::PageDown => (ffi::KEY_PAGE_DOWN, 0),
        TermKey::F(n @ 1..=12) => (ffi::KEY_F1 + i32::from(n) - 1, 0),
        TermKey::F(_) => return None,
        TermKey::Char(' ') => (ffi::KEY_SPACE, ' ' as u32),
        TermKey::Char(c @ 'a'..='z') => (ffi::KEY_A + (c as i32 - 'a' as i32), c as u32),
        TermKey::Char(c @ '0'..='9') => (ffi::KEY_DIGIT_0 + (c as i32 - '0' as i32), c as u32),
        TermKey::Char(_) => return None,
    })
}
