//! The About window: the app icon, name, version, links and copyright.

use boo_plugin::egui::{self, pos2, vec2, Rect};
use boo_plugin::style::{Button, ButtonSize, Space, Type};
use boo_plugin::{NativeFrame, NativeWindow, PluginContext, Window};

use crate::style;
use crate::welcome::DOCS_URL;

/// The window size: fixed, the content centered in it.
const SIZE: [f32; 2] = [340.0, 320.0];
/// The app icon's side. The images keep the macOS icon margin, so the
/// visible icon is a bit smaller.
const ICON: f32 = 96.0;

pub const ID: &str = "about";
/// The release version a release build was stamped with (`BOO_VERSION`),
/// else the crate version.
pub const VERSION: &str = match option_env!("BOO_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
/// Whether this is a release build.
const RELEASE: bool = option_env!("BOO_VERSION").is_some();
pub const REPO_URL: &str = "https://github.com/ph1p/boo";
pub const COPYRIGHT: &str = "\u{a9} 2025 Philip Stapelfeldt. All rights reserved.";

/// The links the window shows: label and URL.
pub const LINKS: &[(&str, &str)] =
    &[("Documentation", DOCS_URL), ("GitHub", REPO_URL), ("Release Notes", "https://github.com/ph1p/boo/releases")];

/// The version line under the name.
fn version_line() -> String {
    if RELEASE {
        format!("Version {VERSION}")
    } else {
        format!("Development build ({VERSION})")
    }
}

/// The image of the `appIcon` setting's style (`dark` by default), the one
/// the Dock shows.
fn icon_png(style: Option<&str>) -> &'static [u8] {
    match style {
        Some("light") => include_bytes!("../../../boo-gui/assets/app-icon/light.png"),
        Some("orange") => include_bytes!("../../../boo-gui/assets/app-icon/orange.png"),
        Some("yellow") => include_bytes!("../../../boo-gui/assets/app-icon/yellow.png"),
        Some("blue") => include_bytes!("../../../boo-gui/assets/app-icon/blue.png"),
        _ => include_bytes!("../../../boo-gui/assets/app-icon/dark.png"),
    }
}

/// The app icon of `style` as a texture, decoded once per style and kept in
/// the context.
fn icon_texture(ctx: &egui::Context, style: Option<&str>) -> Option<egui::TextureHandle> {
    let key = style.unwrap_or("dark").to_string();
    let id = egui::Id::unique(("boo.about.icon", &key));
    if let Some(texture) = ctx.data(|d| d.get_temp::<Option<egui::TextureHandle>>(id)) {
        return texture;
    }
    let texture = image::load_from_memory_with_format(icon_png(style), image::ImageFormat::Png).ok().map(|image| {
        let image = image.into_rgba8();
        let size = [image.width() as usize, image.height() as usize];
        let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
        // Mipmaps: the 512 px image shrinks to a fraction of that.
        let options =
            egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
        ctx.load_texture(format!("about-icon-{key}"), pixels, options)
    });
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    texture
}

pub struct About;

impl Window for About {
    fn id(&self) -> &'static str {
        ID
    }

    fn title(&self) -> &'static str {
        "About Boo"
    }

    fn menu(&self) -> Option<&'static str> {
        Some("Boo")
    }

    fn native(&self) -> Option<NativeWindow> {
        Some(NativeWindow { size: SIZE, min_size: SIZE, resizable: false })
    }

    fn show_native(&mut self, ui: &mut egui::Ui, frame: NativeFrame, open: &mut bool, cx: &mut PluginContext) {
        let theme = cx.theme;
        let mut link: Option<&str> = None;
        style::apply_visuals(ui, theme);
        let close = style::escape(ui);
        let body = boo_plugin::ui::native_backdrop(ui, frame, theme, "");
        let painter = ui.painter().clone();

        // The copyright sits at the bottom; the rest is centered above it.
        let copyright = painter.layout_no_wrap(COPYRIGHT.into(), Type::Caption.font(), theme.text_secondary);
        let copyright_top = body.bottom() - Space::LG - copyright.size().y;
        painter.galley(
            pos2(body.center().x - copyright.size().x / 2.0, copyright_top),
            copyright,
            theme.text_secondary,
        );

        let name = painter.layout_no_wrap("Boo".into(), Type::Display.font(), theme.text);
        let version = painter.layout_no_wrap(version_line(), Type::Body.font(), theme.text_secondary);
        let buttons: Vec<Button> =
            LINKS.iter().map(|(label, url)| Button::plain(*label).size(ButtonSize::Sm).tooltip(*url)).collect();
        let widths: Vec<f32> = buttons
            .iter()
            .zip(LINKS)
            .map(|(button, (label, _))| {
                let galley = painter.layout_no_wrap(label.to_string(), button.font(), egui::Color32::PLACEHOLDER);
                button.desired_size(galley.size().x, 0.0).x
            })
            .collect();
        let row_width = widths.iter().sum::<f32>() + Space::XS * (widths.len() - 1) as f32;
        let row_height = ButtonSize::Sm.height();

        let height = ICON + Space::MD + name.size().y + Space::XXS + version.size().y + Space::XL + row_height;
        let area = Rect::from_min_max(body.min, pos2(body.right(), copyright_top - Space::LG));
        let mut y = area.top() + ((area.height() - height) / 2.0).max(0.0);
        let cx_x = area.center().x;

        let icon_rect = Rect::from_center_size(pos2(cx_x, y + ICON / 2.0), vec2(ICON, ICON));
        let style_name = cx.host.app_setting("appIcon");
        if let Some(texture) = icon_texture(ui.ctx(), style_name.as_ref().and_then(|v| v.as_str())) {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.image(texture.id(), icon_rect, uv, egui::Color32::WHITE);
        }
        y += ICON + Space::MD;
        let name_height = name.size().y;
        painter.galley(pos2(cx_x - name.size().x / 2.0, y), name, theme.text);
        y += name_height + Space::XXS;
        let version_height = version.size().y;
        painter.galley(pos2(cx_x - version.size().x / 2.0, y), version, theme.text_secondary);
        y += version_height + Space::XL;

        let mut x = cx_x - row_width / 2.0;
        for ((button, width), (_, url)) in buttons.into_iter().zip(widths).zip(LINKS) {
            let rect = Rect::from_min_size(pos2(x, y), vec2(width, row_height));
            if ui.put(rect, button).clicked() {
                link = Some(url);
            }
            x += width + Space::XS;
        }
        if let Some(url) = link {
            cx.host.open_external(url);
        }
        if close {
            *open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{RecordingHost, TerminalContext, Theme};

    #[test]
    fn shows_and_closes_on_escape() {
        let mut host = RecordingHost::new();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let ctx = boo_plugin::style::context();
        let mut open = true;
        let mut cx = PluginContext::new("windows", &terminal, &theme, &mut host);
        let frame = NativeFrame::default();
        ctx.run_ui(egui::RawInput::default(), |ui| About.show_native(ui, frame, &mut open, &mut cx))
            .textures_delta
            .clear();
        assert!(open);
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let input = egui::RawInput { events: vec![escape], ..Default::default() };
        ctx.run_ui(input, |ui| About.show_native(ui, frame, &mut open, &mut cx)).textures_delta.clear();
        assert!(!open);
        assert!(!VERSION.is_empty());
    }
}
