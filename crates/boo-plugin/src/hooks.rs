//! What plugins hear about outside egui: the host's native OS windows and
//! its exit. A plugin registers a hook in its `register` with
//! [`Registry::on_native_window`](crate::Registry::on_native_window) or
//! [`Registry::on_exit`](crate::Registry::on_exit); the host takes them with
//! [`Registry::hooks`](crate::Registry::hooks) and calls them.

use raw_window_handle::HasWindowHandle;

/// A change to one of the host's native windows.
pub enum NativeWindowEvent<'a> {
    /// The main window, every frame: what embedded native views attach to.
    Main(&'a dyn HasWindowHandle),
    /// The OS window behind `viewport`, once it is known.
    Viewport(egui::ViewportId, &'a dyn HasWindowHandle),
    /// `viewport`'s window is about to close.
    ViewportClosed(egui::ViewportId),
}

/// The hooks the plugins registered, for the host to call.
#[derive(Default)]
pub struct Hooks {
    pub(crate) native_window: Vec<fn(&NativeWindowEvent)>,
    pub(crate) exit: Vec<fn()>,
}

impl Hooks {
    /// Tells the plugins about a native window.
    pub fn native_window(&self, event: &NativeWindowEvent) {
        for hook in &self.native_window {
            hook(event);
        }
    }

    /// Lets the plugins clean up before the app quits: close connections,
    /// stop helper processes.
    pub fn exit(&self) {
        for hook in &self.exit {
            hook();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::Registry;

    use super::*;

    static EXITS: AtomicUsize = AtomicUsize::new(0);
    static CLOSED: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn the_host_calls_what_the_plugins_registered() {
        let mut registry = Registry::default();
        registry.on_exit(|| {
            EXITS.fetch_add(1, Ordering::SeqCst);
        });
        registry.on_native_window(|event| {
            if let NativeWindowEvent::ViewportClosed(_) = event {
                CLOSED.fetch_add(1, Ordering::SeqCst);
            }
        });
        let hooks = registry.take_hooks();
        hooks.native_window(&NativeWindowEvent::ViewportClosed(egui::ViewportId::ROOT));
        hooks.exit();
        assert_eq!((EXITS.load(Ordering::SeqCst), CLOSED.load(Ordering::SeqCst)), (1, 1));
    }
}
