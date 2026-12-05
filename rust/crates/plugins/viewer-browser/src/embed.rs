//! The embedded web view: one native child view per browser tab (WKWebView on
//! macOS, WebView2 on Windows), laid over the tab's rect each frame.
//!
//! A native view always sits above everything egui paints, so it hides
//! whenever its tab is not drawn or egui shows a popup, menu, palette or
//! window over it. Every OS window that shows tabs (the main windows, a
//! detached pane) registers its native view as a parent for its egui
//! viewport; a page moves to the window that draws its tab. In a viewport
//! with no parent yet [`ready`] is false and the tab keeps its address-only
//! fallback.

use boo_plugin::egui;
use boo_plugin::Id;

/// What a page reported since the last [`take`].
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Events {
    pub title: Option<String>,
    pub url: Option<String>,
    pub loading: Option<bool>,
    /// Pages the site asked to open in a new window.
    pub opened: Vec<String>,
    /// The page had focus when the user pressed Open Location (Cmd+L).
    pub location: bool,
    /// The page had focus when the user pressed Reload (Cmd+R).
    pub reload: bool,
    /// The page had focus when the user pressed Find (Cmd+F).
    pub find: bool,
    /// The find in page result: `(selected, total)`, see [`crate::page::parse_find`].
    pub matches: Option<(i32, i32)>,
    /// The page's icon: its address and bytes, `None` when it has none.
    pub icon: Option<(String, Option<Vec<u8>>)>,
}

#[cfg(any(target_os = "macos", windows))]
pub use native::*;

#[cfg(not(any(target_os = "macos", windows)))]
pub use fallback::*;

#[cfg(not(any(target_os = "macos", windows)))]
mod fallback {
    use super::{egui, Events, Id};

    pub fn set_parent(_window: &impl raw_window_handle::HasWindowHandle) {}
    pub fn set_parent_for(_viewport: egui::ViewportId, _window: &impl raw_window_handle::HasWindowHandle) {}
    pub fn forget_parent(_viewport: egui::ViewportId) {}
    pub fn has_parent(_viewport: egui::ViewportId) -> bool {
        false
    }
    pub fn ready(_ctx: &egui::Context) -> bool {
        false
    }
    pub fn show(_ui: &egui::Ui, _tab: Id, _rect: egui::Rect, _url: &str) -> bool {
        false
    }
    pub fn take(_tab: Id) -> Option<Events> {
        None
    }
    pub fn load(_tab: Id, _url: &str) {}
    pub fn back(_tab: Id) {}
    pub fn forward(_tab: Id) {}
    pub fn reload(_tab: Id) {}
    pub fn history(_tab: Id) -> (bool, bool) {
        (false, false)
    }
    pub fn close(_tab: Id) {}
    pub fn unfocus(_tab: Id) {}
    pub fn eval(_tab: Id, _script: &str) {}
}

#[cfg(any(target_os = "macos", windows))]
mod native {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, PoisonError};

    use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};
    use wry::dpi::{LogicalPosition, LogicalSize};
    use wry::{NewWindowResponse, PageLoadEvent, WebView, WebViewBuilder};

    use super::{egui, Events, Id};

    thread_local! {
        /// Each window's native view, by its egui viewport: the parents of
        /// the web views drawn there.
        static PARENTS: RefCell<HashMap<egui::ViewportId, RawWindowHandle>> = RefCell::new(HashMap::new());
        static VIEWS: RefCell<HashMap<Id, Slot>> = RefCell::new(HashMap::new());
        static HOOKED: Cell<bool> = const { Cell::new(false) };
    }

    struct Slot {
        view: WebView,
        events: Arc<Mutex<Events>>,
        /// The viewport whose window holds the view.
        viewport: egui::ViewportId,
        /// Where the tab drew it last, in egui points.
        rect: egui::Rect,
        /// The layer the tab's body is on: it never hides its own page.
        layer: egui::LayerId,
        /// The pass that last drew the tab.
        pass: u64,
        visible: bool,
    }

    struct Parent(RawWindowHandle);

    impl HasWindowHandle for Parent {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            // SAFETY: a registered parent stays alive until
            // `forget_parent`, which drops it before its window goes.
            Ok(unsafe { WindowHandle::borrow_raw(self.0) })
        }
    }

    /// Remembers the main window, the parent of the web views in the root
    /// viewport. Call each frame from the root viewport.
    pub fn set_parent(window: &impl HasWindowHandle) {
        set_parent_for(egui::ViewportId::ROOT, window);
    }

    /// Remembers `viewport`'s window as the parent of the pages drawn in
    /// it. The handle must stay valid until [`forget_parent`].
    pub fn set_parent_for(viewport: egui::ViewportId, window: &impl HasWindowHandle) {
        if let Ok(handle) = window.window_handle() {
            PARENTS.with_borrow_mut(|parents| parents.insert(viewport, handle.as_raw()));
        }
    }

    /// Forgets `viewport`'s window before it closes. Its pages hide; the
    /// next window that draws their tab takes them.
    pub fn forget_parent(viewport: egui::ViewportId) {
        if PARENTS.with_borrow_mut(|parents| parents.remove(&viewport)).is_none() {
            return;
        }
        VIEWS.with_borrow_mut(|views| {
            for slot in views.values_mut().filter(|slot| slot.viewport == viewport) {
                slot.visible = false;
                let _ = slot.view.set_visible(false);
            }
        });
    }

    /// Whether `viewport` has a parent window registered.
    pub fn has_parent(viewport: egui::ViewportId) -> bool {
        PARENTS.with_borrow(|parents| parents.contains_key(&viewport))
    }

    fn parent_of(viewport: egui::ViewportId) -> Option<RawWindowHandle> {
        PARENTS.with_borrow(|parents| parents.get(&viewport).copied())
    }

    /// Whether pages can be embedded in `ctx`'s viewport: once its window
    /// is known.
    pub fn ready(ctx: &egui::Context) -> bool {
        has_parent(ctx.viewport_id())
    }

    /// Lays tab `tab`'s web view over `rect`, creating it on `url` first.
    /// Returns false when it could not be made.
    pub fn show(ui: &egui::Ui, tab: Id, rect: egui::Rect, url: &str) -> bool {
        let ctx = ui.ctx();
        let viewport = ctx.viewport_id();
        let Some(parent) = parent_of(viewport) else { return false };
        hook(ctx);
        let bounds = bounds(rect, ctx.zoom_factor());
        let pass = ctx.cumulative_pass_nr();
        let layer = ui.layer_id();
        VIEWS.with_borrow_mut(|views| {
            if let Some(slot) = views.get_mut(&tab) {
                if slot.viewport != viewport {
                    // The tab shows in another window now: the page moves along.
                    if !reparent(&slot.view, parent) {
                        return false;
                    }
                    slot.viewport = viewport;
                    slot.visible = true;
                    let _ = slot.view.set_visible(true);
                    let _ = slot.view.set_bounds(bounds);
                    slot.rect = rect;
                }
                if slot.rect != rect {
                    let _ = slot.view.set_bounds(bounds);
                    slot.rect = rect;
                }
                slot.pass = pass;
                slot.layer = layer;
                return true;
            }
            let events = Arc::new(Mutex::new(Events::default()));
            let Some(view) = build(&Parent(parent), url, bounds, &events, ctx) else { return false };
            views.insert(tab, Slot { view, events, viewport, rect, layer, pass, visible: true });
            true
        })
    }

    fn build(
        parent: &Parent,
        url: &str,
        bounds: wry::Rect,
        events: &Arc<Mutex<Events>>,
        ctx: &egui::Context,
    ) -> Option<WebView> {
        let (title, load, open, keys) = (events.clone(), events.clone(), events.clone(), events.clone());
        let (title_ctx, load_ctx, open_ctx, keys_ctx) = (ctx.clone(), ctx.clone(), ctx.clone(), ctx.clone());
        WebViewBuilder::new()
            .with_url(url)
            .with_initialization_script(KEYS_SCRIPT)
            .with_initialization_script(crate::page::FIND_SCRIPT)
            .with_initialization_script(crate::page::ICON_SCRIPT)
            .with_ipc_handler(move |request| {
                let body = request.body().as_str();
                let mut events = lock(&keys);
                match body {
                    "boo:location" => events.location = true,
                    "boo:reload" => events.reload = true,
                    "boo:find" => events.find = true,
                    _ => {
                        if let Some(matches) = crate::page::parse_find(body) {
                            events.matches = Some(matches);
                        } else if let Some(icon) = crate::page::parse_icon(body) {
                            events.icon = Some(icon);
                        } else {
                            return;
                        }
                    }
                }
                drop(events);
                keys_ctx.request_repaint();
            })
            .with_bounds(bounds)
            .with_accept_first_mouse(true)
            .with_focused(false)
            .with_document_title_changed_handler(move |text| {
                lock(&title).title = Some(text);
                title_ctx.request_repaint();
            })
            .with_on_page_load_handler(move |event, url| {
                let mut events = lock(&load);
                events.loading = Some(matches!(event, PageLoadEvent::Started));
                events.url = Some(url);
                drop(events);
                load_ctx.request_repaint();
            })
            .with_new_window_req_handler(move |url, _| {
                lock(&open).opened.push(url);
                open_ctx.request_repaint();
                NewWindowResponse::Deny
            })
            .build_as_child(parent)
            .ok()
    }

    /// A page with focus gets the keys before egui: hand Open Location and
    /// Reload and Find (Cmd+L, Cmd+R, Cmd+F; Ctrl on Windows) back to Boo. Shift and Option
    /// variants stay the page's.
    const KEYS_SCRIPT: &str = if cfg!(target_os = "macos") {
        r#"window.addEventListener("keydown", (e) => {
  if (!e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
  const k = e.key.toLowerCase();
  const message = { l: "boo:location", r: "boo:reload", f: "boo:find" }[k];
  if (!message) return;
  e.preventDefault();
  e.stopPropagation();
  window.ipc.postMessage(message);
}, true);"#
    } else {
        r#"window.addEventListener("keydown", (e) => {
  if (!e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
  const k = e.key.toLowerCase();
  const message = { l: "boo:location", r: "boo:reload", f: "boo:find" }[k];
  if (!message) return;
  e.preventDefault();
  e.stopPropagation();
  window.ipc.postMessage(message);
}, true);"#
    };

    /// Hides every web view its tab did not draw this pass, or that egui
    /// draws over: a native view would cover a popup or menu.
    fn hook(ctx: &egui::Context) {
        if HOOKED.replace(true) {
            return;
        }
        ctx.on_end_pass(
            "boo-browser-webviews",
            Arc::new(|ui: &mut egui::Ui| {
                let ctx = ui.ctx();
                let viewport = ctx.viewport_id();
                let pass = ctx.cumulative_pass_nr();
                let overlays: Vec<(egui::LayerId, egui::Rect)> = ctx.memory(|m| {
                    m.areas()
                        .visible_layer_ids()
                        .into_iter()
                        .filter(|layer| layer.order != egui::Order::Background)
                        .filter_map(|layer| Some((layer, m.area_rect(layer.id)?)))
                        .collect()
                });
                VIEWS.with_borrow_mut(|views| {
                    // Each window settles its own pages, in its own pass.
                    for slot in views.values_mut().filter(|slot| slot.viewport == viewport) {
                        let covered =
                            overlays.iter().any(|(layer, rect)| *layer != slot.layer && rect.intersects(slot.rect));
                        let visible = slot.pass == pass && !covered;
                        if visible != slot.visible {
                            slot.visible = visible;
                            let _ = slot.view.set_visible(visible);
                            if !visible {
                                // Keys go back to egui with the page out of sight.
                                let _ = slot.view.focus_parent();
                            }
                        }
                    }
                });
            }),
        );
    }

    /// Moves `view` into the window of the native view `parent`.
    fn reparent(view: &WebView, parent: RawWindowHandle) -> bool {
        match parent {
            #[cfg(target_os = "macos")]
            RawWindowHandle::AppKit(handle) => {
                use wry::WebViewExtMacOS;
                // SAFETY: a registered parent is a live NSView (see `Parent`).
                let ns_view: &objc2_app_kit::NSView = unsafe { handle.ns_view.cast().as_ref() };
                let Some(window) = ns_view.window() else { return false };
                view.reparent(objc2::rc::Retained::as_ptr(&window).cast_mut()).is_ok()
            }
            #[cfg(windows)]
            RawWindowHandle::Win32(handle) => {
                use wry::WebViewExtWindows;
                view.reparent(handle.hwnd.get()).is_ok()
            }
            _ => false,
        }
    }

    fn bounds(rect: egui::Rect, zoom: f32) -> wry::Rect {
        // egui points times the zoom are the window's logical points.
        wry::Rect {
            position: LogicalPosition::new(f64::from(rect.min.x * zoom), f64::from(rect.min.y * zoom)).into(),
            size: LogicalSize::new(f64::from(rect.width() * zoom), f64::from(rect.height() * zoom)).into(),
        }
    }

    fn lock(events: &Mutex<Events>) -> std::sync::MutexGuard<'_, Events> {
        events.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes what tab `tab`'s page reported since the last call.
    pub fn take(tab: Id) -> Option<Events> {
        VIEWS.with_borrow(|views| {
            let slot = views.get(&tab)?;
            let events = std::mem::take(&mut *lock(&slot.events));
            (events != Events::default()).then_some(events)
        })
    }

    fn with(tab: Id, f: impl FnOnce(&WebView)) {
        VIEWS.with_borrow(|views| {
            if let Some(slot) = views.get(&tab) {
                f(&slot.view);
            }
        });
    }

    pub fn load(tab: Id, url: &str) {
        with(tab, |view| {
            let _ = view.load_url(url);
        });
    }

    pub fn back(tab: Id) {
        with(tab, |view| {
            let _ = view.go_back();
        });
    }

    pub fn forward(tab: Id) {
        with(tab, |view| {
            let _ = view.go_forward();
        });
    }

    pub fn reload(tab: Id) {
        with(tab, |view| {
            let _ = view.reload();
        });
    }

    /// Whether tab `tab` can go back and forward.
    pub fn history(tab: Id) -> (bool, bool) {
        VIEWS.with_borrow(|views| {
            views.get(&tab).map_or((false, false), |slot| {
                (slot.view.can_go_back().unwrap_or(false), slot.view.can_go_forward().unwrap_or(false))
            })
        })
    }

    /// Moves the keyboard from tab `tab`'s page back to egui.
    pub fn unfocus(tab: Id) {
        with(tab, |view| {
            let _ = view.focus_parent();
        });
    }

    /// Runs `script` in tab `tab`'s page.
    pub fn eval(tab: Id, script: &str) {
        with(tab, |view| {
            let _ = view.evaluate_script(script);
        });
    }

    /// Drops tab `tab`'s web view.
    pub fn close(tab: Id) {
        // Out of the map first: dropping the view may call back into it.
        let slot = VIEWS.with_borrow_mut(|views| views.remove(&tab));
        drop(slot);
    }
}
