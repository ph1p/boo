use super::*;

#[test]
fn the_scales_match_the_style_guide() {
    let sizes: Vec<_> = Type::ALL.iter().map(|t| (t.name(), t.size(), t.weight())).collect();
    assert_eq!(
        sizes,
        [
            ("caption", 11.0, Weight::Regular),
            ("caption-strong", 11.0, Weight::Semibold),
            ("section", 11.0, Weight::Semibold),
            ("body", 13.0, Weight::Regular),
            ("body-strong", 13.0, Weight::Semibold),
            ("control", 13.0, Weight::Regular),
            ("control-strong", 13.0, Weight::Semibold),
            ("headline", 15.0, Weight::Semibold),
            ("title", 17.0, Weight::Semibold),
            ("display", 26.0, Weight::Bold),
            ("mono-caption", 11.0, Weight::Regular),
            ("mono-body", 13.0, Weight::Regular),
        ]
    );
    assert_eq!(Space::SCALE.map(|(_, v)| v), [2.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0]);
    assert_eq!((Space::GAP, Space::BAR_GAP, Space::HEADER_BOTTOM_GAP, Space::CONTENT_INSET), (8.0, 4.0, 2.0, 8.0));
    assert_eq!(
        (Size::ROW, Size::CONTROL_SM, Size::CONTROL, Size::CONTROL_LG, Size::ICON_BUTTON, Size::CLOSE),
        (28.0, 24.0, 28.0, 32.0, 28.0, 18.0)
    );
    assert_eq!((Size::TAB, Size::TOOLBAR, Size::TREE_ROW), (32.0, 40.0, 26.0));
    assert_eq!((IconSize::INLINE, IconSize::STANDARD, IconSize::LARGE, IconSize::HERO), (14.0, 16.0, 18.0, 28.0));
    assert_eq!((Radius::SM, Radius::CONTROL, Radius::INNER, Radius::ISLAND), (4.0, 7.0, 8.0, 10.0));
    assert_eq!(Type::Section.rich("Agents").text(), "Agents");
    assert_eq!(Type::MonoBody.font().family, FontFamily::Monospace);
    assert_eq!(Type::BodyStrong.font().family, FontFamily::Name("ui-semibold".into()));
}

#[test]
fn symbol_names_map_to_lucide_icons() {
    assert_eq!(Icon::from_symbol("server.rack"), Icon::Server);
    assert_eq!(Icon::from_symbol("gauge.with.dots.needle.33percent"), Icon::Gauge);
    assert_eq!(Icon::from_symbol("globe.badge.chevron.backward"), Icon::Globe);
    assert_eq!(Icon::from_symbol("folder.fill"), Icon::Folder);
    assert_eq!(Icon::from_symbol("folder-open"), Icon::FolderOpen);
    assert_eq!(Icon::from_symbol("unknown.symbol"), Icon::FALLBACK);
    assert_eq!(Icon::from_symbol(""), Icon::FALLBACK);
    assert_eq!(Icon::from_symbol("\u{1F4E6}"), Icon::FALLBACK);
    // Every name the manifests, models and saved state use.
    for name in [
        "cpu",
        "server.rack",
        "helm",
        "note.text",
        "key",
        "globe",
        "curlybraces.square",
        "play.square.stack",
        "folder",
        "star",
        "bookmark",
        "shippingbox",
        "cube",
        "desktopcomputer",
        "wrench.and.screwdriver",
        "iphone",
        "puzzlepiece",
        "ladybug",
        "arrow.triangle.branch",
        "arrow.down.circle",
        "hand.wave",
        "terminal",
    ] {
        assert_ne!(Icon::from_symbol(name), Icon::FALLBACK, "{name}");
    }
    let mut seen = std::collections::HashSet::new();
    for (name, _) in icon::SYMBOLS {
        assert!(seen.insert(*name), "{name} listed twice");
    }
}

#[test]
fn every_icon_has_a_glyph_in_the_font() {
    let ctx = context();
    let mut output = ctx.run_ui(Default::default(), |_| {});
    output.textures_delta.clear();
    ctx.fonts_mut(|fonts| {
        for icon in Icon::ALL {
            assert!(fonts.has_glyph(&Icon::font(14.0), icon.char()), "{icon:?}");
        }
        for t in Type::ALL.into_iter().filter(|t| !t.is_mono()) {
            assert!(fonts.has_glyph(&t.font(), 'a'), "{t:?}");
        }
    });
}

/// Font sizes come from [`Type`] and [`IconSize`]: no other file may build
/// a font, or size text, from a literal number.
#[test]
fn no_literal_font_sizes_outside_the_style_module() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let mut files = Vec::new();
    collect(&crates, &mut files);
    assert!(files.len() > 50, "the source tree was found");
    let patterns = ["FontId::proportional(", "FontId::monospace(", "FontId::new(", ".size("];
    let mut offenders = Vec::new();
    for file in files {
        let path = file.to_string_lossy().replace('\\', "/");
        if path.contains("/boo-plugin/src/style") {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(&file) else { continue };
        for (index, line) in source.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for pattern in patterns {
                let mut rest = line;
                while let Some(at) = rest.find(pattern) {
                    rest = &rest[at + pattern.len()..];
                    if rest.trim_start().starts_with(|c: char| c.is_ascii_digit()) {
                        offenders.push(format!("{path}:{}: {}", index + 1, line.trim()));
                    }
                }
            }
        }
    }
    assert!(offenders.is_empty(), "literal font sizes; use style::Type or IconSize:\n{}", offenders.join("\n"));
}

fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target") {
                collect(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn interface_sizes_scale_the_chrome() {
    assert_eq!(InterfaceSize::ALL.iter().map(|&size| Scale::of(size)).collect::<Vec<_>>(), [0.9375, 1.0, 1.125]);
    assert_eq!(Scale::of(InterfaceSize::Medium), 1.0, "medium is the guide's numbers");
    // Small and Large stay readable and apart from Medium.
    let body = |size| Type::Body.size() * Scale::of(size);
    assert!(body(InterfaceSize::Small) >= 11.5 && body(InterfaceSize::Large) <= 15.0);
    assert!(body(InterfaceSize::Small) < body(InterfaceSize::Medium));
    assert!(body(InterfaceSize::Medium) < body(InterfaceSize::Large));
    for size in InterfaceSize::ALL {
        let scale = Scale::of(*size);
        assert!((Scale::unscaled_by(13.0, scale) * scale - 13.0).abs() < 1e-4, "{size:?}");
    }
}

/// One pass of `ctx` on a 2x display; returns what `inside` measured.
fn pass<T: Default>(ctx: &egui::Context, inside: impl Fn(&egui::Context) -> T) -> T {
    let mut input = egui::RawInput::default();
    input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(2.0);
    let mut out = T::default();
    ctx.run_ui(input, |ui| out = inside(ui.ctx())).textures_delta.clear();
    out
}

#[test]
fn the_interface_size_zooms_the_chrome_but_not_the_terminal_font() {
    let ctx = context();
    // Physical pixels of a 13 pt terminal font's row, and the body text's.
    let measure = |ctx: &egui::Context| {
        let ppp = ctx.pixels_per_point();
        let terminal = FontId::monospace(Scale::unscaled(ctx, 13.0));
        let row = ctx.fonts_mut(|f| f.row_height(&terminal)) * ppp;
        let glyph = ctx.fonts_mut(|f| f.glyph_width(&terminal, 'M')) * ppp;
        (Scale::current(ctx), terminal.size * ppp, row, glyph, Type::Body.size() * ppp)
    };
    let mut seen = Vec::new();
    for size in [InterfaceSize::Medium, InterfaceSize::Large, InterfaceSize::Small, InterfaceSize::Medium] {
        Scale::apply(&ctx, size);
        pass(&ctx, |_| ());
        seen.push((size, pass(&ctx, measure)));
    }
    let (_, medium) = seen[0];
    for (size, (scale, terminal_px, row, glyph, body_px)) in seen {
        assert_eq!(scale, Scale::of(size), "{size:?} is applied");
        assert!((terminal_px - 26.0).abs() < 1e-3, "{size:?}: the terminal font stays 13 pt ({terminal_px} px)");
        // Cells snap to whole pixels; the font's own metrics may wobble below one.
        assert!((row - medium.2).abs() < 0.25, "{size:?}: the terminal row stays {} px, not {row}", medium.2);
        assert!((glyph - medium.3).abs() < 0.25, "{size:?}: the terminal cell stays {} px, not {glyph}", medium.3);
        assert!((body_px - 26.0 * scale).abs() < 1e-3, "{size:?}: the chrome scales");
        // The style names keep their base values: the zoom does the scaling.
        assert_eq!(Type::Body.font().size, 13.0);
    }
}

#[test]
fn button_sizes_follow_the_control_heights() {
    assert_eq!(
        [ButtonSize::Sm, ButtonSize::Md, ButtonSize::Lg].map(ButtonSize::height),
        [Size::CONTROL_SM, Size::CONTROL, Size::CONTROL_LG]
    );
    assert_eq!(ButtonSize::default(), ButtonSize::Md);
    assert_eq!(ButtonSize::Lg.leading_icon(), IconSize::STANDARD);
    assert_eq!(ButtonSize::Sm.leading_icon(), IconSize::INLINE);
    assert_eq!(ButtonSize::Md.glyph(), IconSize::STANDARD);

    // Icon buttons are squares of the control height, or the given side.
    assert_eq!(Button::icon_only(Icon::Plus).desired_size(0.0, 0.0), egui::Vec2::splat(Size::ICON_BUTTON));
    let sized = Button::icon_only(Icon::Plus).square(Size::CONTROL_SM, IconSize::INLINE);
    assert_eq!(sized.desired_size(0.0, 0.0), egui::Vec2::splat(Size::CONTROL_SM));
    assert_eq!(sized.icon_size(), IconSize::INLINE);

    // Padding, icon, gap, label, gap, hint.
    let b = Button::primary("Commit").icon(Icon::Check).size(ButtonSize::Lg).shortcut("x");
    let width = b.desired_size(50.0, 20.0).x;
    assert_eq!(width, 2.0 * Space::XL + IconSize::STANDARD + Space::SM + 50.0 + Space::MD + 20.0);
    assert_eq!(b.desired_size(50.0, 20.0).y, Size::CONTROL_LG);
    assert_eq!(Button::plain("A").min_width(100.0).desired_size(10.0, 0.0).x, 100.0);
    assert_eq!(b.font(), Type::ControlStrong.font());
    assert_eq!(Button::secondary("A").font(), Type::Control.font());
    assert_eq!(segment_width(ButtonSize::Sm, 30.0), 30.0 + 2.0 * Space::MD);
}

#[test]
fn button_colors_resolve_per_state() {
    for theme in [crate::Theme::default(), light_theme()] {
        let rest = ButtonState::REST;
        let hover = ButtonState { hover: 1.0, ..rest };
        let press = ButtonState { hover: 1.0, press: 1.0, ..rest };
        let disabled = ButtonState { enabled: false, hover: 1.0, ..rest };

        let primary = ButtonColors::resolve(ButtonVariant::Primary, &theme, rest);
        assert_eq!(primary.fill, theme.accent);
        assert_eq!(primary.text, on_color(theme.accent, &theme));
        let pressed = ButtonColors::resolve(ButtonVariant::Primary, &theme, press).fill;
        assert!(pressed.r() <= theme.accent.r() && pressed.g() < theme.accent.g(), "press darkens");

        let secondary = ButtonColors::resolve(ButtonVariant::Secondary, &theme, rest);
        assert_eq!((secondary.fill, secondary.text), (theme.control_fill, theme.text));
        assert_eq!(secondary.hint, theme.text_secondary);

        let plain = ButtonColors::resolve(ButtonVariant::Plain, &theme, rest);
        assert_eq!(plain.fill, Color32::TRANSPARENT);
        assert_eq!(ButtonColors::resolve(ButtonVariant::Plain, &theme, hover).fill, theme.hover_fill);

        let icon = ButtonColors::resolve(ButtonVariant::Icon, &theme, rest);
        assert_eq!((icon.fill, icon.icon), (Color32::TRANSPARENT, theme.muted));
        assert_eq!(ButtonColors::resolve(ButtonVariant::Icon, &theme, hover).icon, theme.text);

        let destructive = ButtonColors::resolve(ButtonVariant::Destructive, &theme, rest);
        assert_eq!((destructive.fill, destructive.text), (Color32::TRANSPARENT, theme.error));
        let confirming = ButtonState { confirming: true, ..rest };
        assert_eq!(ButtonColors::resolve(ButtonVariant::Destructive, &theme, confirming).fill, theme.error);

        // Disabled is the same for every variant: tertiary text, no hover.
        for variant in [
            ButtonVariant::Primary,
            ButtonVariant::Secondary,
            ButtonVariant::Plain,
            ButtonVariant::Icon,
            ButtonVariant::Destructive,
        ] {
            let c = ButtonColors::resolve(variant, &theme, disabled);
            assert_eq!((c.text, c.icon), (theme.text_tertiary, theme.text_tertiary), "{variant:?}");
            let resting = ButtonColors::resolve(variant, &theme, ButtonState { hover: 0.0, ..disabled });
            assert_eq!(c, resting, "{variant:?}: no hover while disabled");
        }
        let (off, _) = Switch::colors(&theme, 0.0, false, true);
        let (on, _) = Switch::colors(&theme, 1.0, false, true);
        assert_eq!((off, on), (theme.control_fill, theme.accent));
    }
}

#[test]
fn text_on_a_fill_contrasts() {
    let theme = crate::Theme::default();
    // A dark accent takes the light text, a light one the dark text.
    assert_eq!(on_color(Color32::from_rgb(0x20, 0x50, 0xc0), &theme), theme.foreground);
    assert_eq!(on_color(Color32::from_rgb(0xf0, 0xe0, 0x80), &theme), theme.background);
    let light = light_theme();
    assert_eq!(on_color(Color32::from_rgb(0x20, 0x50, 0xc0), &light), light.background);
}

#[test]
fn the_installed_theme_reaches_widgets() {
    let ctx = egui::Context::default();
    assert_eq!(*crate::Theme::of(&ctx), crate::Theme::default());
    let light = light_theme();
    light.install(&ctx);
    assert_eq!(*crate::Theme::of(&ctx), light);
}

fn light_theme() -> crate::Theme {
    crate::Theme {
        dark: false,
        background: Color32::from_gray(250),
        foreground: Color32::from_gray(30),
        text: Color32::from_gray(30),
        accent: Color32::from_rgb(0x0a, 0x64, 0xd8),
        ..crate::Theme::default()
    }
}
