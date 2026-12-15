//! System fallback fonts: egui's built-in fonts cover Latin, Greek and Cyrillic
//! and a few symbols. CJK, box drawing beyond the basics and most symbols need a
//! font from the system, appended after the built-in ones so ASCII keeps the
//! default monospace metrics.

use std::path::{Path, PathBuf};

use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontTweak};
use eframe::epaint::text::{HintingTarget, SmoothHinting};

/// The tweak every terminal face gets: light hinting snaps only vertically,
/// so stems keep their designed width. Full hinting fits them horizontally
/// too and thins them, unlike the unhinted CoreText rendering of macOS.
fn mono_tweak() -> FontTweak {
    FontTweak {
        hinting_target: HintingTarget::Smooth(SmoothHinting { light: true, ..Default::default() }),
        ..Default::default()
    }
}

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
            // The only text font on macOS with ⏺ ⏵ ⏸ ⏹, which Claude Code
            // draws; without it they fall through to the colour emoji.
            ("boo-math", paths(&["/System/Library/Fonts/Supplemental/STIXTwoMath.otf"])),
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
    let data = data.tweak(mono_tweak());
    fonts.font_data.insert(MONO_BOLD_FAMILY.to_owned(), data.into());
    let mut chain = vec![MONO_BOLD_FAMILY.to_owned()];
    chain.extend(fonts.families.get(&FontFamily::Monospace).into_iter().flatten().cloned());
    fonts.families.insert(FontFamily::Name(MONO_BOLD_FAMILY.into()), chain);
    true
}

/// The system colour emoji font, ahead of egui's monochrome Noto Emoji: it
/// covers newer emoji and draws them in colour (epaint rasterizes `sbix`,
/// `CBDT` and `COLR` glyphs).
pub const EMOJI_FONT: &str = "boo-emoji";

/// egui's bundled monochrome emoji font, which [`EMOJI_FONT`] goes ahead of.
const NOTO_EMOJI: &str = "NotoEmoji-Regular";

fn emoji_candidates() -> Vec<PathBuf> {
    if cfg!(target_os = "windows") {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        vec![Path::new(&root).join("Fonts").join("seguiemj.ttf")]
    } else if cfg!(target_os = "macos") {
        vec![PathBuf::from("/System/Library/Fonts/Apple Color Emoji.ttc")]
    } else {
        [
            "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
            "/usr/share/fonts/noto/NotoColorEmoji.ttf",
            "/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf",
            "/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf",
            "/usr/share/fonts/TTF/NotoColorEmoji.ttf",
        ]
        .iter()
        .map(PathBuf::from)
        .collect()
    }
}

/// Nerd Font icons (U+E000–U+F8FF and the supplementary planes), bundled
/// as Ghostty bundles them: statuslines and prompts use them, and few
/// terminal fonts carry them.
const NERD_SYMBOLS: &str = "boo-nerd-symbols";

/// Adds the Nerd Font icons to the monospace chain, ahead of the system
/// fallbacks: some of those (CJK faces) fill the private use area with
/// other glyphs. Kept out of the proportional chain, where the Lucide UI
/// icons use the same code points.
fn install_nerd_symbols(fonts: &mut FontDefinitions) {
    fonts.font_data.insert(NERD_SYMBOLS.to_owned(), boo_plugin::style::NERD_SYMBOLS_FONT.clone());
    let chain = fonts.families.entry(FontFamily::Monospace).or_default();
    let at = fallback_slot(chain, NERD_SYMBOLS);
    chain.insert(at, NERD_SYMBOLS.to_owned());
}

/// Where `name` goes in a family chain: the colour emoji ahead of Noto Emoji,
/// every other fallback behind egui's text fonts and ahead of the icon and
/// emoji fonts. A symbol with a text glyph (✓, ⏺, ⚠) then draws as text; only
/// what no text font has, like 😀, falls through to the colour emoji.
fn fallback_slot(chain: &[String], name: &str) -> usize {
    let before: &[&str] =
        if name == EMOJI_FONT { &[NOTO_EMOJI] } else { &[boo_plugin::style::ICON_FONT, EMOJI_FONT, NOTO_EMOJI] };
    chain.iter().position(|n| before.contains(&n.as_str())).unwrap_or(chain.len())
}

/// Maps the system colour emoji font into both families, if there is one.
fn install_color_emoji(fonts: &mut FontDefinitions) -> bool {
    let candidates = emoji_candidates();
    let Some(path) = first_existing(&candidates) else { return false };
    let Ok(file) = std::fs::File::open(path) else { return false };
    // SAFETY: a system font file, which nothing rewrites while Boo runs.
    let Ok(map) = (unsafe { memmap2::Mmap::map(&file) }) else { return false };
    let blob: eframe::epaint::text::Blob = std::sync::Arc::new(map);
    fonts.font_data.insert(EMOJI_FONT.to_owned(), FontData::from_blob(blob, 0).into());
    for family in [FontFamily::Monospace, FontFamily::Proportional] {
        let chain = fonts.families.entry(family).or_default();
        let at = fallback_slot(chain, EMOJI_FONT);
        chain.insert(at, EMOJI_FONT.to_owned());
    }
    true
}

/// First file of `candidates` that exists.
pub fn first_existing(candidates: &[PathBuf]) -> Option<&Path> {
    candidates.iter().map(PathBuf::as_path).find(|path| path.is_file())
}

/// egui's fonts plus every system fallback font found, appended to both
/// families; with the names added. Reads the font files: slow, so the app
/// calls it on a worker ([`start_fallbacks`]).
fn fallback_definitions() -> (FontDefinitions, Vec<&'static str>) {
    let mut fonts = FontDefinitions::default();
    let mut added = Vec::new();
    // The system UI font goes first in the proportional family; the
    // fallbacks below go after it, behind egui's bundled fonts.
    if crate::native::fonts::install_ui_font(&mut fonts).is_some() {
        added.push(crate::native::fonts::UI_FONT);
    }
    install_nerd_symbols(&mut fonts);
    added.push(NERD_SYMBOLS);
    for (name, candidates) in candidate_groups() {
        let Some(path) = first_existing(&candidates) else { continue };
        let Ok(bytes) = std::fs::read(path) else { continue };
        fonts.font_data.insert(name.to_owned(), FontData::from_owned(bytes).into());
        for family in [FontFamily::Monospace, FontFamily::Proportional] {
            let chain = fonts.families.entry(family).or_default();
            let at = fallback_slot(chain, name);
            chain.insert(at, name.to_owned());
        }
        added.push(name);
    }
    if install_color_emoji(&mut fonts) {
        added.push(EMOJI_FONT);
    }
    if install_bold_mono(&mut fonts) {
        added.push(MONO_BOLD_FAMILY);
    }
    (fonts, added)
}

/// Appends every system fallback font found to both families; returns their
/// names. Blocks while the files are read (tests and dialogs; the app uses
/// [`start_fallbacks`]).
pub fn install_fallbacks(ctx: &egui::Context) -> Vec<&'static str> {
    let (mut fonts, added) = fallback_definitions();
    // The icon font and the weight families, after the UI font so a
    // weight family can start with its face.
    boo_plugin::style::install_fonts(&mut fonts);
    ctx.set_fonts(fonts);
    added
}

/// What the first frames draw with: egui's fonts and the icon font, which
/// is bundled and cheap. Pair with [`start_fallbacks`].
pub fn install_base_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    boo_plugin::style::install_fonts(&mut fonts);
    ctx.set_fonts(fonts);
}

/// Reads the system fallback fonts on a worker thread; hand the receiver to
/// [`poll_fallbacks`] every frame. The window repaints when they are in.
pub fn start_fallbacks(ctx: &egui::Context) -> Option<std::sync::mpsc::Receiver<FontDefinitions>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let wake = ctx.clone();
    std::thread::Builder::new()
        .name("boo-font-fallbacks".into())
        .spawn(move || {
            let _ = tx.send(fallback_definitions().0);
            wake.request_repaint();
        })
        .ok()?;
    Some(rx)
}

/// Puts the fallbacks read by [`start_fallbacks`] into egui once they are
/// there; true on the frame it does. egui uses the new fonts from the next
/// frame, so callers re-measure for a frame or two after.
pub fn poll_fallbacks(ctx: &egui::Context, pending: &mut Option<std::sync::mpsc::Receiver<FontDefinitions>>) -> bool {
    let Some(rx) = pending else { return false };
    let built = match rx.try_recv() {
        Ok(built) => built,
        Err(std::sync::mpsc::TryRecvError::Empty) => return false,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            *pending = None;
            return false;
        }
    };
    *pending = None;
    let mut defs = ctx.fonts(|f| f.definitions().clone());
    merge_fallbacks(&mut defs, built);
    // Families found meanwhile were chained to the monospace family as it was.
    if let Ok(named) = named_fonts().lock() {
        for (name, face) in named.faces() {
            register_named(&mut defs, name, face);
        }
    }
    ctx.set_fonts(defs);
    forget_app_font();
    ctx.request_repaint();
    true
}

const APP_FONT_PREFIX: &str = "boo-user:";

/// Adds what `built` (see [`fallback_definitions`]) has over `current`: the
/// fonts, their places in both families, the bold monospace family and the
/// weight families. Whatever `current` gained since (the app font, user
/// families) stays; the app font is taken off the front so the UI font can
/// take it, and [`apply_app_font`] puts it back.
fn merge_fallbacks(current: &mut FontDefinitions, built: FontDefinitions) {
    if let Some(chain) = current.families.get_mut(&FontFamily::Proportional) {
        if chain.first().is_some_and(|name| name.starts_with(APP_FONT_PREFIX)) {
            chain.remove(0);
        }
    }
    let wanted: Vec<(FontFamily, Vec<String>)> = [FontFamily::Monospace, FontFamily::Proportional]
        .into_iter()
        .map(|family| {
            let names = built.families.get(&family).cloned().unwrap_or_default();
            (family, names)
        })
        .collect();
    current.font_data.extend(built.font_data);
    for (family, names) in wanted {
        let chain = current.families.entry(family).or_default();
        for name in names {
            if chain.contains(&name) {
                continue;
            }
            if name == crate::native::fonts::UI_FONT {
                chain.insert(0, name);
            } else {
                let at = fallback_slot(chain, &name);
                chain.insert(at, name);
            }
        }
    }
    if current.font_data.contains_key(MONO_BOLD_FAMILY) {
        let mut chain = vec![MONO_BOLD_FAMILY.to_owned()];
        chain.extend(current.families.get(&FontFamily::Monospace).into_iter().flatten().cloned());
        current.families.insert(FontFamily::Name(MONO_BOLD_FAMILY.into()), chain);
    }
    boo_plugin::style::install_fonts(current);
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
        let data = data.tweak(mono_tweak());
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

/// Every installed family name, sorted and without repeats, for the family
/// pickers in Settings. The first call scans the system fonts (slow): run it
/// off the UI thread, or call [`warm_system_families`] early.
pub fn system_families() -> Vec<String> {
    tidy_families(system_db().faces().flat_map(|face| face.families.first().map(|(name, _)| name.clone())).collect())
}

/// Sorts family names, drops repeats and the private system families
/// (macOS names those with a leading dot, such as `.SF NS`).
fn tidy_families(mut names: Vec<String>) -> Vec<String> {
    names.retain(|name| !name.starts_with('.'));
    names.sort_by_cached_key(|name| name.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// Starts the system font scan on a thread so the first picker opens fast.
pub fn warm_system_families() {
    std::thread::spawn(|| {
        system_db();
    });
}

/// The family a font setting stands for: a generic name, a registered
/// family, or the installed font of that name. `fallback` while the font is
/// being looked up, when the name is empty, or when no such font exists.
pub fn family_or(ctx: &egui::Context, name: &str, fallback: &FontFamily) -> FontFamily {
    crate::profile_look::resolve_family(ctx, name, fallback)
}

/// The terminal family for the `fontName` setting. Call each frame; it is
/// the monospace family until the font is loaded. Its bold face, when it
/// has one, is found by `FontParts::measure` with `with_bold` true.
pub fn terminal_family(ctx: &egui::Context, font_name: &str) -> FontFamily {
    family_or(ctx, font_name, &FontFamily::Monospace)
}

/// The app font name the last [`apply_app_font`] settled on: shown, or reset
/// for an empty name. While it equals the setting, the call does nothing.
fn settled_app_font() -> &'static std::sync::Mutex<Option<String>> {
    static SETTLED: std::sync::OnceLock<std::sync::Mutex<Option<String>>> = std::sync::OnceLock::new();
    SETTLED.get_or_init(Default::default)
}

/// Makes [`apply_app_font`] look at the fonts again (they were rebuilt).
fn forget_app_font() {
    if let Ok(mut settled) = settled_app_font().lock() {
        *settled = None;
    }
}

/// Makes the user font `name` the first of egui's proportional family, so
/// all interface text uses it (glyphs it lacks fall through to the UI font).
/// The weight families follow: a strong label in the app font uses its bold
/// face (or its regular one), never the UI font beside regular app text.
/// An empty name, or one with no installed font, restores the default. Idempotent: call
/// each frame; once settled on `name` it neither allocates nor touches the
/// fonts, and while the font is still loading it keeps asking.
pub fn apply_app_font(ctx: &egui::Context, name: &str) {
    let name = name.trim();
    if settled_app_font().lock().is_ok_and(|settled| settled.as_deref() == Some(name)) {
        return;
    }
    let wanted = if name.is_empty() { None } else { ensure_family(ctx, name).map(|_| name) };
    // A lookup in flight keeps what is shown; only an empty name resets.
    if wanted.is_none() && !name.is_empty() {
        return;
    }
    let mut defs = ctx.fonts(|f| f.definitions().clone());
    if place_app_font(&mut defs, wanted) {
        ctx.set_fonts(defs);
        ctx.request_repaint();
    }
    if let Ok(mut settled) = settled_app_font().lock() {
        *settled = Some(name.to_owned());
    }
}

/// The prefix of the bold face [`register_named`] adds for a user family.
const APP_BOLD_PREFIX: &str = "boo-user-bold:";

/// Puts the app font `name` (registered by [`register_named`]) first in the
/// proportional family and in every weight family, or takes it out for
/// `None`. Returns whether a chain changed.
fn place_app_font(defs: &mut FontDefinitions, name: Option<&str>) -> bool {
    let regular = name.map(|name| format!("{APP_FONT_PREFIX}{name}"));
    let bold = name.map(|name| format!("{APP_BOLD_PREFIX}{name}")).filter(|face| defs.font_data.contains_key(face));
    let is_app = |face: &String| face.starts_with(APP_FONT_PREFIX) || face.starts_with(APP_BOLD_PREFIX);
    let mut changed = false;
    let mut place = |family: FontFamily, face: Option<&String>| {
        let Some(chain) = defs.families.get_mut(&family) else { return };
        let settled = match face {
            Some(face) => chain.first() == Some(face) && !chain.get(1).is_some_and(is_app),
            None => !chain.first().is_some_and(is_app),
        };
        if settled {
            return;
        }
        while chain.first().is_some_and(is_app) {
            chain.remove(0);
        }
        if let Some(face) = face {
            chain.insert(0, face.clone());
        }
        changed = true;
    };
    place(FontFamily::Proportional, regular.as_ref());
    for weight in boo_plugin::style::Weight::ALL {
        let face = match weight {
            boo_plugin::style::Weight::Regular => continue,
            boo_plugin::style::Weight::Medium => regular.as_ref(),
            _ => bold.as_ref().or(regular.as_ref()),
        };
        place(weight.family(), face);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_list_drops_private_names_and_repeats() {
        let names = ["Zapfino", ".SF NS", "menlo", "Menlo", ".AppleSystemUIFont"].map(String::from).to_vec();
        assert_eq!(tidy_families(names), ["menlo", "Zapfino"]);
    }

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
    fn the_app_font_leads_every_weight_and_leaves_cleanly() {
        use boo_plugin::style::Weight;
        let mut defs = FontDefinitions::default();
        boo_plugin::style::install_fonts(&mut defs);
        register_named(&mut defs, "X", &FontFace { regular: (vec![1], 0), bold: Some((vec![2], 0)) });
        assert!(place_app_font(&mut defs, Some("X")));
        assert_eq!(defs.families[&FontFamily::Proportional][0], "boo-user:X");
        assert_eq!(defs.families[&Weight::Medium.family()][0], "boo-user:X");
        assert_eq!(defs.families[&Weight::Semibold.family()][0], "boo-user-bold:X");
        assert_eq!(defs.families[&Weight::Bold.family()][0], "boo-user-bold:X");
        assert!(!place_app_font(&mut defs, Some("X")), "a second pass changes nothing");
        assert!(place_app_font(&mut defs, None));
        for family in [FontFamily::Proportional, Weight::Medium.family(), Weight::Semibold.family()] {
            assert!(!defs.families[&family].iter().any(|n| n.starts_with("boo-user")), "{family:?}");
        }
        assert!(!place_app_font(&mut defs, None));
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

    #[test]
    fn late_fallbacks_merge_behind_the_app_font_state() {
        let mut current = FontDefinitions::default();
        boo_plugin::style::install_fonts(&mut current);
        current.font_data.insert("boo-user:X".into(), FontData::from_owned(vec![1]).into());
        current.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "boo-user:X".into());
        let mut built = FontDefinitions::default();
        built.font_data.insert(MONO_BOLD_FAMILY.into(), FontData::from_owned(vec![2]).into());
        built.font_data.insert("boo-cjk".into(), FontData::from_owned(vec![3]).into());
        for family in [FontFamily::Monospace, FontFamily::Proportional] {
            built.families.get_mut(&family).unwrap().push("boo-cjk".into());
        }
        merge_fallbacks(&mut current, built);
        let proportional = &current.families[&FontFamily::Proportional];
        assert!(!proportional.iter().any(|n| n.starts_with(APP_FONT_PREFIX)), "app font is re-applied later");
        let cjk = proportional.iter().position(|n| n == "boo-cjk").unwrap();
        let icon = proportional.iter().position(|n| n == boo_plugin::style::ICON_FONT).unwrap();
        assert!(cjk < icon);
        assert_eq!(current.families[&FontFamily::Name(MONO_BOLD_FAMILY.into())][0], MONO_BOLD_FAMILY);
        // A second merge changes nothing.
        let before = current.families.clone();
        merge_fallbacks(&mut current, FontDefinitions::default());
        assert_eq!(current.families, before);
    }

    #[test]
    fn nerd_symbols_lead_the_monospace_fallbacks_only() {
        let mut fonts = FontDefinitions::default();
        install_nerd_symbols(&mut fonts);
        let mono = &fonts.families[&FontFamily::Monospace];
        let at = |name: &str| mono.iter().position(|n| n == name).unwrap();
        assert!(at(NERD_SYMBOLS) < at(NOTO_EMOJI), "{mono:?}");
        assert!(!fonts.families[&FontFamily::Proportional].iter().any(|n| n == NERD_SYMBOLS));
        assert_eq!(&(*boo_plugin::style::NERD_SYMBOLS_FONT.font).as_ref()[..4], &[0, 1, 0, 0], "a TrueType file");
    }

    #[test]
    fn text_fallbacks_go_ahead_of_the_colour_emoji() {
        let mut current = FontDefinitions::default();
        boo_plugin::style::install_fonts(&mut current);
        let mut built = FontDefinitions::default();
        for family in [FontFamily::Monospace, FontFamily::Proportional] {
            let chain = built.families.get_mut(&family).unwrap();
            for name in ["boo-symbols", EMOJI_FONT] {
                let at = fallback_slot(chain, name);
                chain.insert(at, name.to_owned());
            }
        }
        merge_fallbacks(&mut current, built);
        for family in [FontFamily::Monospace, FontFamily::Proportional] {
            let chain = &current.families[&family];
            let at = |name: &str| chain.iter().position(|n| n == name).unwrap();
            assert!(at("boo-symbols") < at(EMOJI_FONT), "{family:?}: {chain:?}");
            assert!(at(EMOJI_FONT) < at(NOTO_EMOJI), "{family:?}: {chain:?}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn media_symbols_have_a_text_glyph_on_macos() {
        let path = PathBuf::from("/System/Library/Fonts/Supplemental/STIXTwoMath.otf");
        let mut fonts = FontDefinitions::empty();
        fonts.font_data.insert("boo-math".into(), FontData::from_owned(std::fs::read(path).unwrap()).into());
        fonts.families.insert(FontFamily::Monospace, vec!["boo-math".into()]);
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        let font = egui::FontId::new(boo_plugin::style::Type::Body.font().size, FontFamily::Monospace);
        for c in ['\u{23fa}', '\u{23f5}', '\u{23f8}', '\u{23f9}'] {
            assert!(ctx.fonts_mut(|f| f.has_glyph(&font, c)), "{c}");
        }
    }
}
