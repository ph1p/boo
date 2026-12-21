//! Lucide stroke icons from the bundled icon font. Codepoints come from
//! `lucide-static`'s `font/codepoints.json` (generated, not typed by hand).
//! Manifests and models keep Swift's SF Symbol names; [`Icon::from_symbol`]
//! maps them here, in one table.

use egui::{Align2, Color32, FontFamily, FontId, Painter, Pos2, Rect, Response, RichText, Ui, Vec2};

use super::{Size, ICON_FAMILY};

/// Icon sizes, in points. Icons take the text color of their row.
pub struct IconSize;

impl IconSize {
    /// Inline: tabs, menus, rows.
    pub const INLINE: f32 = 14.0;
    /// Standard: sidebar rows, toolbars, icon buttons.
    pub const STANDARD: f32 = 16.0;
    /// Large: the panel switcher, workspace rows.
    pub const LARGE: f32 = 18.0;
    /// Hero: empty states and welcome.
    pub const HERO: f32 = 28.0;
}

macro_rules! icons {
    ($($variant:ident => ($code:literal, $name:literal),)*) => {
        /// A Lucide icon.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon {
            $($variant,)*
        }

        impl Icon {
            /// Every icon, in name order.
            pub const ALL: &'static [Icon] = &[$(Icon::$variant,)*];

            /// The icon's codepoint in the Lucide font.
            pub const fn codepoint(self) -> u32 {
                match self {
                    $(Icon::$variant => $code,)*
                }
            }

            /// The Lucide name (`folder-open`), as in its SVG file name.
            pub const fn lucide_name(self) -> &'static str {
                match self {
                    $(Icon::$variant => $name,)*
                }
            }
        }
    };
}

icons! {
    Activity => (0xE038, "activity"),
    AppWindow => (0xE426, "app-window"),
    Archive => (0xE041, "archive"),
    ArrowDown => (0xE042, "arrow-down"),
    ArrowLeft => (0xE048, "arrow-left"),
    ArrowRight => (0xE049, "arrow-right"),
    ArrowUp => (0xE04A, "arrow-up"),
    ArrowUpRight => (0xE04D, "arrow-up-right"),
    Bell => (0xE059, "bell"),
    Bookmark => (0xE060, "bookmark"),
    Bot => (0xE1BB, "bot"),
    Box => (0xE061, "box"),
    Braces => (0xE36A, "braces"),
    Bug => (0xE20C, "bug"),
    CaseSensitive => (0xE3D9, "case-sensitive"),
    Check => (0xE06C, "check"),
    ChevronDown => (0xE06D, "chevron-down"),
    ChevronLeft => (0xE06E, "chevron-left"),
    ChevronRight => (0xE06F, "chevron-right"),
    ChevronUp => (0xE070, "chevron-up"),
    ChevronsRight => (0xE073, "chevrons-right"),
    Circle => (0xE076, "circle"),
    CircleAlert => (0xE077, "circle-alert"),
    CircleArrowDown => (0xE078, "circle-arrow-down"),
    CircleArrowUp => (0xE07B, "circle-arrow-up"),
    CircleCheck => (0xE226, "circle-check"),
    CircleDot => (0xE345, "circle-dot"),
    CircleHelp => (0xE082, "circle-help"),
    CirclePlus => (0xE081, "circle-plus"),
    CircleStop => (0xE083, "circle-stop"),
    CircleX => (0xE084, "circle-x"),
    Clipboard => (0xE085, "clipboard"),
    Clock => (0xE087, "clock"),
    Cloud => (0xE088, "cloud"),
    CodeXml => (0xE206, "code-xml"),
    Columns2 => (0xE098, "columns-2"),
    Command => (0xE09A, "command"),
    Container => (0xE4D5, "container"),
    Copy => (0xE09E, "copy"),
    CornerDownLeft => (0xE0A1, "corner-down-left"),
    Cpu => (0xE0A9, "cpu"),
    Crown => (0xE1D6, "crown"),
    CreditCard => (0xE0AA, "credit-card"),
    Crosshair => (0xE0AC, "crosshair"),
    Database => (0xE0AD, "database"),
    Diff => (0xE30C, "diff"),
    Dot => (0xE44F, "dot"),
    Download => (0xE0B2, "download"),
    Ellipsis => (0xE0B6, "ellipsis"),
    EllipsisVertical => (0xE0B7, "ellipsis-vertical"),
    ExternalLink => (0xE0B9, "external-link"),
    Eye => (0xE0BA, "eye"),
    EyeOff => (0xE0BB, "eye-off"),
    File => (0xE0C0, "file"),
    FileCode => (0xE0C3, "file-code"),
    FileDiff => (0xE317, "file-diff"),
    FileImage => (0xE31C, "file-image"),
    FilePlus => (0xE0C9, "file-plus"),
    FileText => (0xE0CC, "file-text"),
    Film => (0xE0D0, "film"),
    Filter => (0xE460, "list-filter"),
    Folder => (0xE0D7, "folder"),
    FolderGit => (0xE40A, "folder-git-2"),
    FolderOpen => (0xE247, "folder-open"),
    FolderPlus => (0xE0D9, "folder-plus"),
    FolderTree => (0xE33C, "folder-tree"),
    Gauge => (0xE1BF, "gauge"),
    GitBranch => (0xE0E2, "git-branch"),
    GitCommit => (0xE0E3, "git-commit-horizontal"),
    GitCompare => (0xE359, "git-compare"),
    GitMerge => (0xE0E4, "git-merge"),
    GitPullRequest => (0xE0E5, "git-pull-request"),
    Globe => (0xE0E8, "globe"),
    GripVertical => (0xE0EB, "grip-vertical"),
    Hand => (0xE1D7, "hand"),
    HardDrive => (0xE0ED, "hard-drive"),
    Hash => (0xE0EF, "hash"),
    History => (0xE1F5, "history"),
    House => (0xE0F5, "house"),
    IdCard => (0xE617, "id-card"),
    Image => (0xE0F6, "image"),
    Inbox => (0xE0F7, "inbox"),
    Info => (0xE0F9, "info"),
    Key => (0xE0FD, "key"),
    Keyboard => (0xE284, "keyboard"),
    Layers => (0xE529, "layers"),
    LayoutGrid => (0xE0FF, "layout-grid"),
    Lightbulb => (0xE1C2, "lightbulb"),
    Link => (0xE102, "link"),
    List => (0xE106, "list"),
    ListChecks => (0xE1D0, "list-checks"),
    ListTree => (0xE408, "list-tree"),
    Loader => (0xE10A, "loader-circle"),
    Locate => (0xE1DA, "locate"),
    Lock => (0xE10B, "lock"),
    Mail => (0xE10F, "mail"),
    Maximize => (0xE113, "maximize-2"),
    MemoryStick => (0xE445, "memory-stick"),
    MessageSquare => (0xE117, "message-square"),
    Minimize => (0xE11B, "minimize-2"),
    Minus => (0xE11C, "minus"),
    Monitor => (0xE11D, "monitor"),
    Moon => (0xE11E, "moon"),
    MousePointer => (0xE1C3, "mouse-pointer-2"),
    Network => (0xE125, "network"),
    NotebookPen => (0xE596, "notebook-pen"),
    Package => (0xE129, "package"),
    Palette => (0xE1DD, "palette"),
    PanelLeft => (0xE12A, "panel-left"),
    PanelRight => (0xE431, "panel-right"),
    Pause => (0xE12E, "pause"),
    Pencil => (0xE1F9, "pencil"),
    Pin => (0xE259, "pin"),
    PinOff => (0xE2B6, "pin-off"),
    Play => (0xE13C, "play"),
    Plus => (0xE13D, "plus"),
    Puzzle => (0xE29C, "puzzle"),
    RefreshCw => (0xE145, "refresh-cw"),
    Regex => (0xE1FC, "regex"),
    Replace => (0xE3DB, "replace"),
    ReplaceAll => (0xE3DC, "replace-all"),
    Rocket => (0xE286, "rocket"),
    RotateCcw => (0xE148, "rotate-ccw"),
    Rows2 => (0xE439, "rows-2"),
    Save => (0xE14D, "save"),
    ScanSearch => (0xE537, "scan-search"),
    ScrollText => (0xE45F, "scroll-text"),
    Search => (0xE151, "search"),
    Server => (0xE153, "server"),
    Settings => (0xE154, "settings"),
    Shield => (0xE158, "shield"),
    Ship => (0xE502, "ship-wheel"),
    SkipBack => (0xE15F, "skip-back"),
    SkipForward => (0xE160, "skip-forward"),
    SlidersHorizontal => (0xE29A, "sliders-horizontal"),
    Smartphone => (0xE163, "smartphone"),
    Sparkles => (0xE412, "sparkles"),
    Square => (0xE167, "square"),
    SquareCheck => (0xE559, "square-check"),
    SquarePlay => (0xE481, "square-play"),
    SquareTerminal => (0xE20A, "square-terminal"),
    Star => (0xE176, "star"),
    StickyNote => (0xE303, "sticky-note"),
    Sun => (0xE178, "sun"),
    Tag => (0xE17F, "tag"),
    Terminal => (0xE181, "terminal"),
    TextCursorInput => (0xE265, "text-cursor-input"),
    TextSelect => (0xE6EA, "text-select"),
    Trash => (0xE18E, "trash-2"),
    TriangleAlert => (0xE193, "triangle-alert"),
    Type => (0xE198, "type"),
    Undo => (0xE2A1, "undo-2"),
    Upload => (0xE19E, "upload"),
    User => (0xE19F, "user"),
    Users => (0xE1A4, "users"),
    WholeWord => (0xE3DF, "whole-word"),
    Wrench => (0xE1B1, "wrench"),
    X => (0xE1B2, "x"),
    Zap => (0xE1B4, "zap"),
}

/// SF Symbol names (Swift's manifests, models and saved state) to icons.
/// A longer name falls back to its shorter prefix (`gauge.with.dots` to
/// `gauge`), so only the distinct names are listed.
pub const SYMBOLS: &[(&str, Icon)] = &[
    ("archivebox", Icon::Archive),
    ("arrow.clockwise", Icon::RefreshCw),
    ("arrow.counterclockwise", Icon::RotateCcw),
    ("arrow.down", Icon::ArrowDown),
    ("arrow.down.circle", Icon::CircleArrowDown),
    ("arrow.left", Icon::ArrowLeft),
    ("arrow.right", Icon::ArrowRight),
    ("arrow.triangle.branch", Icon::GitBranch),
    ("arrow.triangle.merge", Icon::GitMerge),
    ("arrow.triangle.pull", Icon::GitPullRequest),
    ("arrow.up", Icon::ArrowUp),
    ("arrow.up.circle", Icon::CircleArrowUp),
    ("arrow.up.right.square", Icon::ExternalLink),
    ("arrow.uturn.backward", Icon::Undo),
    ("bell", Icon::Bell),
    ("bolt", Icon::Zap),
    ("book", Icon::NotebookPen),
    ("bookmark", Icon::Bookmark),
    ("bubble.left", Icon::MessageSquare),
    ("checkmark", Icon::Check),
    ("checkmark.circle", Icon::CircleCheck),
    ("chevron.down", Icon::ChevronDown),
    ("chevron.left", Icon::ChevronLeft),
    ("chevron.right", Icon::ChevronRight),
    ("chevron.up", Icon::ChevronUp),
    ("circle", Icon::Circle),
    ("clock", Icon::Clock),
    ("clock.arrow.circlepath", Icon::History),
    ("cloud", Icon::Cloud),
    ("command", Icon::Command),
    ("cpu", Icon::Cpu),
    ("creditcard", Icon::CreditCard),
    ("cube", Icon::Box),
    ("curlybraces", Icon::Braces),
    ("cursorarrow", Icon::MousePointer),
    ("cylinder", Icon::Database),
    ("desktopcomputer", Icon::Monitor),
    ("doc", Icon::File),
    ("doc.on.clipboard", Icon::Clipboard),
    ("doc.on.doc", Icon::Copy),
    ("doc.text", Icon::FileText),
    ("ellipsis", Icon::Ellipsis),
    ("envelope", Icon::Mail),
    ("exclamationmark.circle", Icon::CircleAlert),
    ("exclamationmark.triangle", Icon::TriangleAlert),
    ("eye", Icon::Eye),
    ("eye.slash", Icon::EyeOff),
    ("film", Icon::Film),
    ("folder", Icon::Folder),
    ("folder.badge.plus", Icon::FolderPlus),
    ("gauge", Icon::Gauge),
    ("gear", Icon::Settings),
    ("gearshape", Icon::Settings),
    ("globe", Icon::Globe),
    ("hammer", Icon::Wrench),
    ("hand.wave", Icon::Hand),
    ("helm", Icon::Ship),
    ("house", Icon::House),
    ("info.circle", Icon::Info),
    ("internaldrive", Icon::HardDrive),
    ("iphone", Icon::Smartphone),
    ("key", Icon::Key),
    ("keyboard", Icon::Keyboard),
    ("ladybug", Icon::Bug),
    ("lightbulb", Icon::Lightbulb),
    ("link", Icon::Link),
    ("list.bullet", Icon::List),
    ("location", Icon::Locate),
    ("lock", Icon::Lock),
    ("macwindow", Icon::AppWindow),
    ("magnifyingglass", Icon::Search),
    ("memorychip", Icon::MemoryStick),
    ("minus", Icon::Minus),
    ("moon", Icon::Moon),
    ("network", Icon::Network),
    ("note", Icon::NotebookPen),
    ("number", Icon::Hash),
    ("paintbrush", Icon::Palette),
    ("paintpalette", Icon::Palette),
    ("pause", Icon::Pause),
    ("pencil", Icon::Pencil),
    ("person", Icon::User),
    ("person.2", Icon::Users),
    ("person.text.rectangle", Icon::IdCard),
    ("photo", Icon::Image),
    ("pin", Icon::Pin),
    ("pin.slash", Icon::PinOff),
    ("play", Icon::Play),
    ("play.square.stack", Icon::SquarePlay),
    ("plus", Icon::Plus),
    ("puzzlepiece", Icon::Puzzle),
    ("rectangle.split.1x2", Icon::Rows2),
    ("rectangle.split.2x1", Icon::Columns2),
    ("rectangle.stack", Icon::Layers),
    ("return", Icon::CornerDownLeft),
    ("scope", Icon::Crosshair),
    ("server.rack", Icon::Server),
    ("shield", Icon::Shield),
    ("shippingbox", Icon::Package),
    ("sidebar.left", Icon::PanelLeft),
    ("sidebar.right", Icon::PanelRight),
    ("slider.horizontal.3", Icon::SlidersHorizontal),
    ("sparkles", Icon::Sparkles),
    ("square", Icon::Square),
    ("square.and.arrow.down", Icon::Download),
    ("square.and.arrow.up", Icon::Upload),
    ("square.grid.2x2", Icon::LayoutGrid),
    ("star", Icon::Star),
    ("stop", Icon::CircleStop),
    ("sun.max", Icon::Sun),
    ("tag", Icon::Tag),
    ("terminal", Icon::SquareTerminal),
    ("text.cursor", Icon::TextCursorInput),
    ("textformat", Icon::Type),
    ("trash", Icon::Trash),
    ("tray", Icon::Inbox),
    ("wrench", Icon::Wrench),
    ("wrench.and.screwdriver", Icon::Wrench),
    ("xmark", Icon::X),
];

impl Icon {
    /// What an unknown name draws: a neutral shape, never a letter or emoji.
    pub const FALLBACK: Icon = Icon::Circle;

    /// The icon as a character of the icon font.
    pub const fn char(self) -> char {
        match char::from_u32(self.codepoint()) {
            Some(c) => c,
            None => ' ',
        }
    }

    /// The icon as a one-character string of the icon font.
    pub fn text(self) -> String {
        self.char().to_string()
    }

    /// The icon font at `size`.
    pub fn font(size: f32) -> FontId {
        FontId::new(size, FontFamily::Name(ICON_FAMILY.into()))
    }

    /// The icon as rich text at `size` (for buttons and menu items).
    pub fn rich(self, size: f32) -> RichText {
        RichText::new(self.text()).font(Self::font(size))
    }

    /// The icon for a Lucide name (`folder-open`).
    pub fn from_lucide(name: &str) -> Option<Icon> {
        Self::ALL.iter().copied().find(|icon| icon.lucide_name() == name)
    }

    /// The icon for an SF Symbol name (exact, then by shorter dot
    /// prefixes: `gauge.with.dots.needle.33percent` is `gauge`), or a
    /// Lucide name; anything else is [`Icon::FALLBACK`].
    pub fn from_symbol(name: &str) -> Icon {
        let name = name.trim().trim_end_matches(".fill");
        let mut key = name;
        loop {
            if let Some((_, icon)) = SYMBOLS.iter().find(|(n, _)| *n == key) {
                return *icon;
            }
            match key.rfind('.') {
                Some(dot) => key = key[..dot].trim_end_matches(".fill"),
                None => break,
            }
        }
        Self::from_lucide(name).unwrap_or(Self::FALLBACK)
    }
}

impl std::fmt::Display for Icon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.char())
    }
}

/// Draws `icon` centered on `center`, `size` points tall, in `color`;
/// returns the icon's square.
pub fn paint_icon(painter: &Painter, center: Pos2, icon: Icon, size: f32, color: Color32) -> Rect {
    painter.text(center, Align2::CENTER_CENTER, icon.char(), Icon::font(size), color);
    Rect::from_center_size(center, Vec2::splat(size))
}

/// [`paint_icon`] turned by `angle` radians about its center: a chevron
/// that turns from right to down as its section opens.
pub fn paint_icon_rotated(painter: &Painter, center: Pos2, icon: Icon, size: f32, angle: f32, color: Color32) {
    let galley = painter.layout_no_wrap(icon.char().to_string(), Icon::font(size), color);
    let rot = egui::emath::Rot2::from_angle(angle);
    let pos = center - rot * (galley.size() / 2.0);
    painter.add(egui::epaint::TextShape::new(pos, galley, color).with_angle(angle));
}
/// Style helpers on [`Ui`].
pub trait UiExt {
    /// A borderless [`Size::ICON_BUTTON`] square with an
    /// [`IconSize::STANDARD`] icon: the icon variant of [`super::Button`]
    /// (muted icon, a hover fill, a body-size tooltip).
    fn icon_button(&mut self, icon: Icon, tooltip: &str) -> Response;

    /// [`UiExt::icon_button`] at another box and icon size (a
    /// [`Size::CONTROL_SM`] box with an [`IconSize::INLINE`] icon in
    /// panels).
    fn icon_button_sized(&mut self, icon: Icon, side: f32, icon_size: f32, tooltip: &str) -> Response;
}

impl UiExt for Ui {
    fn icon_button(&mut self, icon: Icon, tooltip: &str) -> Response {
        self.icon_button_sized(icon, Size::ICON_BUTTON, IconSize::STANDARD, tooltip)
    }

    fn icon_button_sized(&mut self, icon: Icon, side: f32, icon_size: f32, tooltip: &str) -> Response {
        self.add(super::Button::icon_only(icon).square(side, icon_size).tooltip(tooltip))
    }
}
