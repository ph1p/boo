//! The system UI font: SF Pro on macOS, Segoe UI on Windows, Cantarell,
//! Noto Sans or DejaVu Sans on Linux. It goes first in egui's proportional
//! family, so labels, buttons and menus read like the rest of the desktop.
//! egui's bundled fonts stay behind it as the fallback, the bundled emoji
//! fonts included. The monospace family (the terminal) is left alone.
//!
//! Only font files already on the system are read; nothing is installed.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use boo_plugin::style::Weight;
use eframe::egui::{FontData, FontDefinitions, FontFamily, FontTweak};
use eframe::epaint::text::{Blob, HintingTarget, SmoothHinting, Tag, VariationCoords};

/// The name the UI font is registered under in egui's font definitions.
pub const UI_FONT: &str = "boo-ui";

/// The operating systems with a known UI font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    MacOs,
    Windows,
    Linux,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Os::MacOs
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }
}

/// Linux UI font files by preference: GNOME's Cantarell, then Noto Sans,
/// then DejaVu Sans, which nearly every distribution ships.
pub const LINUX_UI_FONTS: &[&str] =
    &["Cantarell-VF.otf", "Cantarell-Regular.otf", "NotoSans-Regular.ttf", "NotoSans[wdth,wght].ttf", "DejaVuSans.ttf"];

/// How deep the Linux search goes below a font folder
/// (`/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf` is two levels down).
const MAX_DEPTH: usize = 4;

/// Font files at fixed paths, in order of preference. Empty on Linux, where
/// [`search_dirs`] and [`find_by_name`] look the font up instead.
pub fn fixed_candidates(os: Os, system_root: Option<&str>) -> Vec<PathBuf> {
    match os {
        // SFNS.ttf is SF Pro (a variable font); older systems split it into
        // SFNSText.ttf. Helvetica Neue was the UI font before that.
        Os::MacOs => [
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/SFNSText.ttf",
            "/System/Library/Fonts/HelveticaNeue.ttc",
        ]
        .iter()
        .map(PathBuf::from)
        .collect(),
        Os::Windows => {
            let fonts = Path::new(system_root.unwrap_or(r"C:\Windows")).join("Fonts");
            ["segoeui.ttf", "SegUIVar.ttf", "tahoma.ttf"].iter().map(|name| fonts.join(name)).collect()
        }
        Os::Linux => Vec::new(),
    }
}

/// The folders fontconfig scans by default: the system and local font
/// trees, each `$XDG_DATA_DIRS` entry's `fonts`, `$XDG_DATA_HOME/fonts`
/// (`~/.local/share/fonts`) and the legacy `~/.fonts`. Duplicates are dropped.
pub fn search_dirs(home: Option<&Path>, xdg_data_home: Option<&Path>, xdg_data_dirs: Option<&str>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let data_dirs = xdg_data_dirs.filter(|dirs| !dirs.is_empty()).unwrap_or("/usr/local/share:/usr/share");
    for dir in data_dirs.split(':').filter(|dir| !dir.is_empty()) {
        dirs.push(Path::new(dir).join("fonts"));
    }
    dirs.push(PathBuf::from("/usr/share/fonts"));
    dirs.push(PathBuf::from("/usr/local/share/fonts"));
    match (xdg_data_home, home) {
        (Some(data), _) => dirs.push(data.join("fonts")),
        (None, Some(home)) => dirs.push(home.join(".local/share/fonts")),
        (None, None) => {}
    }
    if let Some(home) = home {
        dirs.push(home.join(".fonts"));
    }
    let mut unique = Vec::new();
    for dir in dirs {
        if !unique.contains(&dir) {
            unique.push(dir);
        }
    }
    unique
}

/// The file named by the earliest entry of `names` found below any of
/// `dirs`. A name found in an earlier folder wins over the same name later.
pub fn find_by_name(dirs: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    let mut found: Vec<Option<PathBuf>> = vec![None; names.len()];
    for dir in dirs {
        walk(dir, 0, names, &mut found);
        if found.first().is_some_and(Option::is_some) {
            break;
        }
    }
    found.into_iter().flatten().next()
}

fn walk(dir: &Path, depth: usize, names: &[&str], found: &mut [Option<PathBuf>]) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            subdirs.push(path);
        } else if let Some(index) = entry.file_name().to_str().and_then(|name| names.iter().position(|n| *n == name)) {
            if found[index].is_none() && path.is_file() {
                found[index] = Some(path);
            }
        }
    }
    if depth < MAX_DEPTH {
        subdirs.sort();
        for subdir in subdirs {
            walk(&subdir, depth + 1, names, found);
        }
    }
}

/// The UI font file for `os`, if one is on this system.
pub fn ui_font_path(os: Os) -> Option<PathBuf> {
    match os {
        Os::MacOs | Os::Windows => {
            let root = std::env::var("SystemRoot").ok();
            fixed_candidates(os, root.as_deref()).into_iter().find(|path| path.is_file())
        }
        Os::Linux => {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let data_home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
            let data_dirs = std::env::var("XDG_DATA_DIRS").ok();
            let dirs = search_dirs(home.as_deref(), data_home.as_deref(), data_dirs.as_deref());
            find_by_name(&dirs, LINUX_UI_FONTS)
        }
    }
}

/// Puts `bytes` first in the proportional family as [`UI_FONT`]. The
/// families' other fonts (egui's bundled ones and the emoji) stay behind it.
pub fn add_ui_font(fonts: &mut FontDefinitions, bytes: Vec<u8>) {
    add_ui_blob(fonts, Arc::new(bytes));
}

/// The tweak every UI face gets: light hinting (vertical snapping only; SF has
/// no TrueType instructions, so normal mode fits stems horizontally and makes
/// them uneven) and the text optical size when the font
/// has an `opsz` axis. Variation axes that are absent are ignored by epaint,
/// but pushing only present ones keeps that explicit.
fn ui_tweak(data: &FontData, wght: Option<f32>) -> FontTweak {
    let axes = data.variation_axes();
    let mut coords = VariationCoords::default();
    if let Some(value) = wght {
        coords.push(b"wght", value);
    }
    if let Some(opsz) = axes.iter().find(|axis| axis.tag == Tag::new(b"opsz")) {
        coords.push(b"opsz", opsz.range.min);
    }
    FontTweak {
        hinting_target: HintingTarget::Smooth(SmoothHinting { light: true, ..Default::default() }),
        // Proportional text needs fractional glyph origins: snapped to whole
        // pixels its letter spacing goes uneven and looks jagged on a 1x
        // display. The global setting stays off for the terminal grid.
        subpixel_binning: Some(true),
        coords,
        ..Default::default()
    }
}

fn add_ui_blob(fonts: &mut FontDefinitions, blob: Blob) {
    let data = FontData::from_blob(blob, 0);
    let data = data.clone().tweak(ui_tweak(&data, None));
    fonts.font_data.insert(UI_FONT.to_owned(), data.into());
    let family = fonts.families.entry(FontFamily::Proportional).or_default();
    family.retain(|name| name != UI_FONT);
    family.insert(0, UI_FONT.to_owned());
}

/// The static face files that carry `weight` next to a regular UI font
/// file, by preference. Empty for regular, and for a font family that ships
/// no such face (the weight then falls back to the regular face).
pub fn weight_siblings(file_name: &str, weight: Weight) -> &'static [&'static str] {
    use Weight::*;
    match (file_name, weight) {
        (_, Regular) => &[],
        ("segoeui.ttf", Medium | Semibold) => &["seguisb.ttf", "segoeuib.ttf"],
        ("segoeui.ttf", Bold) => &["segoeuib.ttf"],
        ("NotoSans-Regular.ttf", Medium) => &["NotoSans-Medium.ttf", "NotoSans-SemiBold.ttf"],
        ("NotoSans-Regular.ttf", Semibold) => &["NotoSans-SemiBold.ttf", "NotoSans-Bold.ttf"],
        ("NotoSans-Regular.ttf", Bold) => &["NotoSans-Bold.ttf"],
        ("Cantarell-Regular.otf", _) => &["Cantarell-Bold.otf"],
        ("DejaVuSans.ttf", Medium | Semibold | Bold) => &["DejaVuSans-Bold.ttf"],
        ("HelveticaNeue.ttc", _) => &[],
        _ => &[],
    }
}

/// Registers a face per non-regular [`Weight`] under its
/// [`Weight::face_name`]: an instance of the same file when the UI font is
/// variable (SF Pro, Segoe UI Variable, Cantarell VF), else a static sibling
/// file. A weight without a face is left out; `style::install_fonts` then
/// gives it the regular face, never a faux bold. Returns the weights added.
pub fn add_weight_faces(fonts: &mut FontDefinitions, path: &Path, blob: &Blob) -> Vec<Weight> {
    let regular = FontData::from_blob(blob.clone(), 0);
    let wght = regular.variation_axes().into_iter().find(|axis| axis.tag == Tag::new(b"wght"));
    let mut added = Vec::new();
    for weight in Weight::ALL {
        let Some(face) = weight.face_name() else { continue };
        let data = if let Some(axis) = &wght {
            let value = weight.wght().clamp(axis.range.min, axis.range.max);
            let data = FontData::from_blob(blob.clone(), 0);
            let tweak = ui_tweak(&data, Some(value));
            Some(data.tweak(tweak))
        } else {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let dir = path.parent().unwrap_or(Path::new("."));
            weight_siblings(name, weight)
                .iter()
                .map(|sibling| dir.join(sibling))
                .find_map(|file| std::fs::read(file).ok())
                .map(|bytes| {
                    let data = FontData::from_owned(bytes);
                    let tweak = ui_tweak(&data, None);
                    data.tweak(tweak)
                })
        };
        if let Some(data) = data {
            fonts.font_data.insert(face.to_owned(), data.into());
            added.push(weight);
        }
    }
    added
}

/// Loads the system UI font into `fonts`, with its weights; returns its
/// path, or `None` when none was found and egui's bundled font stays the UI
/// font.
pub fn install_ui_font(fonts: &mut FontDefinitions) -> Option<PathBuf> {
    let path = ui_font_path(Os::current())?;
    let blob: Blob = Arc::new(std::fs::read(&path).ok()?);
    add_ui_blob(fonts, blob.clone());
    add_weight_faces(fonts, &path, &blob);
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-native-fonts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fixed_paths_per_os() {
        let mac = fixed_candidates(Os::MacOs, None);
        assert_eq!(mac[0], PathBuf::from("/System/Library/Fonts/SFNS.ttf"));
        let windows = fixed_candidates(Os::Windows, Some("D:/Win"));
        assert_eq!(windows[0], Path::new("D:/Win").join("Fonts").join("segoeui.ttf"));
        assert_eq!(fixed_candidates(Os::Windows, None)[0], Path::new(r"C:\Windows").join("Fonts").join("segoeui.ttf"));
        assert!(fixed_candidates(Os::Linux, None).is_empty());
    }

    #[test]
    fn linux_dirs_follow_fontconfig() {
        let home = Path::new("/home/u");
        let dirs = search_dirs(Some(home), None, None);
        assert_eq!(dirs[0], PathBuf::from("/usr/local/share/fonts"));
        assert!(dirs.contains(&PathBuf::from("/usr/share/fonts")));
        assert!(dirs.contains(&home.join(".local/share/fonts")));
        assert!(dirs.contains(&home.join(".fonts")));
        let unique: std::collections::HashSet<_> = dirs.iter().collect();
        assert_eq!(unique.len(), dirs.len(), "no folder twice");

        let custom = search_dirs(Some(home), Some(Path::new("/data")), Some("/opt/share:"));
        assert_eq!(custom[0], PathBuf::from("/opt/share/fonts"));
        assert!(custom.contains(&PathBuf::from("/data/fonts")));
        assert!(!custom.contains(&home.join(".local/share/fonts")));
    }

    #[test]
    fn linux_picks_the_preferred_name_found() {
        let root = scratch("pick");
        let system = root.join("system");
        let user = root.join("user");
        std::fs::create_dir_all(system.join("truetype/dejavu")).unwrap();
        std::fs::create_dir_all(user.join("noto")).unwrap();
        std::fs::write(system.join("truetype/dejavu/DejaVuSans.ttf"), b"x").unwrap();
        std::fs::write(user.join("noto/NotoSans-Regular.ttf"), b"x").unwrap();
        let dirs = vec![system.clone(), root.join("missing"), user.clone()];
        // Noto Sans ranks above DejaVu Sans, even in a later folder.
        assert_eq!(find_by_name(&dirs, LINUX_UI_FONTS), Some(user.join("noto/NotoSans-Regular.ttf")));
        // Cantarell ranks first.
        std::fs::create_dir_all(system.join("cantarell")).unwrap();
        std::fs::write(system.join("cantarell/Cantarell-VF.otf"), b"x").unwrap();
        assert_eq!(find_by_name(&dirs, LINUX_UI_FONTS), Some(system.join("cantarell/Cantarell-VF.otf")));
        // Nothing known: no font.
        assert_eq!(find_by_name(&dirs, &["Missing.ttf"]), None);
        // Too deep is not searched.
        let deep = root.join("deep/a/b/c/d/e");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("Deep.ttf"), b"x").unwrap();
        assert_eq!(find_by_name(&[root.join("deep")], &["Deep.ttf"]), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn ui_font_goes_first_and_keeps_the_fallbacks() {
        let mut fonts = FontDefinitions::default();
        let before = fonts.families[&FontFamily::Proportional].clone();
        let mono = fonts.families[&FontFamily::Monospace].clone();
        add_ui_font(&mut fonts, vec![0]);
        add_ui_font(&mut fonts, vec![0]);
        let after = &fonts.families[&FontFamily::Proportional];
        assert_eq!(after[0], UI_FONT);
        assert_eq!(&after[1..], &before[..], "bundled and emoji fonts stay behind it");
        assert!(after.iter().any(|name| name.contains("Emoji")), "emoji stays in the chain");
        assert_eq!(fonts.families[&FontFamily::Monospace], mono, "the terminal font is untouched");
    }

    #[test]
    fn the_system_font_loads_in_egui() {
        // Only where the file exists: checks egui can read SF Pro, Segoe UI
        // or the Linux font this machine has.
        let Some(path) = ui_font_path(Os::current()) else { return };
        let mut fonts = FontDefinitions::default();
        add_ui_font(&mut fonts, std::fs::read(&path).unwrap());
        let ctx = eframe::egui::Context::default();
        ctx.set_fonts(fonts);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            ui.label("Boo \u{2318} \u{1F47B}");
        });
        assert!(!output.textures_delta.set.is_empty(), "the glyphs reached the font atlas");
        output.textures_delta.clear();
    }
}

#[cfg(test)]
mod weight_tests {
    use super::*;
    use boo_plugin::style::Type;
    use eframe::egui;

    #[test]
    fn static_weights_come_from_sibling_files() {
        assert_eq!(weight_siblings("segoeui.ttf", Weight::Semibold), ["seguisb.ttf", "segoeuib.ttf"]);
        assert_eq!(weight_siblings("NotoSans-Regular.ttf", Weight::Bold), ["NotoSans-Bold.ttf"]);
        assert_eq!(weight_siblings("DejaVuSans.ttf", Weight::Semibold), ["DejaVuSans-Bold.ttf"]);
        assert!(weight_siblings("segoeui.ttf", Weight::Regular).is_empty());
        assert!(weight_siblings("Unknown.ttf", Weight::Bold).is_empty());
    }

    #[test]
    fn the_system_font_has_real_weights() {
        // Only where the file exists: SF Pro is variable, so every weight is
        // an instance of the one file, and semibold text sets wider.
        let Some(path) = ui_font_path(Os::current()) else { return };
        let blob: Blob = Arc::new(std::fs::read(&path).unwrap());
        let mut fonts = FontDefinitions::default();
        add_ui_blob(&mut fonts, blob.clone());
        let added = add_weight_faces(&mut fonts, &path, &blob);
        if path.ends_with("SFNS.ttf") {
            assert_eq!(added, [Weight::Medium, Weight::Semibold, Weight::Bold]);
        }
        boo_plugin::style::install_fonts(&mut fonts);
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let mut output = ctx.run_ui(Default::default(), |_| {});
        output.textures_delta.clear();
        let width = |t: Type| {
            ctx.fonts_mut(|f| f.layout_no_wrap("Workspace 12".into(), t.font(), egui::Color32::WHITE).size().x)
        };
        if !added.is_empty() {
            assert!(width(Type::BodyStrong) > width(Type::Body), "semibold is a heavier face");
        }
    }
}
