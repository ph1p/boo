//! The Windows title bar. Boo keeps the native caption there (its buttons,
//! snap layouts, the system menu) but paints it in the theme's colors through
//! DWM, and attaches no menu strip under it: File, Edit, View and the rest
//! open from a button at the top bar's leading edge, where macOS keeps its
//! traffic lights. Nothing here runs on another OS.

use eframe::egui::{self, pos2, vec2, Color32, Rect};

use boo_app::themes::chrome::metrics;
use boo_plugin::style::Size;

use crate::chrome::Tokens;

/// Room the top bar leaves on its left for the menu button (Windows).
pub const MENU_BUTTON_INSET: f32 = 40.0;

/// Where the menu button sits: centered in the inset, on the top bar
/// `header` (the window's top edge when there is none).
pub fn menu_button_rect(window: Rect, header: Option<Rect>) -> Rect {
    let size = Size::CONTROL_SM;
    let center_y = header.map_or(window.top() + metrics::COMPACT_TOOLBAR_HEIGHT / 2.0, |rect| rect.center().y);
    Rect::from_center_size(pos2(window.left() + MENU_BUTTON_INSET / 2.0, center_y), vec2(size, size))
}

/// Draws the menu button: three bars, the hover fill of the top bar's other
/// buttons. Returns where the menu opens (points from the window's top-left)
/// when it was clicked.
pub fn menu_button(ui: &mut egui::Ui, window: Rect, header: Option<Rect>, tokens: &Tokens) -> Option<egui::Pos2> {
    let rect = menu_button_rect(window, header);
    let id = egui::Id::unique("boo.caption.menu").with(ui.ctx().viewport_id());
    let response = ui
        .interact(rect, id, egui::Sense::click())
        .on_hover_text("Menu")
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter();
    if response.hovered() || response.is_pointer_button_down_on() {
        painter.rect_filled(rect, rect.height() * 0.25, tokens.hover_strong);
    }
    let color = if response.hovered() { tokens.text } else { tokens.text_dim };
    let stroke = egui::Stroke::new(1.5, color);
    let half = rect.width() * 0.22;
    for dy in [-4.0, 0.0, 4.0] {
        let y = rect.center().y + dy;
        painter.line_segment([pos2(rect.center().x - half, y), pos2(rect.center().x + half, y)], stroke);
    }
    response.clicked().then(|| pos2(rect.left(), rect.bottom() + 2.0) - window.min.to_vec2())
}

/// The caption colors for `tokens`: background, text, border (`0x00BBGGRR`),
/// and whether the theme is dark.
pub fn colors(tokens: &Tokens) -> [u32; 4] {
    let background = opaque(tokens.window, Color32::BLACK);
    let border = opaque(tokens.border, background);
    let dark = luminance(background) < 0.5;
    [colorref(background), colorref(opaque(tokens.text, background)), colorref(border), u32::from(dark)]
}

/// `color` laid over `under`, fully opaque.
fn opaque(color: Color32, under: Color32) -> Color32 {
    let alpha = f32::from(color.a()) / 255.0;
    // egui stores premultiplied channels: `top` already carries its alpha.
    let mix =
        |top: u8, bottom: u8| (f32::from(top) + f32::from(bottom) * (1.0 - alpha)).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(mix(color.r(), under.r()), mix(color.g(), under.g()), mix(color.b(), under.b()))
}

fn luminance(color: Color32) -> f32 {
    (0.2126 * f32::from(color.r()) + 0.7152 * f32::from(color.g()) + 0.0722 * f32::from(color.b())) / 255.0
}

fn colorref(color: Color32) -> u32 {
    u32::from(color.r()) | (u32::from(color.g()) << 8) | (u32::from(color.b()) << 16)
}

/// Paints the caption of every Boo window in `tokens`' colors. Cheap each
/// frame: a window is told only when its colors change.
#[cfg(windows)]
pub fn theme(tokens: &Tokens) {
    platform::theme(colors(tokens));
}

#[cfg(windows)]
mod platform {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
        DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GetWindowLongW, GWL_STYLE, WS_CAPTION};

    thread_local! {
        /// The colors each window (by HWND) was given last.
        static GIVEN: RefCell<HashMap<isize, [u32; 4]>> = RefCell::new(HashMap::new());
    }

    pub fn theme(colors: [u32; 4]) {
        let mut windows: Vec<HWND> = Vec::new();
        // SAFETY: the callback only pushes into `windows`, which outlives the call.
        unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(collect), &mut windows as *mut Vec<HWND> as LPARAM) };
        GIVEN.with_borrow_mut(|given| {
            given.retain(|hwnd, _| windows.iter().any(|w| *w as isize == *hwnd));
            for hwnd in windows {
                if given.get(&(hwnd as isize)) == Some(&colors) {
                    continue;
                }
                let [caption, text, border, dark] = colors;
                // Windows 10 knows only dark mode; the colors need Windows 11
                // and fail harmlessly before it.
                set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, dark);
                set(hwnd, DWMWA_CAPTION_COLOR, caption);
                set(hwnd, DWMWA_TEXT_COLOR, text);
                set(hwnd, DWMWA_BORDER_COLOR, border);
                given.insert(hwnd as isize, colors);
            }
        });
    }

    /// Keeps the windows that have a caption: not menus, tooltips or
    /// message-only windows.
    unsafe extern "system" fn collect(hwnd: HWND, windows: LPARAM) -> BOOL {
        // SAFETY: `windows` is the Vec `theme` passed, alive during the enumeration.
        let windows = unsafe { &mut *(windows as *mut Vec<HWND>) };
        // SAFETY: `hwnd` is a live window the enumeration handed over.
        let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
        if style & WS_CAPTION == WS_CAPTION {
            windows.push(hwnd);
        }
        1
    }

    fn set(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: u32) {
        // SAFETY: `value` is a live u32 for the call, as each attribute expects.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                attribute as u32,
                (&value as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caption_takes_the_theme() {
        let tokens = Tokens::default();
        let [caption, text, _, dark] = colors(&tokens);
        let window = opaque(tokens.window, Color32::BLACK);
        assert_eq!(caption, colorref(window));
        assert_ne!(caption, text, "the title reads against the caption");
        assert_eq!(dark == 1, luminance(window) < 0.5);
    }

    #[test]
    fn colorref_is_bgr() {
        assert_eq!(colorref(Color32::from_rgb(0x11, 0x22, 0x33)), 0x0033_2211);
    }

    #[test]
    fn the_button_sits_in_the_inset() {
        let window = Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let button = menu_button_rect(window, Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 36.0))));
        assert!(button.right() <= MENU_BUTTON_INSET);
        assert_eq!(button.center().y, 18.0);
    }
}
