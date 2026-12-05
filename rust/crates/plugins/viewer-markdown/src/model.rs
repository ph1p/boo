//! Markdown parsed into a flat list of blocks the view can lay out.

use std::path::{Path, PathBuf};

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
}

/// One table cell, or one row of cells.
pub type Cell = Vec<Span>;
pub type Row = Vec<Cell>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: Style,
    pub link: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    Bullet,
    Number(u64),
    Task(bool),
    /// A later paragraph of the same item.
    Continued,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading { level: u8, spans: Vec<Span>, anchor: String },
    Paragraph(Vec<Span>),
    Item { depth: usize, marker: Marker, spans: Vec<Span> },
    Quote(Vec<Span>),
    Code { lang: String, text: String },
    Image { src: String, alt: String },
    Table { header: Row, rows: Vec<Row> },
    Rule,
}

/// Plain text of `spans`.
pub fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

/// GitHub-style heading anchor: lower case, spaces to dashes, punctuation dropped.
pub fn slug(text: &str) -> String {
    text.trim()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c.to_lowercase().next().unwrap_or(c)),
            _ => None,
        })
        .collect()
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    spans: Vec<Span>,
    style: Style,
    link: Option<String>,
    /// Next number per open list; `None` for bullet lists.
    lists: Vec<Option<u64>>,
    /// The marker of the item whose first paragraph is not out yet.
    item: Option<Marker>,
    quote: usize,
    heading: Option<u8>,
    code: Option<(String, String)>,
    image: Option<(String, String)>,
    table: Option<(Row, Vec<Row>)>,
    row: Row,
    anchors: Vec<String>,
}

impl Builder {
    fn text(&mut self, text: &str) {
        if let Some((_, alt)) = self.image.as_mut() {
            alt.push_str(text);
            return;
        }
        if let Some((_, code)) = self.code.as_mut() {
            code.push_str(text);
            return;
        }
        let style = self.style;
        match self.spans.last_mut() {
            Some(last) if last.style == style && last.link == self.link => last.text.push_str(text),
            _ => self.spans.push(Span { text: text.to_string(), style, link: self.link.clone() }),
        }
    }

    /// Ends the current paragraph-like run of text.
    fn flush(&mut self) {
        if self.spans.iter().all(|s| s.text.trim().is_empty()) {
            self.spans.clear();
            return;
        }
        let spans = std::mem::take(&mut self.spans);
        let block = if !self.lists.is_empty() {
            let marker = self.item.take().unwrap_or(Marker::Continued);
            Block::Item { depth: self.lists.len() - 1, marker, spans }
        } else if self.quote > 0 {
            Block::Quote(spans)
        } else {
            Block::Paragraph(spans)
        };
        self.blocks.push(block);
    }

    fn anchor(&mut self, text: &str) -> String {
        let base = slug(text);
        let mut anchor = base.clone();
        let mut n = 0;
        while self.anchors.contains(&anchor) {
            n += 1;
            anchor = format!("{base}-{n}");
        }
        self.anchors.push(anchor.clone());
        anchor
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => {}
            Tag::Heading { level, .. } => {
                self.flush();
                self.heading = Some(heading_level(level));
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote += 1;
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((lang, String::new()));
            }
            Tag::List(start) => {
                self.flush();
                self.lists.push(start);
            }
            Tag::Item => {
                self.flush();
                let marker = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        Marker::Number(*n - 1)
                    }
                    _ => Marker::Bullet,
                };
                self.item = Some(marker);
            }
            Tag::Table(_) => {
                self.flush();
                self.table = Some((Vec::new(), Vec::new()));
            }
            Tag::TableHead | Tag::TableRow => self.row.clear(),
            Tag::TableCell => self.spans.clear(),
            Tag::Emphasis => self.style.italic = true,
            Tag::Strong => self.style.bold = true,
            Tag::Strikethrough => self.style.strike = true,
            Tag::Link { dest_url, .. } => self.link = Some(dest_url.to_string()),
            Tag::Image { dest_url, .. } => self.image = Some((dest_url.to_string(), String::new())),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush(),
            TagEnd::Heading(_) => {
                let spans = std::mem::take(&mut self.spans);
                let level = self.heading.take().unwrap_or(1);
                let anchor = self.anchor(&plain(&spans));
                self.blocks.push(Block::Heading { level, spans, anchor });
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote = self.quote.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                if let Some((lang, mut text)) = self.code.take() {
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    self.blocks.push(Block::Code { lang, text });
                }
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush();
                self.item = None;
            }
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.spans);
                self.row.push(cell);
            }
            TagEnd::TableHead => {
                if let Some((header, _)) = self.table.as_mut() {
                    *header = std::mem::take(&mut self.row);
                }
            }
            TagEnd::TableRow => {
                if let Some((_, rows)) = self.table.as_mut() {
                    rows.push(std::mem::take(&mut self.row));
                }
            }
            TagEnd::Table => {
                if let Some((header, rows)) = self.table.take() {
                    self.blocks.push(Block::Table { header, rows });
                }
            }
            TagEnd::Emphasis => self.style.italic = false,
            TagEnd::Strong => self.style.bold = false,
            TagEnd::Strikethrough => self.style.strike = false,
            TagEnd::Link => self.link = None,
            TagEnd::Image => {
                if let Some((src, alt)) = self.image.take() {
                    // A linked image keeps its text run apart from the picture.
                    self.flush_keeping_item();
                    self.blocks.push(Block::Image { src, alt });
                }
            }
            _ => {}
        }
    }

    /// Like `flush`, but an item's marker survives an empty run so the
    /// text after an image still belongs to the item.
    fn flush_keeping_item(&mut self) {
        if !self.spans.iter().all(|s| s.text.trim().is_empty()) {
            self.flush();
        }
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Parses CommonMark with tables, strikethrough and task lists.
pub fn parse(source: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut b = Builder::default();
    for event in Parser::new_ext(source, options) {
        match event {
            Event::Start(tag) => b.start(tag),
            Event::End(tag) => b.end(tag),
            Event::Text(text) => b.text(&text),
            Event::Code(code) => {
                let saved = b.style;
                b.style.code = true;
                b.text(&code);
                b.style = saved;
            }
            Event::SoftBreak => b.text(" "),
            Event::HardBreak => b.text("\n"),
            Event::Rule => {
                b.flush();
                b.blocks.push(Block::Rule);
            }
            Event::TaskListMarker(done) => {
                if b.item.is_some() {
                    b.item = Some(Marker::Task(done));
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                let tag = html.trim().to_ascii_lowercase();
                if tag.starts_with("<br") {
                    b.text("\n");
                } else if !tag.starts_with("<!--") && !tag.starts_with('<') {
                    b.text(&html);
                }
            }
            _ => {}
        }
    }
    b.flush();
    b.blocks
}

/// Where a link in the document leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// A heading in this document.
    Anchor(String),
    /// A web address or another scheme for the system to open.
    External(String),
    /// A local file, with an optional heading anchor.
    File(PathBuf),
}

fn has_scheme(href: &str) -> bool {
    let Some(colon) = href.find(':') else { return false };
    let scheme = &href[..colon];
    // "C:\x" is a Windows drive, not a scheme.
    scheme.len() > 1 && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
}

/// Resolves `href` from a document in `base` (its folder) to a target.
pub fn resolve_link(href: &str, document: &Path) -> Link {
    let href = href.trim();
    if let Some(anchor) = href.strip_prefix('#') {
        return Link::Anchor(anchor.to_string());
    }
    if has_scheme(href) && !href.starts_with("file:") {
        return Link::External(href.to_string());
    }
    let (path, anchor) = href.split_once('#').unwrap_or((href, ""));
    let path = resolve_path(path, document);
    if path == document && !anchor.is_empty() {
        return Link::Anchor(anchor.to_string());
    }
    Link::File(path)
}

/// A local path for image or link `src`, or `None` for a remote one.
pub fn local_path(src: &str, document: &Path) -> Option<PathBuf> {
    let src = src.trim();
    if has_scheme(src) && !src.starts_with("file:") {
        return None;
    }
    Some(resolve_path(src.split(['?', '#']).next().unwrap_or(src), document))
}

fn resolve_path(path: &str, document: &Path) -> PathBuf {
    let path = path.strip_prefix("file://").unwrap_or(path);
    let path = percent_decode(path);
    let path = Path::new(&path);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    let mut out = document.parent().map(Path::to_path_buf).unwrap_or_default();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(text: &str) -> Span {
        Span { text: text.into(), style: Style::default(), link: None }
    }

    #[test]
    fn headings_paragraphs_and_inline_styles() {
        let blocks = parse("# Hello World\n\nSome **bold** and `code` [link](http://x).\n\n## Hello World\n");
        assert_eq!(
            blocks[0],
            Block::Heading { level: 1, spans: vec![span("Hello World")], anchor: "hello-world".into() }
        );
        let Block::Paragraph(spans) = &blocks[1] else { panic!("{:?}", blocks[1]) };
        assert_eq!(plain(spans), "Some bold and code link.");
        assert!(spans[1].style.bold);
        assert!(spans[3].style.code);
        assert_eq!(spans[5].link.as_deref(), Some("http://x"));
        let Block::Heading { anchor, .. } = &blocks[2] else { panic!() };
        assert_eq!(anchor, "hello-world-1");
    }

    #[test]
    fn lists_nest_and_number() {
        let blocks = parse("- a\n  - b\n- [x] done\n\n3. three\n4. four\n");
        let items: Vec<(usize, Marker, String)> = blocks
            .iter()
            .map(|b| match b {
                Block::Item { depth, marker, spans } => (*depth, *marker, plain(spans)),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            items,
            vec![
                (0, Marker::Bullet, "a".into()),
                (1, Marker::Bullet, "b".into()),
                (0, Marker::Task(true), "done".into()),
                (0, Marker::Number(3), "three".into()),
                (0, Marker::Number(4), "four".into()),
            ]
        );
    }

    #[test]
    fn code_quotes_tables_images_rules() {
        let src =
            "```rust\nfn x() {}\n```\n\n> quoted\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n![alt text](img/a.png)\n\n---\n";
        let blocks = parse(src);
        assert_eq!(blocks[0], Block::Code { lang: "rust".into(), text: "fn x() {}".into() });
        assert_eq!(blocks[1], Block::Quote(vec![span("quoted")]));
        let Block::Table { header, rows } = &blocks[2] else { panic!("{:?}", blocks[2]) };
        assert_eq!(header.len(), 2);
        assert_eq!(plain(&rows[0][1]), "2");
        assert_eq!(blocks[3], Block::Image { src: "img/a.png".into(), alt: "alt text".into() });
        assert_eq!(blocks[4], Block::Rule);
        assert_eq!(blocks.len(), 5);
    }

    #[test]
    #[cfg_attr(windows, ignore = "unix paths")]
    fn links_resolve_against_the_document() {
        let doc = Path::new("/docs/guide/readme.md");
        assert_eq!(resolve_link("#setup", doc), Link::Anchor("setup".into()));
        assert_eq!(resolve_link("https://a.b", doc), Link::External("https://a.b".into()));
        assert_eq!(resolve_link("mailto:x@y", doc), Link::External("mailto:x@y".into()));
        assert_eq!(resolve_link("../api.md#x", doc), Link::File("/docs/api.md".into()));
        assert_eq!(resolve_link("./My%20File.md", doc), Link::File("/docs/guide/My File.md".into()));
        assert_eq!(resolve_link("readme.md#top", doc), Link::Anchor("top".into()));
        assert_eq!(local_path("img/a.png?raw=1", doc), Some("/docs/guide/img/a.png".into()));
        assert_eq!(local_path("https://x/a.png", doc), None);
        assert_eq!(slug("Hello, World! v2"), "hello-world-v2");
    }
}
