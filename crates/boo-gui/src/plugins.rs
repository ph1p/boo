//! The plugins built into this binary. Each feature crate under
//! `crates/plugins/` exports `register(&mut Registry)`; a cargo feature of the
//! same name turns it on, so a build leaves out what it does not need.
//! Adding a plugin: create the crate, add it as an optional dependency and a
//! feature in `Cargo.toml`, then one line below.

use std::sync::OnceLock;

use boo_plugin::{Hooks, NativeWindowEvent, Registry};

/// The hooks of the app's registry: they outlive it, the exit hooks run
/// after the window closed.
static HOOKS: OnceLock<Hooks> = OnceLock::new();

/// A registry with every plugin compiled in. The plugins whose manifest
/// says off by default are turned off in `core`'s settings, once each.
pub fn registry(core: &crate::core::GuiCore) -> Registry {
    let mut registry = Registry::default();
    register(&mut registry);
    let _ = HOOKS.set(registry.take_hooks());
    let off: Vec<&str> = registry.manifests().iter().filter(|m| !m.default_enabled).map(|m| m.id).collect();
    core.write_settings(|settings| settings.apply_default_off_plugins(&off));
    registry
}

/// Tells the plugins about a native window (see [`NativeWindowEvent`]).
pub fn native_window(event: NativeWindowEvent) {
    if let Some(hooks) = HOOKS.get() {
        hooks.native_window(&event);
    }
}

/// Lets the plugins clean up before the app quits.
pub fn shutdown() {
    if let Some(hooks) = HOOKS.get() {
        hooks.exit();
    }
}

/// Registers every plugin compiled in. Order: viewers registered first win
/// for a content type.
#[allow(unused_variables)]
pub fn register(registry: &mut Registry) {
    registry.add_plugin(crate::recording::RecordingStatus);
    registry.add_plugin(crate::remote_control::RemoteControlPlugin);
    registry.add_window(crate::remote_control::UrlWindow::default());
    #[cfg(feature = "windows")]
    boo_plugin_windows::register(registry);
    #[cfg(feature = "agents")]
    boo_plugin_agents::register(registry);
    #[cfg(feature = "file-tree")]
    boo_plugin_file_tree::register(registry);
    #[cfg(feature = "bookmarks")]
    boo_plugin_bookmarks::register(registry);
    #[cfg(feature = "git")]
    boo_plugin_git::register(registry);
    #[cfg(feature = "docker")]
    boo_plugin_docker::register(registry);
    #[cfg(feature = "kube")]
    boo_plugin_kube::register(registry);
    #[cfg(feature = "system-info")]
    boo_plugin_system_info::register(registry);
    #[cfg(feature = "hosts")]
    boo_plugin_hosts::register(registry);
    #[cfg(feature = "notes")]
    boo_plugin_notes::register(registry);
    #[cfg(feature = "snippets")]
    boo_plugin_snippets::register(registry);
    #[cfg(feature = "tasks")]
    boo_plugin_tasks::register(registry);
    #[cfg(feature = "onepassword")]
    boo_plugin_onepassword::register(registry);
    #[cfg(feature = "remote-explorer")]
    boo_plugin_remote_explorer::register(registry);
    #[cfg(feature = "viewer-editor")]
    boo_plugin_viewer_editor::register(registry);
    #[cfg(feature = "viewer-markdown")]
    boo_plugin_viewer_markdown::register(registry);
    #[cfg(feature = "viewer-image")]
    boo_plugin_viewer_image::register(registry);
    #[cfg(feature = "viewer-media")]
    boo_plugin_viewer_media::register(registry);
    #[cfg(feature = "viewer-browser")]
    boo_plugin_viewer_browser::register(registry);
    #[cfg(feature = "debug")]
    boo_plugin_debug::register(registry);
    #[cfg(feature = "update")]
    boo_plugin_updater::register(registry);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The agents doc lists the plugin ids by hand: it must name every plugin
    /// a user can turn off, and say which ones start off.
    #[test]
    fn agents_doc_names_every_plugin() {
        let mut registry = Registry::default();
        register(&mut registry);
        let doc = boo_app::agents_doc::render().replace('\n', " ");
        let manifests = registry.manifests();
        for m in &manifests {
            assert!(doc.contains(&format!("`{}`", m.id)), "agents doc misses plugin `{}`", m.id);
        }
        let start = doc.find("start off.").expect("agents doc says which plugins start off");
        let sentence = &doc[doc[..start].rfind('.').map_or(0, |i| i + 1)..start];
        for m in &manifests {
            let named = sentence.contains(&format!("`{}`", m.id));
            assert_eq!(named, !m.default_enabled, "agents doc on whether `{}` starts off", m.id);
        }
    }
}
