//! System alerts (NSAlert, zenity) for plain confirmations, through `rfd`.
//! Modal: blocks the frame that asks until a button is clicked.
//!
//! Only where the labels can be shown: macOS always; Linux when `zenity` is
//! on `PATH` (the portal backend answers Cancel when it fails); Windows needs
//! a v6 common-controls manifest for custom labels, so it keeps egui modals.

/// A native alert can be shown here. Never under tests.
pub fn available() -> bool {
    imp::available()
}

/// Shows an alert with 1 to 3 `buttons` (first is the default) and returns the
/// index of the one clicked; `None` when dismissed. `warning` marks it as
/// destructive. The last button is the cancel one for 2 and 3 buttons.
pub fn ask(title: &str, detail: &str, buttons: &[&str], warning: bool) -> Option<usize> {
    use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
    let label = |i: usize| buttons.get(i).map(|b| b.to_string()).unwrap_or_default();
    let kind = match buttons.len() {
        1 => MessageButtons::OkCustom(label(0)),
        2 => MessageButtons::OkCancelCustom(label(0), label(1)),
        3 => MessageButtons::YesNoCancelCustom(label(0), label(1), label(2)),
        _ => return None,
    };
    let result = MessageDialog::new()
        .set_title(title)
        .set_description(detail)
        .set_level(if warning { MessageLevel::Warning } else { MessageLevel::Info })
        .set_buttons(kind)
        .show();
    match result {
        MessageDialogResult::Custom(text) => buttons.iter().position(|b| *b == text),
        MessageDialogResult::Ok | MessageDialogResult::Yes => Some(0),
        MessageDialogResult::No => (buttons.len() == 3).then_some(1),
        MessageDialogResult::Cancel => None,
    }
}

#[cfg(all(not(test), target_os = "macos"))]
mod imp {
    pub fn available() -> bool {
        true
    }
}

#[cfg(all(not(test), target_os = "linux"))]
mod imp {
    use std::sync::OnceLock;

    pub fn available() -> bool {
        static FOUND: OnceLock<bool> = OnceLock::new();
        *FOUND.get_or_init(|| {
            std::env::var_os("PATH")
                .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("zenity").is_file()))
        })
    }
}

#[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
mod imp {
    pub fn available() -> bool {
        false
    }
}
