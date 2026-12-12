//! Paths dragged out of a panel.
//!
//! A panel (the file tree) starts a drag with [`start`]; the host reads
//! [`payload`] each frame and, when the pointer lets go over a terminal pane,
//! types the shell-quoted paths into it. The payload rides on egui's
//! [`egui::DragAndDrop`], which drops it at the end of the frame the pointer
//! is released in.

use egui::{Context, DragAndDrop};

/// File system paths being dragged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraggedPaths(pub Vec<String>);

/// Starts dragging `paths`.
pub fn start(ctx: &Context, paths: Vec<String>) {
    if !paths.is_empty() {
        DragAndDrop::set_payload(ctx, DraggedPaths(paths));
    }
}

/// The paths being dragged, if any.
pub fn payload(ctx: &Context) -> Option<Vec<String>> {
    DragAndDrop::payload::<DraggedPaths>(ctx).map(|p| p.0.clone())
}

/// Drops the drag without delivering it.
pub fn cancel(ctx: &Context) {
    DragAndDrop::clear_payload(ctx);
}

pub use crate::host::shell_quote;

/// `paths` quoted and joined by spaces, with a trailing space so the next
/// word does not stick to the last path.
pub fn shell_words(paths: &[String]) -> String {
    let mut out = paths.iter().map(|p| shell_quote(p)).collect::<Vec<_>>().join(" ");
    if !out.is_empty() {
        out.push(' ');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_only_what_needs_it() {
        assert_eq!(shell_quote("/usr/bin/env"), "/usr/bin/env");
        assert_eq!(shell_quote("/tmp/a b"), "'/tmp/a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote("$HOME"), "'$HOME'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn joins_words_with_a_trailing_space() {
        assert_eq!(shell_words(&["a".into(), "b c".into()]), "a 'b c' ");
        assert_eq!(shell_words(&[]), "");
    }

    #[test]
    fn payload_round_trips() {
        let ctx = Context::default();
        assert_eq!(payload(&ctx), None);
        start(&ctx, vec!["/a".into()]);
        assert_eq!(payload(&ctx), Some(vec!["/a".to_string()]));
        cancel(&ctx);
        assert_eq!(payload(&ctx), None);
    }
}
