//! Text that macOS inserts without a key press: the Emoji & Symbols picker,
//! dictation and text services. winit only reports text that comes from a key
//! press or ends an input method's composition, so it drops these insertions
//! and an emoji picked for a name never arrives. [`install`] catches them on
//! winit's view and [`drain`] hands them to egui as typed text.

use std::sync::Mutex;

use eframe::egui;

static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Catches insertions on winit's view from now on. Call once, after the first
/// window exists. A no-op off macOS.
pub fn install(ctx: &egui::Context) {
    #[cfg(target_os = "macos")]
    mac::install(ctx);
    #[cfg(not(target_os = "macos"))]
    let _ = ctx;
}

/// Moves the text inserted since the last frame into `input` as typed text.
pub fn drain(input: &mut egui::RawInput) {
    let Ok(mut pending) = PENDING.lock() else { return };
    if pending.is_empty() {
        return;
    }
    input.events.extend(pending.drain(..).map(egui::Event::Text));
}

#[cfg(target_os = "macos")]
fn push(text: String) {
    if let Ok(mut pending) = PENDING.lock() {
        pending.push(text);
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::Cell;
    use std::ffi::{c_char, CStr};
    use std::sync::OnceLock;

    use eframe::egui;
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::{class, msg_send, sel};

    /// The layout of `NSRange`, passed through untouched.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Range {
        location: usize,
        length: usize,
    }

    type KeyDown = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
    type InsertText = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, Range);

    struct Originals {
        key_down: KeyDown,
        insert_text: InsertText,
    }

    static ORIGINALS: OnceLock<Originals> = OnceLock::new();
    static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

    thread_local! {
        /// Inside winit's `keyDown:`, where winit reports the text itself.
        static IN_KEY_DOWN: Cell<bool> = const { Cell::new(false) };
    }

    pub fn install(ctx: &egui::Context) {
        let _ = CONTEXT.set(ctx.clone());
        if ORIGINALS.get().is_some() {
            return;
        }
        let Some(view) = AnyClass::get(c"WinitView") else {
            return;
        };
        let (Some(key_down), Some(insert_text)) =
            (view.instance_method(sel!(keyDown:)), view.instance_method(sel!(insertText:replacementRange:)))
        else {
            return;
        };
        // SAFETY: each replacement has the signature of the method it
        // replaces, and calls the original it saved before the swap.
        unsafe {
            let originals = Originals {
                key_down: std::mem::transmute::<Imp, KeyDown>(key_down.implementation()),
                insert_text: std::mem::transmute::<Imp, InsertText>(insert_text.implementation()),
            };
            if ORIGINALS.set(originals).is_err() {
                return;
            }
            key_down.set_implementation(std::mem::transmute::<KeyDown, Imp>(key_down_hook));
            insert_text.set_implementation(std::mem::transmute::<InsertText, Imp>(insert_text_hook));
        }
    }

    unsafe extern "C-unwind" fn key_down_hook(this: *mut AnyObject, cmd: Sel, event: *mut AnyObject) {
        let Some(originals) = ORIGINALS.get() else { return };
        let outer = IN_KEY_DOWN.with(|flag| flag.replace(true));
        // SAFETY: the arguments are the ones AppKit passed in.
        unsafe { (originals.key_down)(this, cmd, event) };
        IN_KEY_DOWN.with(|flag| flag.set(outer));
    }

    unsafe extern "C-unwind" fn insert_text_hook(this: *mut AnyObject, cmd: Sel, text: *mut AnyObject, range: Range) {
        let Some(originals) = ORIGINALS.get() else { return };
        // SAFETY: `this` is a live WinitView and `text` an NSString or
        // NSAttributedString, as `insertText:replacementRange:` promises.
        unsafe {
            let marked: Bool = msg_send![this, hasMarkedText];
            if !IN_KEY_DOWN.with(Cell::get) && !marked.as_bool() {
                if let Some(text) = string(text).filter(|t| !t.chars().any(char::is_control)) {
                    super::push(text);
                    if let Some(ctx) = CONTEXT.get() {
                        ctx.request_repaint();
                    }
                }
            }
            (originals.insert_text)(this, cmd, text, range);
        }
    }

    /// The text of an NSString or NSAttributedString.
    unsafe fn string(text: *mut AnyObject) -> Option<String> {
        if text.is_null() {
            return None;
        }
        // SAFETY: `text` is a live NSString or NSAttributedString.
        unsafe {
            let attributed: Bool = msg_send![text, isKindOfClass: class!(NSAttributedString)];
            let plain: *mut AnyObject = if attributed.as_bool() { msg_send![text, string] } else { text };
            if plain.is_null() {
                return None;
            }
            let utf8: *const c_char = msg_send![plain, UTF8String];
            (!utf8.is_null()).then(|| CStr::from_ptr(utf8).to_string_lossy().into_owned())
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn inserted_text_arrives_once_as_typed_text() {
        push("🦀".into());
        let mut input = egui::RawInput::default();
        drain(&mut input);
        assert!(matches!(input.events.as_slice(), [egui::Event::Text(text)] if text == "🦀"));
        let mut again = egui::RawInput::default();
        drain(&mut again);
        assert!(again.events.is_empty());
    }
}
