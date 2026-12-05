//! System fallback fonts: egui's built-in fonts cover Latin, Greek and Cyrillic
//! and a few symbols. CJK, box drawing beyond the basics and most symbols need a
//! font from the system, appended after the built-in ones so ASCII keeps the
//! default monospace metrics.

use std::path::{Path, PathBuf};

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

/// Font files to try, one group per script; the first file of a group that
/// exists is used.
fn candidate_groups() -> Vec<(&'static str, Vec<PathBuf>)> {
    let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect::<Vec<_>>();
    if cfg!(target_os = "windows") {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let fonts = Path::new(&root).join("Fonts");
        let files = |list: &[&str]| list.iter().map(|name| fonts.join(name)).collect::<Vec<_>>();
        vec![
            ("boo-symbols", files(&["seguisym.ttf", "consola.ttf"])),
            ("boo-cjk", files(&["msyh.ttc", "msgothic.ttc", "malgun.ttf", "simsun.ttc"])),
        ]
    } else if cfg!(target_os = "macos") {
        vec![
            ("boo-mono", paths(&["/System/Library/Fonts/Menlo.ttc"])),
            ("boo-symbols", paths(&["/System/Library/Fonts/Apple Symbols.ttf"])),
            (
                "boo-cjk",
                paths(&[
                    "/System/Library/Fonts/Hiragino Sans GB.ttc",
                    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
                    "/Library/Fonts/Arial Unicode.ttf",
                ]),
            ),
        ]
    } else {
        vec![
            (
                "boo-mono",
                paths(&[
                    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
                    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
                    "/usr/share/fonts/dejavu/DejaVuSansMono.ttf",
                    "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
                ]),
            ),
            (
                "boo-symbols",
                paths(&[
                    "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
                    "/usr/share/fonts/noto/NotoSansSymbols2-Regular.ttf",
                    "/usr/share/fonts/google-noto/NotoSansSymbols2-Regular.ttf",
                ]),
            ),
            (
                "boo-cjk",
                paths(&[
                    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
                    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
                    "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
                    "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
                ]),
            ),
        ]
    }
}

/// The family bold terminal text is drawn in: a bold monospace face from the
/// system, then the monospace family as its fallback. Only registered when
/// such a face exists; without it bold text is overstruck.
pub const MONO_BOLD_FAMILY: &str = "boo-mono-bold";

/// Bold monospace font files, with the face index inside a collection. Each
/// is drawn from the same design as the default monospace font (Hack, a
/// DejaVu Sans Mono derivative) where the OS has one, so bold keeps its
/// metrics; the terminal still measures it on its own.
fn bold_mono_candidates() -> Vec<(PathBuf, u32)> {
    if cfg!(target_os = "windows") {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        vec![(Path::new(&root).join("Fonts").join("consolab.ttf"), 0)]
    } else if cfg!(target_os = "macos") {
        // Menlo.ttc: Regular, Bold, Italic, Bold Italic.
        vec![(PathBuf::from("/System/Library/Fonts/Menlo.ttc"), 1)]
    } else {
        [
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
            "/usr/share/fonts/TTF/DejaVuSansMono-Bold.ttf",
            "/usr/share/fonts/dejavu/DejaVuSansMono-Bold.ttf",
            "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono-Bold.ttf",
        ]
        .iter()
        .map(|path| (PathBuf::from(path), 0))
        .collect()
    }
}

/// Registers [`MONO_BOLD_FAMILY`] when a bold monospace face is found: the
/// face, then the monospace family for everything it lacks.
fn install_bold_mono(fonts: &mut FontDefinitions) -> bool {
    let Some((path, index)) = bold_mono_candidates().into_iter().find(|(path, _)| path.is_file()) else {
        return false;
    };
    let Ok(bytes) = std::fs::read(&path) else { return false };
    let mut data = FontData::from_owned(bytes);
    data.index = index;
    fonts.font_data.insert(MONO_BOLD_FAMILY.to_owned(), data.into());
    let mut chain = vec![MONO_BOLD_FAMILY.to_owned()];
    chain.extend(fonts.families.get(&FontFamily::Monospace).into_iter().flatten().cloned());
    fonts.families.insert(FontFamily::Name(MONO_BOLD_FAMILY.into()), chain);
    true
}

/// First file of `candidates` that exists.
pub fn first_existing(candidates: &[PathBuf]) -> Option<&Path> {
    candidates.iter().map(PathBuf::as_path).find(|path| path.is_file())
}

/// Appends every system fallback font found to both families; returns their names.
pub fn install_fallbacks(ctx: &egui::Context) -> Vec<&'static str> {
    let mut fonts = FontDefinitions::default();
    let mut added = Vec::new();
    // The system UI font goes first in the proportional family; the
    // fallbacks below go after it, behind egui's bundled fonts.
    if crate::native::fonts::install_ui_font(&mut fonts).is_some() {
        added.push(crate::native::fonts::UI_FONT);
    }
    for (name, candidates) in candidate_groups() {
        let Some(path) = first_existing(&candidates) else { continue };
        let Ok(bytes) = std::fs::read(path) else { continue };
        fonts.font_data.insert(name.to_owned(), FontData::from_owned(bytes).into());
        for family in [FontFamily::Monospace, FontFamily::Proportional] {
            fonts.families.entry(family).or_default().push(name.to_owned());
        }
        added.push(name);
    }
    if install_bold_mono(&mut fonts) {
        added.push(MONO_BOLD_FAMILY);
    }
    // The icon font and the weight families, after the UI font so a
    // weight family can start with its face.
    boo_plugin::style::install_fonts(&mut fonts);
    ctx.set_fonts(fonts);
    added
}

/// A font family found on the system: the regular face and, when the family
/// has one, a bold face, each as file bytes and the face index inside them.
#[derive(Clone, Debug, PartialEq)]
pub struct FontFace {
    pub regular: (Vec<u8>, u32),
    pub bold: Option<(Vec<u8>, u32)>,
}

/// How a family name stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// Being searched for on a worker thread.
    Pending,
    /// The system has no such family.
    Missing,
    /// Found; its data is in [`NamedFonts::faces`].
    Found,
}

type Finder = dyn Fn(&str) -> Option<FontFace> + Send + Sync;

/// Looks families up by name once each, off the calling thread, and keeps
/// what it found. Hits and misses are both cached. Pure bookkeeping: the
/// search itself is the injected finder.
pub struct NamedFonts {
    finder: std::sync::Arc<Finder>,
    state: std::collections::HashMap<String, Lookup>,
    faces: Vec<(String, FontFace)>,
    tx: std::sync::mpsc::Sender<(String, Option<FontFace>)>,
    rx: std::sync::mpsc::Receiver<(String, Option<FontFace>)>,
    /// The pass the faces were last handed to egui in.
    applied_at: Option<u64>,
}

impl NamedFonts {
    pub fn new(finder: impl Fn(&str) -> Option<FontFace> + Send + Sync + 'static) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        NamedFonts {
            finder: std::sync::Arc::new(finder),
            state: Default::default(),
            faces: Vec::new(),
            tx,
            rx,
            applied_at: None,
        }
    }

    /// Starts the search for `name` unless it was asked for before; `wake`
    /// runs on the worker once the answer is in.
    pub fn request(&mut self, name: &str, wake: impl FnOnce() + Send + 'static) {
        if self.state.contains_key(name) {
            return;
        }
        self.state.insert(name.to_owned(), Lookup::Pending);
        let finder = self.finder.clone();
        let tx = self.tx.clone();
        let key = name.to_owned();
        let spawned = std::thread::Builder::new().name("boo-font-lookup".into()).spawn(move || {
            let found = finder(&key);
            let _ = tx.send((key, found));
            wake();
        });
        if spawned.is_err() {
            self.state.insert(name.to_owned(), Lookup::Missing);
        }
    }

    /// Takes in the finished searches; true when a family was found.
    pub fn drain(&mut self) -> bool {
        let mut found_any = false;
        while let Ok((name, found)) = self.rx.try_recv() {
            match found {
                Some(face) => {
                    self.state.insert(name.clone(), Lookup::Found);
                    self.faces.push((name, face));
                    found_any = true;
                }
                None => {
                    self.state.insert(name, Lookup::Missing);
                }
            }
        }
        found_any
    }

    pub fn lookup(&self, name: &str) -> Option<Lookup> {
        self.state.get(name).copied()
    }

    pub fn faces(&self) -> &[(String, FontFace)] {
        &self.faces
    }
}

/// The family bold text of the user family `name` is drawn in.
pub fn bold_family_name(name: &str) -> String {
    format!("{name} (boo bold)")
}

/// Registers `face` under `FontFamily::Name(name)`: the face, then the
/// monospace chain (egui's fonts and the system fallbacks) for every glyph it
/// lacks. A bold face gets its own family, [`bold_family_name`]. Registering
/// the same name again replaces it.
pub fn register_named(fonts: &mut FontDefinitions, name: &str, face: &FontFace) {
    let tail: Vec<String> = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let mut add = |data_name: String, (bytes, index): &(Vec<u8>, u32), family: String| {
        let mut data = FontData::from_owned(bytes.clone());
        data.index = *index;
        fonts.font_data.insert(data_name.clone(), data.into());
        let mut chain = vec![data_name];
        chain.extend(tail.iter().cloned());
        fonts.families.insert(FontFamily::Name(family.into()), chain);
    };
    add(format!("boo-user:{name}"), &face.regular, name.to_owned());
    if let Some(bold) = &face.bold {
        add(format!("boo-user-bold:{name}"), bold, bold_family_name(name));
    }
}

/// The system font database, scanned once on first use (slow: do not call
/// from the UI thread).
fn system_db() -> &'static fontdb::Database {
    static DB: std::sync::OnceLock<fontdb::Database> = std::sync::OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

/// The system family called `name` (case-insensitive), regular and bold.
pub fn find_system_font(name: &str) -> Option<FontFace> {
    let db = system_db();
    let families = [fontdb::Family::Name(name)];
    let query = |weight| {
        db.query(&fontdb::Query {
            families: &families,
            weight,
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
        })
    };
    let read = |id| db.with_face_data(id, |data, index| (data.to_vec(), index));
    let regular_id = query(fontdb::Weight::NORMAL)?;
    let regular = read(regular_id)?;
    let bold = query(fontdb::Weight::BOLD)
        .filter(|&id| id != regular_id && db.face(id).is_some_and(|face| face.weight >= fontdb::Weight::SEMIBOLD))
        .and_then(read);
    Some(FontFace { regular, bold })
}

fn named_fonts() -> &'static std::sync::Mutex<NamedFonts> {
    static NAMED: std::sync::OnceLock<std::sync::Mutex<NamedFonts>> = std::sync::OnceLock::new();
    NAMED.get_or_init(|| std::sync::Mutex::new(NamedFonts::new(find_system_font)))
}

/// The family for a font name that is not a built-in one, loading the system
/// font of that name on first use. `None` while it is being looked up, when
/// the system has no such font, or until egui has taken the font in (the
/// frame after it was found): the caller keeps its current family meanwhile.
/// Never returns a `FontFamily::Name` egui does not know, which would panic.
pub fn ensure_family(ctx: &egui::Context, name: &str) -> Option<FontFamily> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let family = FontFamily::Name(name.into());
    if ctx.fonts(|f| f.definitions().families.contains_key(&family)) {
        return Some(family);
    }
    let mut named = named_fonts().lock().ok()?;
    let wake = ctx.clone();
    named.request(name, move || wake.request_repaint());
    let found = named.drain();
    let pass = ctx.cumulative_pass_nr();
    // Also again when a later `set_fonts` (the dialogs install fallbacks)
    // dropped what was registered, once egui had time to show the last one.
    let lost = named.lookup(name) == Some(Lookup::Found) && named.applied_at.is_none_or(|at| pass > at + 2);
    if found || lost {
        let mut defs = ctx.fonts(|f| f.definitions().clone());
        for (face_name, face) in named.faces() {
            register_named(&mut defs, face_name, face);
        }
        ctx.set_fonts(defs);
        named.applied_at = Some(pass);
        ctx.request_repaint();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face() -> FontFace {
        FontFace { regular: (vec![1], 0), bold: Some((vec![2], 1)) }
    }

    fn settle(named: &mut NamedFonts, name: &str) {
        for _ in 0..500 {
            named.drain();
            if named.lookup(name) != Some(Lookup::Pending) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("lookup of {name} never finished");
    }

    #[test]
    fn lookups_are_cached_hits_and_misses() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = calls.clone();
        let mut named = NamedFonts::new(move |name| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (name == "Fira Code").then(face)
        });
        assert_eq!(named.lookup("Fira Code"), None);
        for _ in 0..3 {
            named.request("Fira Code", || {});
            named.request("Nope", || {});
        }
        settle(&mut named, "Fira Code");
        settle(&mut named, "Nope");
        assert_eq!(named.lookup("Fira Code"), Some(Lookup::Found));
        assert_eq!(named.lookup("Nope"), Some(Lookup::Missing));
        named.request("Nope", || {});
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(named.faces().len(), 1);
    }

    #[test]
    fn a_found_family_is_registered_with_the_monospace_chain_after_it() {
        let mut defs = FontDefinitions::default();
        let mono = defs.families[&FontFamily::Monospace].clone();
        register_named(&mut defs, "Fira Code", &face());
        let regular = &defs.families[&FontFamily::Name("Fira Code".into())];
        assert_eq!(regular[0], "boo-user:Fira Code");
        assert_eq!(&regular[1..], mono.as_slice());
        let bold = &defs.families[&FontFamily::Name(bold_family_name("Fira Code").into())];
        assert_eq!(bold[0], "boo-user-bold:Fira Code");
        assert_eq!(defs.font_data["boo-user-bold:Fira Code"].index, 1);
        // Again: replaced, not duplicated.
        register_named(&mut defs, "Fira Code", &face());
        assert_eq!(defs.families[&FontFamily::Name("Fira Code".into())].len(), mono.len() + 1);
    }

    #[test]
    fn a_family_without_bold_registers_no_bold_family() {
        let mut defs = FontDefinitions::default();
        register_named(&mut defs, "X", &FontFace { regular: (vec![1], 0), bold: None });
        assert!(!defs.families.contains_key(&FontFamily::Name(bold_family_name("X").into())));
    }

    #[test]
    fn an_unknown_system_family_is_none() {
        assert_eq!(find_system_font("Definitely Not A Font 12345"), None);
    }

    #[test]
    fn an_empty_name_never_loads() {
        let ctx = egui::Context::default();
        assert_eq!(ensure_family(&ctx, "  "), None);
    }

    #[test]
    fn picks_the_first_file_that_exists() {
        let dir = std::env::temp_dir().join(format!("boo-fonts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let present = dir.join("b.ttf");
        std::fs::write(&present, b"x").unwrap();
        let list = vec![dir.join("a.ttf"), present.clone(), dir.join("c.ttf")];
        assert_eq!(first_existing(&list), Some(present.as_path()));
        assert_eq!(first_existing(&[dir.join("missing.ttf")]), None);
        // A folder is not a font.
        assert_eq!(first_existing(std::slice::from_ref(&dir)), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn every_platform_has_a_cjk_group() {
        assert!(candidate_groups().iter().any(|(name, files)| *name == "boo-cjk" && !files.is_empty()));
    }
}
