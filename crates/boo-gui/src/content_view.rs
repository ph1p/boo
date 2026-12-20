//! Tabs that are not terminals. Sessions shared with the macOS app can hold
//! editor, browser, preview and viewer tabs; this window edits text files,
//! previews Markdown, and hands the other kinds (web pages, images, PDFs,
//! videos, recordings) to the system's default app.

use std::path::{Path, PathBuf};

use boo_core::content::{ContentState, ContentType};
use boo_plugin::style::{Button, Radius, Space, Type};
use eframe::egui::{self, Color32, FontId, Key, Modifiers, RichText};

/// Files larger than this open read-only in the editor's place: an egui text
/// field re-lays out the whole text on every edit.
const MAX_EDIT_BYTES: u64 = 4 * 1024 * 1024;

/// A text file open in an editor tab.
pub struct EditorView {
    pub path: PathBuf,
    text: String,
    saved: String,
    /// Why the file cannot be edited here (binary, too large, unreadable).
    blocked: Option<String>,
    /// The last save failure.
    error: Option<String>,
}

impl EditorView {
    /// Reads `path`; a missing file starts empty and is created on save.
    pub fn open(path: PathBuf) -> Self {
        let (text, blocked) = match load(&path) {
            Ok(text) => (text, None),
            Err(reason) => (String::new(), Some(reason)),
        };
        Self { path, saved: text.clone(), text, blocked, error: None }
    }

    pub fn dirty(&self) -> bool {
        self.blocked.is_none() && self.text != self.saved
    }

    pub fn name(&self) -> String {
        file_name(&self.path)
    }

    pub fn save(&mut self) -> bool {
        if self.blocked.is_some() {
            return false;
        }
        match std::fs::write(&self.path, &self.text) {
            Ok(()) => {
                self.saved = self.text.clone();
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(format!("Could not save: {error}"));
                false
            }
        }
    }

    /// Draws the editor into `ui`; Ctrl+S (Cmd+S on macOS) saves.
    pub fn show(&mut self, ui: &mut egui::Ui, font: FontId, background: Color32, foreground: Color32) {
        ui.horizontal(|ui| {
            let mark = if self.dirty() { " \u{2022}" } else { "" };
            ui.label(
                Type::Control.rich(format!("{}{mark}", self.path.display())).color(ui.visuals().weak_text_color()),
            );
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        });
        if let Some(reason) = &self.blocked {
            ui.label(reason.as_str());
            open_button(ui, &self.path.to_string_lossy());
            return;
        }
        let response = egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.text)
                        .font(font)
                        .code_editor()
                        .text_color(foreground)
                        .background_color(background)
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY)
                        .min_size(ui.available_size()),
                )
            })
            .inner;
        if response.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.save();
        }
    }
}

fn load(path: &Path) -> Result<String, String> {
    match std::fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(format!("Cannot open this file: {error}")),
        Ok(meta) if meta.len() > MAX_EDIT_BYTES => {
            return Err(format!("This file is too large to edit here ({} MB).", meta.len() / (1024 * 1024)))
        }
        Ok(_) => {}
    }
    let bytes = std::fs::read(path).map_err(|error| format!("Cannot open this file: {error}"))?;
    if bytes.contains(&0) {
        return Err("This is a binary file.".into());
    }
    String::from_utf8(bytes).map_err(|_| "This file is not UTF-8 text.".into())
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.to_string_lossy().into_owned(), |name| name.to_string_lossy().into_owned())
}

/// What a non-terminal tab shows here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    Editor(PathBuf),
    Markdown(PathBuf),
    /// Shown by the system's default app: a URL or a file.
    External {
        kind: &'static str,
        target: String,
    },
    /// Nothing to show (an empty editor, a plugin view).
    Message(String),
}

/// The body for a tab's content; None for terminals.
pub fn body(state: &ContentState) -> Option<Body> {
    let body = match state {
        ContentState::Terminal(_) => return None,
        ContentState::Editor(_) => match state.file_path() {
            Some(path) => Body::Editor(PathBuf::from(path)),
            None => Body::Message("This editor tab has no file.".into()),
        },
        ContentState::MarkdownPreview(_) => match state.file_path() {
            Some(path) => Body::Markdown(PathBuf::from(path)),
            None => Body::Message("This preview has no file.".into()),
        },
        ContentState::Browser(browser) => Body::External { kind: "Web page", target: browser.url.clone() },
        ContentState::PluginView(_) => Body::Message("Plugin views are not available in this window.".into()),
        _ => match state.file_path() {
            Some(path) => Body::External { kind: kind_label(state.content_type()), target: path },
            None => Body::Message("This tab has no file.".into()),
        },
    };
    Some(body)
}

pub fn kind_label(kind: ContentType) -> &'static str {
    match kind {
        ContentType::Terminal => "Terminal",
        ContentType::Browser => "Web page",
        ContentType::Editor => "Text file",
        ContentType::ImageViewer => "Image",
        ContentType::PdfViewer => "PDF",
        ContentType::MarkdownPreview => "Markdown",
        ContentType::PluginView => "Plugin view",
        ContentType::CastPlayer => "Terminal recording",
        ContentType::VideoPlayer => "Video",
    }
}

/// A panel for content this window cannot show, with a button that opens it.
pub fn show_external(ui: &mut egui::Ui, kind: &str, target: &str) {
    ui.add_space(Space::MD);
    ui.label(Type::Title.rich(kind).color(ui.visuals().strong_text_color()));
    ui.label(Type::Control.rich(target).color(ui.visuals().weak_text_color()));
    ui.add_space(Space::SM);
    open_button(ui, target);
}

fn open_button(ui: &mut egui::Ui, target: &str) {
    let label = if is_url(target) { "Open in browser" } else { "Open with default app" };
    if ui.add(Button::secondary(label)).clicked() {
        if let Err(error) = open_externally(target) {
            ui.colored_label(ui.visuals().error_fg_color, format!("Could not open: {error}"));
        }
    }
}

fn is_url(target: &str) -> bool {
    target.contains("://") || target.starts_with("about:")
}

/// Opens a URL or file with the system's default app.
pub fn open_externally(target: &str) -> std::io::Result<()> {
    let mut command = opener(target);
    command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
    command.spawn().map(|_| ())
}

fn opener(target: &str) -> std::process::Command {
    if cfg!(target_os = "macos") {
        let mut command = boo_core::process::command("open");
        command.arg(target);
        command
    } else if cfg!(windows) {
        // `start` is a cmd built-in; the empty string is the window title.
        let mut command = boo_core::process::command("cmd");
        command.args(["/C", "start", ""]).arg(target);
        command
    } else {
        let mut command = boo_core::process::command("xdg-open");
        command.arg(target);
        command
    }
}

/// One rendered Markdown block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading(u8, String),
    Bullet(String),
    Code(String),
    Text(String),
    Rule,
    Gap,
}

/// A light Markdown reading: headings, bullets, fenced code, rules and text.
/// Inline markup stays as typed.
pub fn markdown_blocks(source: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut code: Option<Vec<&str>> = None;
    for line in source.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            match code.take() {
                Some(lines) => blocks.push(Block::Code(lines.join("\n"))),
                None => code = Some(Vec::new()),
            }
            continue;
        }
        if let Some(lines) = code.as_mut() {
            lines.push(line);
            continue;
        }
        let level = trimmed.bytes().take_while(|b| *b == b'#').count();
        let block = if (1..=6).contains(&level) && trimmed[level..].starts_with(' ') {
            Block::Heading(level as u8, trimmed[level..].trim().to_owned())
        } else if let Some(rest) =
            trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")).or_else(|| trimmed.strip_prefix("+ "))
        {
            Block::Bullet(rest.to_owned())
        } else if trimmed.len() >= 3 && (trimmed.chars().all(|c| c == '-') || trimmed.chars().all(|c| c == '*')) {
            Block::Rule
        } else if trimmed.is_empty() {
            if blocks.last() == Some(&Block::Gap) {
                continue;
            }
            Block::Gap
        } else {
            Block::Text(trimmed.to_owned())
        };
        blocks.push(block);
    }
    if let Some(lines) = code {
        blocks.push(Block::Code(lines.join("\n")));
    }
    blocks
}

/// Draws a Markdown file; `cache` keeps it parsed until the path changes.
pub fn show_markdown(ui: &mut egui::Ui, path: &Path, cache: &mut Option<(PathBuf, Vec<Block>)>, mono: FontId) {
    if cache.as_ref().is_none_or(|(cached, _)| cached != path) {
        let source = load(path).unwrap_or_else(|reason| reason);
        *cache = Some((path.to_path_buf(), markdown_blocks(&source)));
    }
    let Some((_, blocks)) = cache.as_ref() else { return };
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.set_max_width(ui.available_width().min(760.0));
        for block in blocks {
            match block {
                Block::Heading(level, text) => {
                    let role = [Type::Display, Type::Title, Type::Title, Type::ControlStrong, Type::ControlStrong]
                        [usize::from(*level - 1).min(4)];
                    ui.add_space(Space::SM);
                    ui.label(role.rich(text).color(ui.visuals().strong_text_color()));
                }
                Block::Bullet(text) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("\u{2022}");
                        ui.label(text);
                    });
                }
                Block::Code(text) => {
                    egui::Frame::NONE
                        .fill(ui.visuals().code.bg_color)
                        .inner_margin(Space::SM)
                        .corner_radius(Radius::SM)
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(text)
                                    .font(mono.clone())
                                    .color(ui.visuals().code.text_color.unwrap_or(ui.visuals().text_color())),
                            );
                        });
                }
                Block::Text(text) => {
                    ui.label(text);
                }
                Block::Rule => {
                    ui.separator();
                }
                Block::Gap => ui.add_space(Space::SM),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_core::content::{BrowserContentState, EditorContentState};

    #[test]
    fn markdown_reads_headings_bullets_code_and_rules() {
        let source = "# Title\n\nSome text.\n\n\n- one\n* two\n```rust\nfn main() {}\n```\n---\n#nospace";
        assert_eq!(
            markdown_blocks(source),
            vec![
                Block::Heading(1, "Title".into()),
                Block::Gap,
                Block::Text("Some text.".into()),
                Block::Gap,
                Block::Bullet("one".into()),
                Block::Bullet("two".into()),
                Block::Code("fn main() {}".into()),
                Block::Rule,
                Block::Text("#nospace".into()),
            ]
        );
        // An unclosed fence keeps its lines.
        assert_eq!(markdown_blocks("```\na\nb"), vec![Block::Code("a\nb".into())]);
    }

    #[test]
    fn content_picks_its_body() {
        assert_eq!(body(&ContentState::default()), None);
        let editor = ContentState::for_file("/src/main.rs", ContentType::Editor).unwrap();
        assert_eq!(body(&editor), Some(Body::Editor(PathBuf::from("/src/main.rs"))));
        let empty = ContentState::Editor(EditorContentState::default());
        assert!(matches!(body(&empty), Some(Body::Message(_))));
        let page =
            ContentState::Browser(BrowserContentState { url: "https://example.com".into(), ..Default::default() });
        assert_eq!(body(&page), Some(Body::External { kind: "Web page", target: "https://example.com".into() }));
        let pdf = ContentState::for_file("/docs/a.pdf", ContentType::PdfViewer).unwrap();
        assert_eq!(body(&pdf), Some(Body::External { kind: "PDF", target: "/docs/a.pdf".into() }));
        let notes = ContentState::for_file("/docs/a.md", ContentType::MarkdownPreview).unwrap();
        assert_eq!(body(&notes), Some(Body::Markdown(PathBuf::from("/docs/a.md"))));
    }

    #[test]
    fn editor_loads_saves_and_refuses_binaries() {
        let dir = std::env::temp_dir().join(format!("boo-editor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("notes.txt");
        std::fs::write(&file, "hello").unwrap();
        let mut editor = EditorView::open(file.clone());
        assert_eq!(editor.name(), "notes.txt");
        assert!(!editor.dirty());
        editor.text.push_str(" world");
        assert!(editor.dirty());
        assert!(editor.save());
        assert!(!editor.dirty());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello world");

        // A missing file starts empty and is created on save.
        let fresh = dir.join("new.txt");
        let mut editor = EditorView::open(fresh.clone());
        editor.text.push('x');
        assert!(editor.save());
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "x");

        let binary = dir.join("blob.bin");
        std::fs::write(&binary, [0u8, 1, 2]).unwrap();
        let mut editor = EditorView::open(binary.clone());
        editor.text.push('x');
        assert!(!editor.dirty());
        assert!(!editor.save());
        assert_eq!(std::fs::read(&binary).unwrap(), vec![0, 1, 2]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn urls_open_in_the_browser_and_files_in_their_app() {
        assert!(is_url("https://example.com"));
        assert!(is_url("about:blank"));
        assert!(!is_url("/docs/a.pdf"));
        let program = opener("x").get_program().to_string_lossy().into_owned();
        let expected = if cfg!(target_os = "macos") {
            "open"
        } else if cfg!(windows) {
            "cmd"
        } else {
            "xdg-open"
        };
        assert_eq!(program, expected);
    }
}
