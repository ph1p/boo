//! The dialog behind Edit Workspace…, Edit Group… and New Group… in the
//! workspace, group and tab group menus: a name field, colour swatches with
//! a custom colour, and for a workspace the settings it overrides. Native
//! menus cannot hold any of these, so they open this instead.
//!
//! It also takes every choice made in those menus ([`workspace_menu`]): an
//! app action goes on to the app, an edit opens here.

use boo_core::pane::WorkspaceColor;
use boo_core::settings::{NewTabCwdMode, SidebarPosition, TabOverflowMode, VerticalTabSide};
use boo_core::workspace::{Rgb, WorkspaceSettings};
use boo_core::Id;
use boo_plugin::style::{Button, Select, Size, Space, Type};
use boo_plugin::theme::Theme;
use boo_plugin::ui::{form, swatch, Dialog, Outcome, DIALOG_WIDTH, SWATCH};
use boo_plugin::FilePick;
use eframe::egui::{self, vec2, Color32, Stroke};

use super::tab_ops::TabOp;
use super::workspace_menu::{self, Choice};
use super::workspace_ops::WorkspaceOp;
use super::{ChromeAction, Cx, Keyboard, Part, Slot};
use crate::plugin_host::PluginHost;

/// A workspace or group colour: a preset, or one the user picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tint {
    Preset(WorkspaceColor),
    Custom([u8; 3]),
}

impl Tint {
    /// The tint a resolved 8-bit colour stands for: the preset it matches,
    /// else a custom one. `None` is no colour.
    pub fn of(color: Option<[u8; 3]>) -> Self {
        let Some(rgb @ [r, g, b]) = color else { return Tint::Preset(WorkspaceColor::None) };
        WorkspaceColor::ALL
            .into_iter()
            .find(|preset| preset.rgb() == Some((r, g, b)))
            .map_or(Tint::Custom(rgb), Tint::Preset)
    }

    /// The colour to draw; `None` for no colour.
    fn rgb(self) -> Option<[u8; 3]> {
        match self {
            Tint::Preset(color) => color.rgb().map(|(r, g, b)| [r, g, b]),
            Tint::Custom(rgb) => Some(rgb),
        }
    }
}

/// "#RRGGBB" of `color`.
fn hex_of(color: [u8; 3]) -> String {
    Rgb::from_rgb8(color).hex_string()
}

/// `hex` ("#RRGGBB" or "RRGGBB") as 8-bit RGB.
fn parse_hex(hex: &str) -> Option<[u8; 3]> {
    Rgb::from_hex(hex).map(Rgb::to_rgb8)
}

/// What the dialog edits, and the values it starts from.
#[derive(Clone, Debug, PartialEq)]
pub enum EditTarget {
    /// `folder` and `settings` are read from the core when the dialog
    /// opens; `folder` writes home as `~`.
    Workspace {
        id: Id,
        name: String,
        tint: Tint,
        folder: String,
        settings: Box<WorkspaceSettings>,
    },
    WorkspaceGroup {
        id: String,
        name: String,
        tint: Tint,
    },
    /// A new workspace group holding `workspace`.
    NewWorkspaceGroup {
        workspace: Id,
        name: String,
    },
    TabGroup {
        pane: Id,
        group: Id,
        name: String,
        color: WorkspaceColor,
    },
}

impl EditTarget {
    fn title(&self) -> &'static str {
        match self {
            EditTarget::Workspace { .. } => "Edit Workspace",
            EditTarget::WorkspaceGroup { .. } | EditTarget::TabGroup { .. } => "Edit Group",
            EditTarget::NewWorkspaceGroup { .. } => "New Group",
        }
    }

    fn primary(&self) -> &'static str {
        match self {
            EditTarget::NewWorkspaceGroup { .. } => "Create",
            _ => "Save",
        }
    }

    fn name(&self) -> &str {
        match self {
            EditTarget::Workspace { name, .. }
            | EditTarget::WorkspaceGroup { name, .. }
            | EditTarget::NewWorkspaceGroup { name, .. }
            | EditTarget::TabGroup { name, .. } => name,
        }
    }

    fn tint(&self) -> Option<Tint> {
        match self {
            EditTarget::Workspace { tint, .. } | EditTarget::WorkspaceGroup { tint, .. } => Some(*tint),
            EditTarget::TabGroup { color, .. } => Some(Tint::Preset(*color)),
            EditTarget::NewWorkspaceGroup { .. } => None,
        }
    }

    fn folder(&self) -> Option<&str> {
        match self {
            EditTarget::Workspace { folder, .. } => Some(folder),
            _ => None,
        }
    }

    fn settings(&self) -> Option<&WorkspaceSettings> {
        match self {
            EditTarget::Workspace { settings, .. } => Some(settings),
            _ => None,
        }
    }

    /// The colours to offer: workspaces and their groups may be neutral;
    /// tab groups always have one; a new group takes the next free one.
    fn palette(&self) -> &'static [WorkspaceColor] {
        match self {
            EditTarget::Workspace { .. } | EditTarget::WorkspaceGroup { .. } => &WorkspaceColor::ALL,
            EditTarget::TabGroup { .. } => &WorkspaceColor::PALETTE,
            EditTarget::NewWorkspaceGroup { .. } => &[],
        }
    }

    /// Whether a custom colour may be picked: tab groups take presets only.
    fn custom(&self) -> bool {
        matches!(self, EditTarget::Workspace { .. } | EditTarget::WorkspaceGroup { .. })
    }
}

/// The values the dialog holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub name: String,
    pub tint: Option<Tint>,
    /// Present for a workspace.
    pub folder: Option<String>,
    pub settings: Option<WorkspaceSettings>,
}

impl Draft {
    fn of(target: &EditTarget) -> Self {
        Draft {
            name: target.name().to_string(),
            tint: target.tint(),
            folder: target.folder().map(str::to_string),
            settings: target.settings().cloned(),
        }
    }
}

/// What saving `draft` for `target` asks the app to do: only what changed.
/// An empty name or folder keeps the old one.
pub fn commit(target: &EditTarget, draft: &Draft) -> Vec<ChromeAction> {
    let name = draft.name.trim();
    let renamed = (!name.is_empty() && name != target.name()).then(|| name.to_string());
    let tint = draft.tint.filter(|t| Some(*t) != target.tint());
    let mut out = Vec::new();
    let ws = |op| ChromeAction::Workspace(op);
    match target {
        EditTarget::Workspace { id, folder: old, settings, .. } => {
            let workspace = *id;
            let folder = draft.folder.as_deref().map(str::trim).filter(|f| !f.is_empty() && f != old);
            out.extend(folder.map(|folder| ws(WorkspaceOp::SetFolder { workspace, folder: folder.to_string() })));
            out.extend(renamed.map(|name| ChromeAction::Rename(workspace, name)));
            out.extend(tint.map(|tint| match tint {
                Tint::Preset(color) => ws(WorkspaceOp::SetColor { workspace, color }),
                Tint::Custom(rgb) => ws(WorkspaceOp::SetCustomColor { workspace, color: Rgb::from_rgb8(rgb) }),
            }));
            if let Some(new) = draft.settings.as_ref().filter(|new| *new != &**settings) {
                out.push(ws(WorkspaceOp::SetSettings { workspace, settings: Box::new(new.clone()) }));
            }
        }
        EditTarget::WorkspaceGroup { id, .. } => {
            out.extend(renamed.map(|name| ws(WorkspaceOp::RenameGroup { group: id.clone(), name })));
            out.extend(tint.map(|tint| match tint {
                Tint::Preset(color) => ws(WorkspaceOp::SetGroupColor { group: id.clone(), color }),
                Tint::Custom(rgb) => {
                    ws(WorkspaceOp::SetGroupCustomColor { group: id.clone(), color: Rgb::from_rgb8(rgb) })
                }
            }));
        }
        EditTarget::NewWorkspaceGroup { workspace, name: suggested } => {
            let name = if name.is_empty() { suggested.clone() } else { name.to_string() };
            out.push(ws(WorkspaceOp::NewGroup { workspace: *workspace, name }));
        }
        EditTarget::TabGroup { pane, group, .. } => {
            let (pane, group) = (*pane, *group);
            out.extend(renamed.map(|name| ChromeAction::Tab(TabOp::RenameGroup { pane, group, name })));
            if let Some(Tint::Preset(color)) = tint {
                out.push(ChromeAction::Tab(TabOp::SetGroupColor { pane, group, color }));
            }
        }
    }
    out
}

/// What the settings pickers offer, and what Inherit stands for: read once
/// when the dialog opens.
struct Choices {
    profiles: Vec<String>,
    themes: Vec<String>,
    fonts: Vec<String>,
    /// The theme follows the system appearance: a light theme may be set.
    auto_theme: bool,
    profile: Option<String>,
    theme: String,
    light_theme: String,
    font: String,
    font_size: f64,
    sidebar: SidebarPosition,
    overflow: TabOverflowMode,
    tab_side: VerticalTabSide,
    new_tab: NewTabCwdMode,
}

impl Choices {
    fn read(cx: &Cx) -> Self {
        let fonts = crate::fonts::system_families();
        cx.core.handler().with_state(|state| {
            let s = &state.settings;
            let auto_theme = s.auto_theme();
            Choices {
                profiles: state.profiles.iter().map(|p| p.name.clone()).collect(),
                themes: boo_app::themes::all_names(s),
                fonts,
                auto_theme,
                profile: s.default_profile(),
                theme: if auto_theme { s.dark_theme_name() } else { s.theme_name() },
                light_theme: s.light_theme_name(),
                font: s.font_name(),
                font_size: s.font_size(),
                sidebar: s.sidebar_position(),
                overflow: s.tab_overflow_mode(),
                tab_side: s.vertical_tab_side(),
                new_tab: s.new_tab_cwd_mode(),
            }
        })
    }
}

/// The home folder, then the folder (home as `~`) and settings of workspace
/// `id` as the core has them now.
fn current_of(cx: &Cx, id: Id) -> (String, Option<(String, WorkspaceSettings)>) {
    cx.core.handler().with_state(|state| {
        let home = state.paths.home().to_string_lossy().into_owned();
        let mut all = state.windows.iter().flat_map(|w| &w.workspaces);
        let current = all
            .find(|ws| ws.id == id)
            .map(|ws| (boo_core::worktree::abbreviate(&ws.folder_path, Some(&home)), ws.settings.clone()));
        (home, current)
    })
}

/// The dialog's state while it is open.
struct Editing {
    target: EditTarget,
    draft: Draft,
    /// The custom colour, kept while a preset is picked so going back to
    /// Custom finds it again.
    custom: [u8; 3],
    /// The hex field's text, which may be half typed.
    hex: String,
    /// Present for a workspace.
    choices: Option<Choices>,
    /// The home folder `~` stands for in the folder field.
    home: String,
    /// The name field still needs the focus.
    focus: bool,
}

/// A custom colour to start from when none was picked yet.
const FIRST_CUSTOM: [u8; 3] = [0x7C, 0x6C, 0xF2];

/// The width of the dialog with workspace settings.
const SETTINGS_WIDTH: f32 = 440.0;

/// The dialog: an overlay part, modal while open.
#[derive(Default)]
pub struct EditPopover {
    editing: Option<Editing>,
}

impl EditPopover {
    /// Opens the dialog on `target`; a workspace's settings and the
    /// pickers' options are read from the core now.
    pub fn open(&mut self, mut target: EditTarget, cx: &Cx) {
        let mut choices = None;
        let mut home = String::new();
        if let EditTarget::Workspace { id, folder, settings, .. } = &mut target {
            let (own_home, current) = current_of(cx, *id);
            home = own_home;
            if let Some((current_folder, current)) = current {
                *folder = current_folder;
                **settings = current;
            }
            choices = Some(Choices::read(cx));
        }
        let draft = Draft::of(&target);
        let custom = draft.tint.and_then(Tint::rgb).unwrap_or(FIRST_CUSTOM);
        let hex = hex_of(custom);
        self.editing = Some(Editing { target, draft, custom, hex, choices, home, focus: true });
    }

    pub fn is_open(&self) -> bool {
        self.editing.is_some()
    }
}

impl Part for EditPopover {
    fn id(&self) -> &'static str {
        "edit-popover"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        if self.is_open() {
            Keyboard::Exclusive
        } else {
            Keyboard::None
        }
    }

    fn modal(&self, _cx: &Cx) -> bool {
        self.is_open()
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let mut out = Vec::new();
        match workspace_menu::take(ui.ctx()) {
            Some(Choice::Do(action)) => out.push(action),
            Some(Choice::Edit(target)) => self.open(target, cx),
            Some(Choice::Rename(target)) => super::inline_rename::request(ui.ctx(), target),
            None => {}
        }
        let Some(editing) = self.editing.as_mut() else { return out };
        let tokens = cx.tokens;
        let has_settings = editing.choices.is_some();
        let reset = editing.draft.settings.as_ref().is_some_and(|s| !s.is_empty());
        let mut dialog = Dialog::new("boo.edit_popover", editing.target.title())
            .primary(editing.target.primary())
            .width(if has_settings { SETTINGS_WIDTH } else { DIALOG_WIDTH });
        if reset {
            dialog = dialog.alternate("Reset Settings");
        }
        let outcome = dialog.show(ui.ctx(), |ui, theme| {
            form::group(ui, theme, "", |group| {
                let field = labeled(group, "Name", |ui| {
                    let hint = editing.target.name().to_string();
                    ui.add(
                        egui::TextEdit::singleline(&mut editing.draft.name)
                            .hint_text(hint)
                            .font(form::BODY.font())
                            .desired_width(f32::INFINITY)
                            .margin(vec2(Space::MD, Space::XS)),
                    )
                });
                if editing.focus {
                    field.request_focus();
                    editing.focus = false;
                }
                if let Some(folder) = editing.draft.folder.as_mut() {
                    labeled(group, "Folder", |ui| folder_row(ui, folder, &editing.home));
                }
                if !editing.target.palette().is_empty() {
                    labeled(group, "Colour", |ui| color_row(ui, theme, editing, |color| tokens.group_color(color)));
                    if matches!(editing.draft.tint, Some(Tint::Custom(_))) {
                        labeled(group, "Custom", |ui| custom_row(ui, editing));
                    }
                }
            });
            if let (Some(choices), Some(settings)) = (&editing.choices, editing.draft.settings.as_mut()) {
                settings_groups(ui, theme, choices, settings);
                form::footer(ui, theme, "Inherit follows the app settings. A tab's own profile still wins.");
            }
        });
        match outcome {
            Outcome::Open => {}
            Outcome::Confirm => {
                out.extend(commit(&editing.target, &editing.draft));
                self.editing = None;
            }
            // Reset Settings: every setting back to Inherit; the dialog stays.
            Outcome::Alternate => {
                if let Some(settings) = editing.draft.settings.as_mut() {
                    *settings = WorkspaceSettings::default();
                }
            }
            Outcome::Cancel => self.editing = None,
        }
        out
    }
}

/// The width of a [`labeled`] row's label.
const LABEL_WIDTH: f32 = 72.0;

/// A row of `group`: `label` on the left, then what `add` draws in the
/// rest of the width.
fn labeled<R>(group: &mut form::Group, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let text = group.theme().text;
    group.block(|ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(Size::CONTROL);
            let (rect, _) = ui.allocate_exact_size(vec2(LABEL_WIDTH, Size::CONTROL), egui::Sense::hover());
            let at = egui::pos2(rect.left(), rect.center().y);
            ui.painter().text(at, egui::Align2::LEFT_CENTER, label, form::BODY.font(), text);
            add(ui)
        })
        .inner
    })
}

/// The base folder: its path, and Choose… for the system's folder panel.
fn folder_row(ui: &mut egui::Ui, folder: &mut String, home: &str) {
    ui.spacing_mut().item_spacing.x = Space::SM;
    let choose = Button::secondary("Choose…");
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.add(choose).clicked() {
            let mut pick = FilePick::folder("Workspace Folder");
            let shown = std::path::PathBuf::from(boo_core::path::expanding_tilde(folder.trim(), home));
            pick.directory = shown.is_dir().then_some(shown);
            if let Some(path) = crate::file_dialog::pick(&pick) {
                *folder = boo_core::worktree::abbreviate(&path.to_string_lossy(), Some(home));
            }
        }
        ui.add(
            egui::TextEdit::singleline(folder)
                .font(Type::MonoBody.font())
                .desired_width(ui.available_width())
                .margin(vec2(Space::MD, Space::XS)),
        );
    });
}

/// The preset swatches, then the custom colour well.
fn color_row(ui: &mut egui::Ui, theme: &Theme, editing: &mut Editing, fill: impl Fn(WorkspaceColor) -> Color32) {
    ui.spacing_mut().item_spacing.x = Space::XS;
    for &color in editing.target.palette() {
        let shown = (color != WorkspaceColor::None).then(|| fill(color));
        let picked = editing.draft.tint == Some(Tint::Preset(color));
        if swatch(ui, theme, shown, picked, &color.label()).clicked() {
            editing.draft.tint = Some(Tint::Preset(color));
        }
    }
    if editing.target.custom() {
        let picked = matches!(editing.draft.tint, Some(Tint::Custom(_)));
        if custom_well(ui, theme, picked.then_some(editing.custom), picked).clicked() {
            editing.draft.tint = Some(Tint::Custom(editing.custom));
        }
    }
}

/// The custom colour: a picker and its hex value.
fn custom_row(ui: &mut egui::Ui, editing: &mut Editing) {
    let mut rgb = editing.custom;
    ui.spacing_mut().interact_size = vec2(Size::CONTROL * 1.5, Size::CONTROL_SM);
    if ui.color_edit_button_srgb(&mut rgb).changed() {
        editing.custom = rgb;
        editing.hex = hex_of(rgb);
    }
    ui.add_space(Space::SM);
    let hex = egui::TextEdit::singleline(&mut editing.hex)
        .hint_text("#RRGGBB")
        .font(Type::MonoBody.font())
        .desired_width(Size::CONTROL * 3.0)
        .margin(vec2(Space::MD, Space::XS));
    if ui.add(hex).changed() {
        if let Some(rgb) = parse_hex(&editing.hex) {
            editing.custom = rgb;
        }
    }
    editing.draft.tint = Some(Tint::Custom(editing.custom));
}

/// The macOS colour well: a hue ring, filled with `color` once picked.
fn custom_well(ui: &mut egui::Ui, theme: &Theme, color: Option<[u8; 3]>, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(SWATCH, SWATCH), egui::Sense::click());
    let painter = ui.painter();
    let center = rect.center();
    let outer = SWATCH / 2.0 - Size::ACTIVE_RING / 2.0;
    if selected || response.hovered() {
        let ring = if selected { theme.text } else { theme.separator };
        painter.circle_stroke(center, outer, Stroke::new(Size::ACTIVE_RING, ring));
    }
    // The hue ring, in short arcs.
    let radius = SWATCH / 2.0 - Size::ACTIVE_RING - Space::XXS;
    let band = 2.5;
    let steps = 48;
    for step in 0..steps {
        let turn = |i: usize| std::f32::consts::TAU * i as f32 / steps as f32 - std::f32::consts::FRAC_PI_2;
        let (from, to) = (turn(step), turn(step + 1) + 0.02);
        let r = radius - band / 2.0;
        let point = |a: f32| center + vec2(a.cos(), a.sin()) * r;
        let hue = egui::ecolor::Hsva::new(step as f32 / steps as f32, 0.75, 1.0, 1.0);
        painter.line_segment([point(from), point(to)], Stroke::new(band, Color32::from(hue)));
    }
    let inner = radius - band - 1.5;
    match color {
        Some([r, g, b]) => {
            painter.circle_filled(center, inner, Color32::from_rgb(r, g, b));
        }
        None => {
            let stroke = Stroke::new(1.25, theme.text_secondary);
            let arm = inner * 0.55;
            painter.line_segment([center - vec2(arm, 0.0), center + vec2(arm, 0.0)], stroke);
            painter.line_segment([center - vec2(0.0, arm), center + vec2(0.0, arm)], stroke);
        }
    }
    response.on_hover_text(Type::Body.rich("Custom colour"))
}

/// The settings a workspace overrides, in two groups; Inherit (`None`)
/// names the value it follows.
fn settings_groups(ui: &mut egui::Ui, theme: &Theme, choices: &Choices, settings: &mut WorkspaceSettings) {
    let inherit = |value: &str| format!("Inherit ({value})");
    form::group(ui, theme, "Appearance", |group| {
        let label = if choices.auto_theme { "Dark theme" } else { "Theme" };
        let theme_inherit = inherit(&choices.theme);
        group.row(label, "", |ui| {
            name_select(ui, "theme", &mut settings.theme_name, &theme_inherit, &choices.themes);
        });
        if choices.auto_theme {
            let light_inherit = inherit(&choices.light_theme);
            group.row("Light theme", "", |ui| {
                name_select(ui, "light", &mut settings.light_theme_name, &light_inherit, &choices.themes);
            });
        }
        let font_inherit = inherit(&choices.font);
        group.row("Font", "", |ui| {
            name_select(ui, "font", &mut settings.font_name, &font_inherit, &choices.fonts);
        });
        let mut sizes: Vec<(Option<f64>, String)> = vec![(None, inherit(&format!("{} pt", choices.font_size)))];
        sizes.extend((8..=36).map(|pt| (Some(f64::from(pt)), format!("{pt} pt"))));
        if let Some(own) = settings.font_size.filter(|s| s.fract() != 0.0 || !(8.0..=36.0).contains(s)) {
            sizes.push((Some(own), format!("{own} pt")));
        }
        group.row("Font size", "", |ui| {
            let width = ui.available_width();
            ui.add(Select::new("boo.edit_popover.size", &mut settings.font_size).options(sizes).width(width));
        });
    });
    form::group(ui, theme, "Behaviour", |group| {
        let profile_inherit = inherit(choices.profile.as_deref().unwrap_or("None"));
        group.row("Profile", "", |ui| {
            name_select(ui, "profile", &mut settings.default_profile, &profile_inherit, &choices.profiles);
        });
        let place = |mode: NewTabCwdMode| match mode {
            NewTabCwdMode::WorkspaceFolder => "Workspace folder",
            NewTabCwdMode::SamePath => "Current tab's folder",
        };
        let places = [
            (None, inherit(place(choices.new_tab))),
            (Some(NewTabCwdMode::WorkspaceFolder.raw()), place(NewTabCwdMode::WorkspaceFolder).to_string()),
            (Some(NewTabCwdMode::SamePath.raw()), place(NewTabCwdMode::SamePath).to_string()),
        ];
        group.row("New tabs in", "", |ui| {
            let width = ui.available_width();
            ui.add(
                Select::new("boo.edit_popover.new_tab", &mut settings.new_tab_cwd_mode).options(places).width(width),
            );
        });
        let side = |left: bool| if left { "Left" } else { "Right" };
        let sidebar = [
            (None, inherit(side(choices.sidebar == SidebarPosition::Left))),
            (Some(SidebarPosition::Left.raw()), "Left".to_string()),
            (Some(SidebarPosition::Right.raw()), "Right".to_string()),
        ];
        group.row("Sidebar", "", |ui| {
            let width = ui.available_width();
            ui.add(
                Select::new("boo.edit_popover.sidebar", &mut settings.sidebar_position).options(sidebar).width(width),
            );
        });
        let mode_name = |m: TabOverflowMode| match m {
            TabOverflowMode::Scroll => "Scroll",
            TabOverflowMode::Wrap => "Wrap",
            TabOverflowMode::Vertical => "Vertical",
        };
        let modes = [TabOverflowMode::Scroll, TabOverflowMode::Wrap, TabOverflowMode::Vertical];
        let mut tabs = vec![(None, inherit(mode_name(choices.overflow)))];
        tabs.extend(modes.map(|m| (Some(m.raw()), mode_name(m).to_string())));
        group.row("Tabs", "", |ui| {
            let width = ui.available_width();
            ui.add(Select::new("boo.edit_popover.tabs", &mut settings.tab_overflow_mode).options(tabs).width(width));
        });
        let mode = settings.tab_overflow_mode.and_then(TabOverflowMode::from_raw).unwrap_or(choices.overflow);
        if mode == TabOverflowMode::Vertical {
            let sides = [
                (None, inherit(side(choices.tab_side == VerticalTabSide::Left))),
                (Some(VerticalTabSide::Left.raw()), "Left".to_string()),
                (Some(VerticalTabSide::Right.raw()), "Right".to_string()),
            ];
            group.row("Tab side", "", |ui| {
                let width = ui.available_width();
                ui.add(
                    Select::new("boo.edit_popover.side", &mut settings.vertical_tab_side).options(sides).width(width),
                );
            });
        }
    });
}

/// A select over `options` with Inherit (`None`) first, as wide as its
/// slot; a value the list lacks (a deleted profile, an uninstalled font)
/// stays listed.
fn name_select(ui: &mut egui::Ui, id: &str, value: &mut Option<String>, inherit: &str, options: &[String]) {
    let mut all: Vec<(Option<String>, String)> = vec![(None, inherit.to_string())];
    all.extend(options.iter().map(|o| (Some(o.clone()), o.clone())));
    if let Some(own) = value.as_ref().filter(|own| !options.contains(own)) {
        all.push((Some(own.clone()), own.clone()));
    }
    let width = ui.available_width();
    ui.add(Select::new(("boo.edit_popover", id), value).options(all).width(width));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> EditTarget {
        EditTarget::Workspace {
            id: Id::new(),
            name: "api".into(),
            tint: Tint::Preset(WorkspaceColor::Blue),
            folder: "~/api".into(),
            settings: Box::default(),
        }
    }

    fn draft(target: &EditTarget, edit: impl FnOnce(&mut Draft)) -> Draft {
        let mut draft = Draft::of(target);
        edit(&mut draft);
        draft
    }

    #[test]
    fn saving_unchanged_values_does_nothing() {
        let target = workspace();
        assert!(commit(&target, &Draft::of(&target)).is_empty());
        assert!(commit(&target, &draft(&target, |d| d.name = "  ".into())).is_empty());
    }

    #[test]
    fn saving_sends_only_what_changed() {
        let target = workspace();
        let out = commit(&target, &draft(&target, |d| d.name = " web ".into()));
        assert!(matches!(out.as_slice(), [ChromeAction::Rename(_, name)] if name == "web"));
        let out = commit(&target, &draft(&target, |d| d.tint = Some(Tint::Preset(WorkspaceColor::Red))));
        assert!(matches!(
            out.as_slice(),
            [ChromeAction::Workspace(WorkspaceOp::SetColor { color: WorkspaceColor::Red, .. })]
        ));
        let group =
            EditTarget::TabGroup { pane: Id::new(), group: Id::new(), name: "g".into(), color: WorkspaceColor::Green };
        let edit = draft(&group, |d| {
            d.name = "h".into();
            d.tint = Some(Tint::Preset(WorkspaceColor::Pink));
        });
        assert_eq!(commit(&group, &edit).len(), 2);
    }

    #[test]
    fn a_custom_colour_is_saved_as_one() {
        let target = workspace();
        let out = commit(&target, &draft(&target, |d| d.tint = Some(Tint::Custom([0x33, 0x66, 0x99]))));
        let [ChromeAction::Workspace(WorkspaceOp::SetCustomColor { color, .. })] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(color.hex_string(), "#336699");
        let group =
            EditTarget::WorkspaceGroup { id: "g".into(), name: "g".into(), tint: Tint::Preset(WorkspaceColor::None) };
        let out = commit(&group, &draft(&group, |d| d.tint = Some(Tint::Custom([1, 2, 3]))));
        assert!(matches!(out.as_slice(), [ChromeAction::Workspace(WorkspaceOp::SetGroupCustomColor { .. })]));
    }

    #[test]
    fn a_new_folder_is_saved_trimmed_and_an_empty_one_keeps_the_old() {
        let target = workspace();
        let out = commit(&target, &draft(&target, |d| d.folder = Some(" ~/web ".into())));
        let [ChromeAction::Workspace(WorkspaceOp::SetFolder { folder, .. })] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(folder, "~/web");
        assert!(commit(&target, &draft(&target, |d| d.folder = Some(" ".into()))).is_empty());
        assert!(commit(&target, &draft(&target, |d| d.folder = Some("~/api ".into()))).is_empty());
    }

    #[test]
    fn changed_settings_are_saved_whole() {
        let target = workspace();
        let edit = draft(&target, |d| d.settings.as_mut().unwrap().theme_name = Some("Boo Light".into()));
        let out = commit(&target, &edit);
        let [ChromeAction::Workspace(WorkspaceOp::SetSettings { settings, .. })] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(settings.theme_name.as_deref(), Some("Boo Light"));
    }

    #[test]
    fn a_tint_matches_its_preset() {
        let blue = WorkspaceColor::Blue.rgb().map(|(r, g, b)| [r, g, b]);
        assert_eq!(Tint::of(blue), Tint::Preset(WorkspaceColor::Blue));
        assert_eq!(Tint::of(None), Tint::Preset(WorkspaceColor::None));
        assert_eq!(Tint::of(Some([1, 2, 3])), Tint::Custom([1, 2, 3]));
        for color in WorkspaceColor::PALETTE {
            let (r, g, b) = color.rgb().unwrap();
            assert_eq!(Tint::of(Some([r, g, b])), Tint::Preset(color));
        }
        assert_eq!(parse_hex("#010203"), Some([1, 2, 3]));
        assert_eq!(hex_of([1, 2, 3]), "#010203");
    }

    #[test]
    fn a_new_group_keeps_its_suggested_name_when_left_empty() {
        let target = EditTarget::NewWorkspaceGroup { workspace: Id::new(), name: "Group 2".into() };
        let out = commit(&target, &draft(&target, |d| d.name = String::new()));
        assert!(matches!(
            out.as_slice(),
            [ChromeAction::Workspace(WorkspaceOp::NewGroup { name, .. })] if name == "Group 2"
        ));
    }
}
