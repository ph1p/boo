//! Custom theme persistence (Swift's `CustomThemeData`) and importing
//! third-party color schemes (Swift's `ThemeImporter`): iTerm2
//! `.itermcolors` property lists and Ghostty theme files. Only the terminal
//! palette is read; the chrome is generated like for every other theme.

use super::color::{hex, parse_hex, Color, Rgb};
use super::{builtin, ChromeContrast, TerminalTheme};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fmt;
use std::path::Path;

/// The selection a custom theme without a readable `selectionHex` gets.
pub const FALLBACK_SELECTION: Color = Color::new(0.3, 0.5, 0.9, 0.3);

/// A user-created theme as stored in `customThemesV2`: the terminal palette
/// and an optional accent. Everything else is generated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomThemeData {
    pub name: String,
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    /// `#RRGGBB`.
    pub selection_hex: String,
    pub ansi: [Rgb; 16],
    /// `#RRGGBB`, or None for the generated accent.
    pub accent_hex: Option<String>,
}

impl CustomThemeData {
    /// Decodes one `customThemesV2` entry; None when a field is missing or
    /// malformed, as Swift's `Codable` decode fails.
    pub fn from_json(value: &Value) -> Option<Self> {
        let ansi_values = value.get("ansiColors")?.as_array()?;
        let mut ansi = [(0, 0, 0); 16];
        // Swift stores the array as is; a short one would crash the chrome,
        // so missing entries fall back to Boo Dark's.
        let fallback = &builtin::all()[0].ansi;
        for (i, slot) in ansi.iter_mut().enumerate() {
            *slot = match ansi_values.get(i) {
                Some(v) => rgb_from_json(v)?,
                None => fallback[i],
            };
        }
        Some(Self {
            name: value.get("name")?.as_str()?.to_string(),
            foreground: rgb_from_json(value.get("foreground")?)?,
            background: rgb_from_json(value.get("background")?)?,
            cursor: rgb_from_json(value.get("cursor")?)?,
            selection_hex: value.get("selectionHex")?.as_str()?.to_string(),
            ansi,
            accent_hex: value.get("accentHex").and_then(Value::as_str).map(str::to_string),
        })
    }

    /// The `customThemesV2` JSON object, as Swift encodes it.
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("name".into(), json!(self.name));
        map.insert("foreground".into(), rgb_to_json(self.foreground));
        map.insert("background".into(), rgb_to_json(self.background));
        map.insert("cursor".into(), rgb_to_json(self.cursor));
        map.insert("selectionHex".into(), json!(self.selection_hex));
        map.insert("ansiColors".into(), Value::Array(self.ansi.iter().map(|c| rgb_to_json(*c)).collect()));
        if let Some(accent) = &self.accent_hex {
            map.insert("accentHex".into(), json!(accent));
        }
        Value::Object(map)
    }

    pub fn to_theme(&self, is_custom: bool) -> TerminalTheme {
        TerminalTheme {
            name: self.name.clone(),
            foreground: self.foreground,
            background: self.background,
            cursor: self.cursor,
            selection: Color::from_hex(&self.selection_hex).unwrap_or(FALLBACK_SELECTION),
            ansi: self.ansi,
            accent_override: self.accent_hex.as_deref().and_then(Color::from_hex),
            is_custom,
            contrast: ChromeContrast::Balanced,
        }
    }

    pub fn from_theme(theme: &TerminalTheme) -> Self {
        Self {
            name: theme.name.clone(),
            foreground: theme.foreground,
            background: theme.background,
            cursor: theme.cursor,
            selection_hex: theme.selection.hex(),
            ansi: theme.ansi,
            accent_hex: theme.accent_override.map(Color::hex),
        }
    }
}

fn rgb_from_json(value: &Value) -> Option<Rgb> {
    let channel = |key: &str| value.get(key)?.as_u64().and_then(|v| u8::try_from(v).ok());
    Some((channel("r")?, channel("g")?, channel("b")?))
}

fn rgb_to_json((r, g, b): Rgb) -> Value {
    json!({ "r": r, "g": g, "b": b })
}

/// Why a file did not import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportError {
    Unreadable,
    UnrecognizedFormat,
    MissingColors,
    UnknownTheme,
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unreadable => "The file could not be read.",
            Self::UnrecognizedFormat => "The file is not an iTerm2 or Ghostty color scheme.",
            Self::MissingColors => "The file does not define a background and foreground color.",
            Self::UnknownTheme => "No file or Ghostty theme has this name.",
        })
    }
}

impl std::error::Error for ImportError {}

/// Imports an `.itermcolors` file or a Ghostty theme file; the theme is
/// named after the file without its extension.
pub fn import_file(path: &Path) -> Result<CustomThemeData, ImportError> {
    let data = std::fs::read(path).map_err(|_| ImportError::Unreadable)?;
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    import_bytes(&data, &name)
}

/// Imports file contents: a property list as iTerm2, else text as Ghostty.
pub fn import_bytes(data: &[u8], name: &str) -> Result<CustomThemeData, ImportError> {
    let text = std::str::from_utf8(data).map_err(|_| ImportError::UnrecognizedFormat)?;
    if let Some(plist) = plist::parse_dict(text) {
        return parse_iterm(&plist, name);
    }
    parse_ghostty(text, name)
}

/// Imports `what`: an existing file, else the name of a theme in the bundled
/// Ghostty catalog (case-insensitive).
pub fn import_path_or_name(what: &str) -> Result<CustomThemeData, ImportError> {
    let path = Path::new(what);
    if path.is_file() {
        return import_file(path);
    }
    import_named(super::catalog::Catalog::shared(), what)
}

/// Imports the theme of `catalog` that `name` stands for.
pub fn import_named(catalog: &super::catalog::Catalog, name: &str) -> Result<CustomThemeData, ImportError> {
    let canonical = catalog.canonical_name(name).ok_or(ImportError::UnknownTheme)?;
    let text = catalog.file_text(&canonical).ok_or(ImportError::UnknownTheme)?;
    parse_ghostty(&text, &canonical)
}

/// One color dictionary of an iTerm2 scheme: component name to value.
pub type ItermColor = HashMap<String, f64>;

/// Reads an iTerm2 scheme: `Ansi N Color`, `Background Color`, … each a
/// dictionary of `Red/Green/Blue Component` reals.
pub fn parse_iterm(plist: &HashMap<String, ItermColor>, name: &str) -> Result<CustomThemeData, ImportError> {
    let color = |key: &str| -> Option<Rgb> {
        let dict = plist.get(key)?;
        let component =
            |c: &str| dict.get(&format!("{c} Component")).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        Some((component("Red")?, component("Green")?, component("Blue")?))
    };
    if !plist.keys().any(|k| k.starts_with("Ansi ") || k.ends_with(" Color")) {
        return Err(ImportError::UnrecognizedFormat);
    }
    let (Some(bg), Some(fg)) = (color("Background Color"), color("Foreground Color")) else {
        return Err(ImportError::MissingColors);
    };
    let palette: Vec<Option<Rgb>> = (0..16).map(|i| color(&format!("Ansi {i} Color"))).collect();
    Ok(build(name, fg, bg, color("Cursor Color"), color("Selection Color"), &palette))
}

/// Reads a Ghostty theme: `palette = N=#rrggbb`, `background`,
/// `foreground`, `cursor-color`, `selection-background`.
pub fn parse_ghostty(text: &str, name: &str) -> Result<CustomThemeData, ImportError> {
    let mut palette: Vec<Option<Rgb>> = vec![None; 16];
    let (mut bg, mut fg, mut cursor, mut selection) = (None, None, None, None);
    let mut saw_key = false;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "palette" => {
                if let Some((index, color)) = value.split_once('=') {
                    if let Ok(index) = index.trim().parse::<usize>() {
                        if index < 16 {
                            palette[index] = parse_hex(color.trim());
                            saw_key = true;
                        }
                    }
                }
            }
            "background" => {
                bg = parse_hex(value);
                saw_key = true;
            }
            "foreground" => {
                fg = parse_hex(value);
                saw_key = true;
            }
            "cursor-color" => {
                cursor = parse_hex(value);
                saw_key = true;
            }
            "selection-background" => {
                selection = parse_hex(value);
                saw_key = true;
            }
            _ => {}
        }
    }
    if !saw_key {
        return Err(ImportError::UnrecognizedFormat);
    }
    let (Some(bg), Some(fg)) = (bg, fg) else {
        return Err(ImportError::MissingColors);
    };
    Ok(build(name, fg, bg, cursor, selection, &palette))
}

/// Fills gaps from Boo Dark's palette. The chrome is generated.
pub fn build(
    name: &str,
    fg: Rgb,
    bg: Rgb,
    cursor: Option<Rgb>,
    selection: Option<Rgb>,
    palette: &[Option<Rgb>],
) -> CustomThemeData {
    let fallback = &builtin::all()[0].ansi;
    let mut ansi = *fallback;
    for (i, slot) in ansi.iter_mut().enumerate() {
        if let Some(Some(color)) = palette.get(i) {
            *slot = *color;
        }
    }
    CustomThemeData {
        name: name.to_string(),
        foreground: fg,
        background: bg,
        cursor: cursor.unwrap_or(fg),
        selection_hex: hex(selection.unwrap_or_else(|| mix(fg, bg, 0.3))),
        ansi,
        accent_hex: None,
    }
}

/// Linear blend: `t` of `a` over `b`.
pub fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let ch = |x: u8, y: u8| (f64::from(x) * t + f64::from(y) * (1.0 - t)).round() as u8;
    (ch(a.0, b.0), ch(a.1, b.1), ch(a.2, b.2))
}

/// Just enough of the XML property list format for `.itermcolors` files: a
/// top-level `<dict>` whose values are dictionaries of `<real>`/`<integer>`
/// numbers. Other values are skipped.
mod plist {
    use super::ItermColor;
    use std::collections::HashMap;

    /// The top-level dictionary, or None when `text` is not an XML plist.
    pub fn parse_dict(text: &str) -> Option<HashMap<String, ItermColor>> {
        let trimmed = text.trim_start();
        if !(trimmed.starts_with("<?xml") || trimmed.starts_with("<!DOCTYPE plist") || trimmed.starts_with("<plist")) {
            return None;
        }
        let body = &text[text.find("<plist")?..];
        let mut tokens = Tokens { rest: body };
        // Skip to the root <dict>.
        loop {
            match tokens.next()? {
                Token::Open(tag) if tag == "dict" => break,
                Token::Open(tag) if tag == "plist" => continue,
                _ => return None,
            }
        }
        let mut out = HashMap::new();
        loop {
            match tokens.next()? {
                Token::Close(tag) if tag == "dict" => return Some(out),
                Token::Open(tag) if tag == "key" => {
                    let key = tokens.text_until("key")?;
                    match tokens.next()? {
                        Token::Open(tag) if tag == "dict" => {
                            out.insert(key, color_dict(&mut tokens)?);
                        }
                        Token::Empty => {}
                        Token::Open(tag) => tokens.skip(&tag)?,
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
    }

    fn color_dict(tokens: &mut Tokens<'_>) -> Option<ItermColor> {
        let mut dict = HashMap::new();
        loop {
            match tokens.next()? {
                Token::Close(tag) if tag == "dict" => return Some(dict),
                Token::Open(tag) if tag == "key" => {
                    let key = tokens.text_until("key")?;
                    match tokens.next()? {
                        Token::Open(tag) if tag == "real" || tag == "integer" => {
                            let text = tokens.text_until(&tag)?;
                            if let Ok(value) = text.trim().parse::<f64>() {
                                dict.insert(key, value);
                            }
                        }
                        Token::Empty => {}
                        Token::Open(tag) => tokens.skip(&tag)?,
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
    }

    enum Token {
        Open(String),
        Close(String),
        Empty,
    }

    struct Tokens<'a> {
        rest: &'a str,
    }

    impl Tokens<'_> {
        /// The next tag, skipping text, comments and declarations.
        fn next(&mut self) -> Option<Token> {
            loop {
                let start = self.rest.find('<')?;
                self.rest = &self.rest[start..];
                if let Some(after) = self.rest.strip_prefix("<!--") {
                    self.rest = &after[after.find("-->")? + 3..];
                    continue;
                }
                let end = self.rest.find('>')?;
                let tag = &self.rest[1..end];
                self.rest = &self.rest[end + 1..];
                if tag.starts_with('?') || tag.starts_with('!') {
                    continue;
                }
                if let Some(name) = tag.strip_prefix('/') {
                    return Some(Token::Close(name.trim().to_string()));
                }
                let name = tag.split_whitespace().next().unwrap_or("").trim_end_matches('/').to_string();
                return Some(if tag.ends_with('/') { Token::Empty } else { Token::Open(name) });
            }
        }

        /// The text up to `</tag>`, with XML entities decoded.
        fn text_until(&mut self, tag: &str) -> Option<String> {
            let close = format!("</{tag}>");
            let end = self.rest.find(&close)?;
            let text = unescape(&self.rest[..end]);
            self.rest = &self.rest[end + close.len()..];
            Some(text)
        }

        /// Skips an element whose open tag was read, nested ones included.
        fn skip(&mut self, tag: &str) -> Option<()> {
            let mut depth = 1;
            while depth > 0 {
                match self.next()? {
                    Token::Open(t) if t == tag => depth += 1,
                    Token::Close(t) if t == tag => depth -= 1,
                    _ => {}
                }
            }
            Some(())
        }
    }

    fn unescape(text: &str) -> String {
        text.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITERM: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Ansi 1 Color</key>
	<dict>
		<key>Blue Component</key>
		<real>0.0</real>
		<key>Color Space</key>
		<string>sRGB</string>
		<key>Green Component</key>
		<real>0.0</real>
		<key>Red Component</key>
		<real>1</real>
	</dict>
	<key>Background Color</key>
	<dict>
		<key>Blue Component</key>
		<real>0.15294117647058825</real>
		<key>Green Component</key>
		<real>0.12941176470588237</real>
		<key>Red Component</key>
		<real>0.11764705882352941</real>
	</dict>
	<key>Foreground Color</key>
	<dict>
		<key>Blue Component</key>
		<real>1</real>
		<key>Green Component</key>
		<integer>1</integer>
		<key>Red Component</key>
		<real>1</real>
	</dict>
</dict>
</plist>
"#;

    #[test]
    fn imports_iterm() {
        let theme = import_bytes(ITERM.as_bytes(), "Mine").unwrap();
        assert_eq!(theme.name, "Mine");
        assert_eq!(theme.background, (30, 33, 39));
        assert_eq!(theme.foreground, (255, 255, 255));
        assert_eq!(theme.cursor, theme.foreground);
        assert_eq!(theme.ansi[1], (255, 0, 0));
        assert_eq!(theme.ansi[2], builtin::all()[0].ansi[2]);
        assert_eq!(theme.selection_hex, hex(mix((255, 255, 255), (30, 33, 39), 0.3)));
        assert_eq!(theme.accent_hex, None);
    }

    #[test]
    fn iterm_without_colors() {
        let missing = ITERM.replace("Background Color", "Badground");
        assert_eq!(import_bytes(missing.as_bytes(), "x"), Err(ImportError::MissingColors));
        let empty = "<?xml version=\"1.0\"?><plist><dict><key>a</key><string>b</string></dict></plist>";
        assert_eq!(import_bytes(empty.as_bytes(), "x"), Err(ImportError::UnrecognizedFormat));
    }

    #[test]
    fn imports_ghostty() {
        let text = "# comment\npalette = 0=#000000\npalette = 15 = #ffffff\npalette = 16=#123456\nbackground = #1e2127\nforeground = abb2bf\ncursor-color = #5c6370\nselection-background = #3e4451\n";
        let theme = parse_ghostty(text, "One").unwrap();
        assert_eq!(theme.background, (0x1E, 0x21, 0x27));
        assert_eq!(theme.foreground, (0xAB, 0xB2, 0xBF));
        assert_eq!(theme.cursor, (0x5C, 0x63, 0x70));
        assert_eq!(theme.selection_hex, "#3E4451");
        assert_eq!(theme.ansi[0], (0, 0, 0));
        assert_eq!(theme.ansi[15], (255, 255, 255));
        assert_eq!(theme.ansi[1], builtin::all()[0].ansi[1]);
    }

    #[test]
    fn ghostty_errors() {
        assert_eq!(parse_ghostty("font-size = 12\n", "x"), Err(ImportError::UnrecognizedFormat));
        assert_eq!(parse_ghostty("background = #000000\n", "x"), Err(ImportError::MissingColors));
    }

    #[test]
    fn custom_json_round_trip() {
        let data = build("Mine", (1, 2, 3), (4, 5, 6), None, None, &[]);
        let value = data.to_json();
        assert!(value.get("accentHex").is_none());
        assert_eq!(CustomThemeData::from_json(&value), Some(data));
        assert_eq!(CustomThemeData::from_json(&json!({ "name": "x" })), None);
    }

    #[test]
    fn imports_a_catalog_theme_by_name_ignoring_case() {
        use super::super::catalog::{Catalog, Source};
        let dir = std::env::temp_dir().join(format!("boo-import-named-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Zeta Test"), "background = #1e2127\nforeground = #abb2bf\n").unwrap();
        let catalog = Catalog::new(Some(Source::Directory(dir.clone())));
        let theme = import_named(&catalog, "  zeta TEST ").unwrap();
        assert_eq!(theme.name, "Zeta Test");
        assert_eq!(import_named(&catalog, "nope"), Err(ImportError::UnknownTheme));
        assert_eq!(import_named(&catalog, ""), Err(ImportError::UnknownTheme));
        let _ = std::fs::remove_dir_all(dir);
    }
}
