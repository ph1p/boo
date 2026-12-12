//! The system's open panel (NSOpenPanel, the Windows file dialog, the XDG
//! portal) for a [`boo_plugin::FilePick`], through `rfd`. Modal: it blocks
//! the frame that asks until the user picks or cancels.

use std::path::PathBuf;

use boo_plugin::FilePick;

/// Shows `pick` and returns the chosen path, `None` when cancelled or when a
/// file outside the filters comes back (a portal may ignore them).
pub fn pick(pick: &FilePick) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new();
    if !pick.title.is_empty() {
        dialog = dialog.set_title(&pick.title);
    }
    for (name, extensions) in &pick.filters {
        dialog = dialog.add_filter(name, extensions);
    }
    if let Some(directory) = &pick.directory {
        dialog = dialog.set_directory(directory);
    }
    let path = if pick.folder { dialog.pick_folder() } else { dialog.pick_file() }?;
    pick.accepts(&path).then_some(path)
}
