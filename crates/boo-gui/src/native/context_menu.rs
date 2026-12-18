//! Context menus: shows the menu a panel or a chrome part asked for with
//! [`boo_plugin::menu::ContextMenu::show`].
//!
//! On macOS and Windows the menu is native (muda's popup at the pointer);
//! its clicks come back through the menu bar's event handler as muda ids,
//! which [`IdMap`] turns back into the owner and item id. Elsewhere, or when
//! the native menu bar failed to install, the styled egui popup in
//! [`boo_plugin::menu::popup`] stands in.

use std::collections::HashMap;

use eframe::egui;

use boo_plugin::menu::{self, popup};

/// The prefix of every context menu item's muda id, so the ids never collide
/// with the menu bar's.
const PREFIX: &str = "boo.ctx";

/// Muda ids for the items of the latest native menu, and back. Each menu
/// gets a new generation, so a late click from an older menu matches nothing.
#[derive(Debug, Default)]
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
pub struct IdMap {
    generation: u64,
    items: HashMap<String, (egui::Id, String)>,
}

#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
impl IdMap {
    /// Forgets the previous menu's ids.
    pub fn reset(&mut self) {
        self.generation += 1;
        self.items.clear();
    }

    /// A muda id for `item` in `owner`'s menu.
    pub fn insert(&mut self, owner: egui::Id, item: &str) -> String {
        let id = format!("{PREFIX}.{}.{}", self.generation, self.items.len());
        self.items.insert(id.clone(), (owner, item.to_string()));
        id
    }

    /// The owner and item id behind a muda id.
    pub fn resolve(&self, id: &str) -> Option<(egui::Id, String)> {
        self.items.get(id).cloned()
    }
}

/// Context menus waiting to be shown, and the latest native one.
#[derive(Default)]
pub struct ContextMenus {
    ids: IdMap,
    /// The menu on screen (Windows reports its click after the popup call
    /// returns), kept alive until the next one.
    #[cfg(any(target_os = "macos", windows))]
    native: Option<muda::Menu>,
}

impl ContextMenus {
    /// Routes native clicks (`ids` from [`super::menu::MenuBar::take_others`])
    /// to the menus' owners.
    pub fn deliver(&mut self, ctx: &egui::Context, ids: Vec<String>) {
        for id in ids {
            if let Some((owner, item)) = self.ids.resolve(&id) {
                menu::deliver(ctx, owner, item);
            }
        }
    }

    /// Shows the menu requested this frame in the window it came from
    /// (`window_of` gives a viewport's OS window): natively at the click when
    /// `native` and the platform has one, else as that window's egui popup.
    /// Then draws the current window's popup. Call from the root pass, after
    /// every window was drawn; other windows draw their popup themselves
    /// ([`popup::draw`]).
    pub fn present<'w>(
        &mut self,
        ctx: &egui::Context,
        native: bool,
        window_of: impl FnOnce(egui::ViewportId) -> Option<&'w dyn raw_window_handle::HasWindowHandle>,
    ) {
        if let Some(request) = menu::take_request(ctx) {
            let window = window_of(request.viewport);
            if !(native && window.is_some_and(|window| self.show_native(ctx, window, &request))) {
                popup::open(ctx, request);
            }
        }
        popup::draw(ctx);
    }

    #[cfg(any(target_os = "macos", windows))]
    fn show_native(
        &mut self,
        ctx: &egui::Context,
        window: &dyn raw_window_handle::HasWindowHandle,
        request: &menu::MenuRequest,
    ) -> bool {
        use muda::ContextMenu as _;
        use raw_window_handle::RawWindowHandle;

        let Ok(handle) = window.window_handle() else { return false };
        self.ids.reset();
        let built = muda::Menu::new();
        if !fill(&mut self.ids, request.owner, &request.menu.entries, &|item| built.append(item)) {
            return false;
        }
        popup::close_in(ctx, request.viewport);
        // The click point in the window's content view, in logical points
        // from its top-left corner: the menu opens there, in that window.
        let at = request.pos * ctx.zoom_factor();
        let (x, y) = (f64::from(at.x), f64::from(at.y));
        let position = |y: f64| Some(muda::dpi::Position::Logical(muda::dpi::LogicalPosition::new(x, y)));
        match handle.as_raw() {
            #[cfg(target_os = "macos")]
            RawWindowHandle::AppKit(appkit) => {
                // SAFETY: the handle's view is the live content view of the
                // menu's window, on the main thread; retaining it keeps it
                // alive until the deferred popup ran.
                let Some(view) =
                    (unsafe { objc2::rc::Retained::retain(appkit.ns_view.as_ptr().cast::<objc2_app_kit::NSView>()) })
                else {
                    return false;
                };
                // muda mirrors y against the view height (it assumes an
                // unflipped view), but winit's view is flipped: pass the
                // mirrored y so the two flips cancel.
                let at = position(view.frame().size.height - y);
                let menu = built.clone();
                // SAFETY: the view is retained and the block runs on the main
                // thread. The popup runs its own loop and returns when the
                // menu closes; its click arrives through the menu bar's
                // event handler.
                defer(move || unsafe {
                    menu.show_context_menu_for_nsview(objc2::rc::Retained::as_ptr(&view).cast(), at);
                });
            }
            #[cfg(windows)]
            RawWindowHandle::Win32(win32) => {
                // SAFETY: the handle is the menu's live window, on its thread.
                unsafe { built.show_context_menu_for_hwnd(win32.hwnd.get(), position(y)) };
            }
            _ => return false,
        }
        self.native = Some(built);
        true
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn show_native(
        &mut self,
        _ctx: &egui::Context,
        _window: &dyn raw_window_handle::HasWindowHandle,
        _request: &menu::MenuRequest,
    ) -> bool {
        false
    }
}

/// Runs `work` on the main run loop once the current winit event handler has
/// returned.
///
/// A popup opened inside the handler runs a nested loop while the handler is
/// still borrowed. Winit queues events that arrive meanwhile as run-loop
/// blocks, and an OS drag over the window (a file from Finder) makes AppKit
/// run those blocks inside that loop: winit then panics on the re-entered
/// handler, and the panic aborts the app. Deferred, the popup's loop runs
/// with the handler free. Default mode only, like winit's own queue, so the
/// block never runs inside another modal loop.
#[cfg(target_os = "macos")]
fn defer(work: impl FnOnce() + 'static) {
    use std::cell::Cell;
    use std::ffi::c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFRunLoopDefaultMode: *const c_void;
        fn CFRunLoopGetMain() -> *mut c_void;
        fn CFRunLoopPerformBlock(run_loop: *mut c_void, mode: *const c_void, block: &block2::Block<dyn Fn()>);
        fn CFRunLoopWakeUp(run_loop: *mut c_void);
    }

    let work = Cell::new(Some(work));
    let block = block2::RcBlock::new(move || {
        if let Some(work) = work.take() {
            work();
        }
    });
    // SAFETY: the main run loop lives as long as the app; the mode is a
    // CFString constant and the block is 'static. CoreFoundation copies the
    // block and runs it on the main thread.
    unsafe {
        let main = CFRunLoopGetMain();
        CFRunLoopPerformBlock(main, kCFRunLoopDefaultMode, &block);
        CFRunLoopWakeUp(main);
    }
}

/// Appends `entries` as muda items through `append`; `false` on a failure.
#[cfg(any(target_os = "macos", windows))]
fn fill(
    ids: &mut IdMap,
    owner: egui::Id,
    entries: &[menu::MenuEntry],
    append: &dyn Fn(&dyn muda::IsMenuItem) -> muda::Result<()>,
) -> bool {
    use menu::MenuEntry;
    use muda::{CheckMenuItem, MenuItem, PredefinedMenuItem, Submenu};

    for entry in entries {
        let result = match entry {
            MenuEntry::Separator => append(&PredefinedMenuItem::separator()),
            MenuEntry::Item(item) => {
                let id = ids.insert(owner, &item.id);
                match item.checked {
                    Some(checked) => append(&CheckMenuItem::with_id(id, &item.label, item.enabled, checked, None)),
                    None => {
                        let native = MenuItem::with_id(id, &item.label, item.enabled, None);
                        if let Some(spec) = item.shortcut.as_deref() {
                            super::menu::native::set_shortcut(&native, spec, false);
                        }
                        append(&native)
                    }
                }
            }
            MenuEntry::Submenu(sub) => {
                let id = format!("{PREFIX}.sub.{}", ids.items.len());
                let native = Submenu::with_id(id, &sub.label, sub.enabled);
                if !fill(ids, owner, &sub.entries, &|item| native.append(item)) {
                    return false;
                }
                append(&native)
            }
        };
        if let Err(error) = result {
            eprintln!("boo-gui: context menu: {error}");
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_within_a_generation() {
        let mut map = IdMap::default();
        let owner = egui::Id::unique("owner");
        let a = map.insert(owner, "copy");
        let b = map.insert(owner, "paste");
        assert_ne!(a, b);
        assert!(a.starts_with(PREFIX));
        assert_eq!(map.resolve(&a), Some((owner, "copy".to_string())));
        assert_eq!(map.resolve(&b), Some((owner, "paste".to_string())));
        assert_eq!(map.resolve("quit"), None);
    }

    #[test]
    fn a_new_menu_forgets_the_old_ids() {
        let mut map = IdMap::default();
        let owner = egui::Id::unique("owner");
        let old = map.insert(owner, "copy");
        map.reset();
        let new = map.insert(owner, "copy");
        assert_ne!(old, new);
        assert_eq!(map.resolve(&old), None);
        assert!(map.resolve(&new).is_some());
    }

    #[test]
    fn clicks_reach_their_owner() {
        let ctx = egui::Context::default();
        let mut menus = ContextMenus::default();
        let owner = egui::Id::unique("owner");
        let id = menus.ids.insert(owner, "split");
        menus.deliver(&ctx, vec![id, "boo.ctx.9.9".into()]);
        assert_eq!(menu::take_choice(&ctx, owner).as_deref(), Some("split"));
    }
}
