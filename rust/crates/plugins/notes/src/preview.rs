//! A small markdown reader for the note preview: headings, lists, task
//! items, quotes, rules, fenced code and paragraphs. Inline markup is shown
//! as typed, except `**`/`__` and backticks, which are dropped.

use boo_plugin::egui::{self, RichText, Ui};
use boo_plugin::style::{Icon, Radius, Space, Type};
use boo_plugin::Theme;

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(usize, String),
    /// Indent level, text.
    Bullet(usize, String),
    /// Indent level, marker (`3.`), text.
    Numbered(usize, String, String),
    /// Indent level, checked, text.
    Task(usize, bool, String),
    Quote(String),
    Code(String),
    Rule,
    Paragraph(String),
}

pub fn parse(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut lines = text.lines().peekable();
    let mut paragraph: Vec<String> = Vec::new();
    let flush = |paragraph: &mut Vec<String>, blocks: &mut Vec<Block>| {
        if !paragraph.is_empty() {
            blocks.push(Block::Paragraph(paragraph.join(" ")));
            paragraph.clear();
        }
    };
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let indent = (line.len() - trimmed.len()) / 2;
        if let Some(fence) = fence_of(trimmed) {
            flush(&mut paragraph, &mut blocks);
            let mut code = Vec::new();
            for inner in lines.by_ref() {
                if inner.trim_start().starts_with(&fence) && inner.trim().chars().all(|c| c == '`') {
                    break;
                }
                code.push(inner);
            }
            blocks.push(Block::Code(code.join("\n")));
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut paragraph, &mut blocks);
            continue;
        }
        let block = if let Some(heading) = heading(trimmed) {
            Some(heading)
        } else if is_rule(trimmed) {
            Some(Block::Rule)
        } else if let Some(rest) = trimmed.strip_prefix("> ").or_else(|| trimmed.strip_prefix('>')) {
            Some(Block::Quote(rest.to_string()))
        } else if let Some(rest) = ["- ", "* ", "+ "].iter().find_map(|m| trimmed.strip_prefix(m)) {
            Some(task(indent, rest).unwrap_or_else(|| Block::Bullet(indent, rest.to_string())))
        } else {
            numbered(indent, trimmed)
        };
        match block {
            Some(block) => {
                flush(&mut paragraph, &mut blocks);
                blocks.push(block);
            }
            None => paragraph.push(trimmed.trim_end().to_string()),
        }
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

fn fence_of(line: &str) -> Option<String> {
    let run = line.chars().take_while(|&c| c == '`').count();
    (run >= 3).then(|| "`".repeat(run))
}

fn heading(line: &str) -> Option<Block> {
    let level = line.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &line[level..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    Some(Block::Heading(level, rest.trim().trim_end_matches('#').trim_end().to_string()))
}

fn is_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3 && ['-', '*', '_'].iter().any(|&m| compact.chars().all(|c| c == m))
}

fn task(indent: usize, rest: &str) -> Option<Block> {
    let (checked, text) = if let Some(text) = rest.strip_prefix("[ ] ") {
        (false, text)
    } else {
        (true, rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] "))?)
    };
    Some(Block::Task(indent, checked, text.to_string()))
}

fn numbered(indent: usize, line: &str) -> Option<Block> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let rest = &line[digits..];
    let text = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))?;
    Some(Block::Numbered(indent, format!("{}.", &line[..digits]), text.to_string()))
}

/// `text` without `**`, `__` and backticks.
fn plain(text: &str) -> String {
    text.replace("**", "").replace("__", "").replace('`', "")
}

pub fn show(ui: &mut Ui, theme: &Theme, blocks: &[Block]) {
    let body = |text: &str| Type::Body.rich(plain(text)).color(theme.foreground);
    let item = |ui: &mut Ui, indent: usize, marker: RichText, text: RichText| {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(Space::XS + indent as f32 * Space::XL);
            ui.label(marker);
            ui.label(text);
        });
    };
    for block in blocks {
        match block {
            Block::Heading(level, text) => {
                ui.add_space(Space::SM);
                let role = match level {
                    1 => Type::Display,
                    2 | 3 => Type::Title,
                    _ => Type::ControlStrong,
                };
                ui.label(role.rich(plain(text)).color(theme.foreground));
            }
            Block::Bullet(indent, text) => {
                item(ui, *indent, RichText::new("•").color(theme.text_secondary), body(text))
            }
            Block::Numbered(indent, marker, text) => {
                item(ui, *indent, RichText::new(marker).color(theme.text_secondary), body(text));
            }
            Block::Task(indent, checked, text) => {
                let marker = RichText::new(if *checked { Icon::SquareCheck } else { Icon::Square }.to_string())
                    .color(theme.accent);
                let text = if *checked { body(text).strikethrough().color(theme.text_secondary) } else { body(text) };
                item(ui, *indent, marker, text);
            }
            Block::Quote(text) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("▍").color(theme.muted));
                    ui.label(body(text).italics().color(theme.text_secondary));
                });
            }
            Block::Code(code) => {
                egui::Frame::new().fill(theme.highlight).corner_radius(Radius::SM).inner_margin(Space::SM).show(
                    ui,
                    |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(Type::MonoBody.rich(code.as_str()).color(theme.foreground));
                    },
                );
            }
            Block::Rule => {
                ui.separator();
            }
            Block::Paragraph(text) => {
                ui.add_space(Space::XXS);
                ui.label(body(text));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_blocks() {
        let text =
            "# Title #\nsome\ntext\n\n- a\n  - [x] done\n* [ ] todo\n2. two\n> quoted\n---\n```sh\nls\n\n```\nafter";
        assert_eq!(
            parse(text),
            vec![
                Block::Heading(1, "Title".into()),
                Block::Paragraph("some text".into()),
                Block::Bullet(0, "a".into()),
                Block::Task(1, true, "done".into()),
                Block::Task(0, false, "todo".into()),
                Block::Numbered(0, "2.".into(), "two".into()),
                Block::Quote("quoted".into()),
                Block::Rule,
                Block::Code("ls\n".into()),
                Block::Paragraph("after".into()),
            ]
        );
    }

    #[test]
    fn not_headings_or_lists() {
        assert_eq!(parse("#tag\n2024 was\n-x"), vec![Block::Paragraph("#tag 2024 was -x".into())]);
    }

    #[test]
    fn unclosed_fence_runs_to_end() {
        assert_eq!(parse("````\na\n```\nb"), vec![Block::Code("a\n```\nb".into())]);
    }

    #[test]
    fn plain_drops_markup() {
        assert_eq!(plain("**bold** and `code`"), "bold and code");
    }
}
