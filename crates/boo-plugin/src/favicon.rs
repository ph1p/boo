//! Tab favicons: a viewer that knows its page's icon (the browser) sets it
//! here, and the tab bar draws it in place of the content type's icon.
//! Tabs without one keep the content type's icon.

use std::sync::Mutex;

use crate::Id;

static ICONS: Mutex<Vec<(Id, egui::TextureHandle)>> = Mutex::new(Vec::new());

fn icons() -> std::sync::MutexGuard<'static, Vec<(Id, egui::TextureHandle)>> {
    ICONS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Sets tab `tab`'s icon; `None` goes back to the content type's.
pub fn set(tab: Id, icon: Option<egui::TextureHandle>) {
    let mut icons = icons();
    icons.retain(|(id, _)| *id != tab);
    if let Some(icon) = icon {
        icons.push((tab, icon));
    }
}

/// Tab `tab`'s icon, if its viewer set one.
pub fn get(tab: Id) -> Option<egui::TextureHandle> {
    icons().iter().find(|(id, _)| *id == tab).map(|(_, icon)| icon.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_per_tab() {
        let ctx = egui::Context::default();
        let image = egui::ColorImage::filled([2, 2], egui::Color32::RED);
        let icon = ctx.load_texture("favicon-test", image, egui::TextureOptions::LINEAR);
        let (a, b) = (Id::new(), Id::new());
        set(a, Some(icon.clone()));
        assert_eq!(get(a).map(|t| t.id()), Some(icon.id()));
        assert!(get(b).is_none());
        set(a, None);
        assert!(get(a).is_none());
    }
}
