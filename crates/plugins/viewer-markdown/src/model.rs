//! Markdown parsed into a flat list of blocks the view can lay out.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use boo_plugin_viewer_editor::{highlight, language_named, Span as Syntax};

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
    Heading {
        level: u8,
        spans: Vec<Span>,
        anchor: String,
    },
    Paragraph(Vec<Span>),
    Item {
        depth: usize,
        marker: Marker,
        spans: Vec<Span>,
    },
    Quote(Vec<Span>),
    /// A fenced or indented code block. `depth` is the list it sits in, if
    /// any, so it lines up with that item's text; `quote` marks one inside a
    /// blockquote. `syntax` holds its highlighted ranges.
    Code {
        lang: String,
        text: String,
        syntax: Vec<Syntax>,
        depth: Option<usize>,
        quote: bool,
    },
    Image {
        src: String,
        alt: String,
    },
    Table {
        header: Row,
        rows: Vec<Row>,
    },
    Rule,
}

impl Block {
    /// Whether it is drawn inside a blockquote.
    pub fn quoted(&self) -> bool {
        matches!(self, Block::Quote(_) | Block::Code { quote: true, .. })
    }
}

/// Plain text of `spans`.
pub fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

/// The text runs `block` is drawn as, in drawing order: one per paragraph,
/// code block or table cell.
pub fn runs(block: &Block) -> Vec<Cow<'_, str>> {
    match block {
        Block::Heading { spans, .. } | Block::Paragraph(spans) | Block::Item { spans, .. } | Block::Quote(spans) => {
            vec![plain(spans).into()]
        }
        Block::Code { text, .. } => vec![text.into()],
        Block::Table { header, rows } => {
            header.iter().chain(rows.iter().flatten()).map(|cell| plain(cell).into()).collect()
        }
        Block::Image { .. } | Block::Rule => Vec::new(),
    }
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
    table: Option<(Row, Vec<Row>)>,
    row: Row,
    anchors: Vec<String>,
    /// Inside `<script>` or `<style>`, whose text is not shown.
    hidden: bool,
}

impl Builder {
    fn text(&mut self, text: &str) {
        if self.hidden {
            return;
        }
        if let Some((_, code)) = self.code.as_mut() {
            code.push_str(text);
            return;
        }
        // A line starts without the newline that ended the last one, and a
        // soft line break inside a paragraph reads as a space.
        let line_start = self.spans.last().is_none_or(|s| s.text.ends_with('\n'));
        let text = if line_start { text.trim_start() } else { text };
        let text = text.replace('\n', " ");
        let text = text.as_str();
        if text.is_empty() {
            return;
        }
        let style = self.style;
        match self.spans.last_mut() {
            Some(last) if last.style == style && last.link == self.link => last.text.push_str(text),
            _ => self.spans.push(Span { text: text.to_string(), style, link: self.link.clone() }),
        }
    }

    fn line_break(&mut self) {
        if !self.spans.is_empty() {
            self.text_raw("\n");
        }
    }

    /// Appends `text` without turning its newlines into spaces.
    fn text_raw(&mut self, text: &str) {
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
        let mut spans = std::mem::take(&mut self.spans);
        if let Some(last) = spans.last_mut() {
            let len = last.text.trim_end().len();
            last.text.truncate(len);
        }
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

    /// Cell or heading text, trimmed at its end.
    fn take_spans(&mut self) -> Vec<Span> {
        let mut spans = std::mem::take(&mut self.spans);
        if let Some(last) = spans.last_mut() {
            let len = last.text.trim_end().len();
            last.text.truncate(len);
            if last.text.is_empty() {
                spans.pop();
            }
        }
        spans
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

    fn start(&mut self, tag: &Tag) {
        match tag.name.as_str() {
            "p" | "div" => self.flush(),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                self.heading = Some(tag.name.as_bytes()[1] - b'0');
            }
            "blockquote" => {
                self.flush();
                self.quote += 1;
            }
            "pre" => {
                self.flush();
                self.code = Some((String::new(), String::new()));
            }
            "code" => match self.code.as_mut() {
                Some((lang, _)) => {
                    *lang = tag.attr("class").and_then(|c| c.strip_prefix("language-")).unwrap_or("").to_string();
                }
                None => self.style.code = true,
            },
            "ul" => {
                self.flush();
                self.lists.push(None);
            }
            "ol" => {
                self.flush();
                let start = tag.attr("start").and_then(|s| s.parse().ok()).unwrap_or(1);
                self.lists.push(Some(start));
            }
            "li" => {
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
            "input" if tag.attr("type") == Some("checkbox") => {
                if self.item.is_some() {
                    self.item = Some(Marker::Task(tag.attr("checked").is_some()));
                }
            }
            "table" => {
                self.flush();
                self.table = Some((Vec::new(), Vec::new()));
            }
            "tr" => self.row.clear(),
            "th" | "td" => self.spans.clear(),
            "em" => self.style.italic = true,
            "strong" => self.style.bold = true,
            "del" | "s" => self.style.strike = true,
            "a" => self.link = tag.attr("href").map(str::to_string),
            "img" => {
                let src = tag.attr("src").unwrap_or("").to_string();
                let alt = tag.attr("alt").unwrap_or("").to_string();
                // A linked image keeps its text run apart from the picture.
                // An item's marker survives an empty run, so the text after
                // the image still belongs to the item.
                if !self.spans.iter().all(|s| s.text.trim().is_empty()) {
                    self.flush();
                }
                self.spans.clear();
                self.blocks.push(Block::Image { src, alt });
            }
            "br" => self.line_break(),
            "hr" => {
                self.flush();
                self.blocks.push(Block::Rule);
            }
            "script" | "style" => self.hidden = true,
            _ => {}
        }
    }

    fn end(&mut self, name: &str) {
        match name {
            "p" | "div" => self.flush(),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let spans = self.take_spans();
                let level = self.heading.take().unwrap_or(1);
                let anchor = self.anchor(&plain(&spans));
                self.blocks.push(Block::Heading { level, spans, anchor });
            }
            "blockquote" => {
                self.flush();
                self.quote = self.quote.saturating_sub(1);
            }
            "pre" => {
                if let Some((lang, mut text)) = self.code.take() {
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    let syntax = language_named(&lang).map(|l| highlight(l, &text)).unwrap_or_default();
                    let depth = self.lists.len().checked_sub(1);
                    self.blocks.push(Block::Code { lang, text, syntax, depth, quote: self.quote > 0 });
                }
            }
            "code" => self.style.code = false,
            "ul" | "ol" => {
                self.flush();
                self.lists.pop();
            }
            "li" => {
                self.flush();
                self.item = None;
            }
            "th" | "td" => {
                let cell = self.take_spans();
                self.row.push(cell);
            }
            "tr" => {
                if let Some((header, rows)) = self.table.as_mut() {
                    let row = std::mem::take(&mut self.row);
                    if header.is_empty() {
                        *header = row;
                    } else {
                        rows.push(row);
                    }
                }
            }
            "table" => {
                if let Some((header, rows)) = self.table.take() {
                    self.blocks.push(Block::Table { header, rows });
                }
            }
            "em" => self.style.italic = false,
            "strong" => self.style.bold = false,
            "del" | "s" => self.style.strike = false,
            "a" => self.link = None,
            "script" | "style" => self.hidden = false,
            _ => {}
        }
    }
}

/// An opening HTML tag: its lower-case name and raw attribute text.
struct Tag {
    name: String,
    attrs: String,
}

impl Tag {
    /// The decoded value of attribute `key`; `Some("")` for a bare one.
    fn attr(&self, key: &str) -> Option<&str> {
        let mut rest = self.attrs.as_str();
        loop {
            rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
            if rest.is_empty() {
                return None;
            }
            let end = rest.find(|c: char| c == '=' || c.is_whitespace() || c == '/').unwrap_or(rest.len());
            let name = &rest[..end];
            rest = &rest[end..];
            let value = if let Some(after) = rest.strip_prefix('=') {
                let (value, next) = match after.chars().next() {
                    Some(q @ ('"' | '\'')) => {
                        let close = after[1..].find(q).map_or(after.len(), |i| i + 1);
                        (&after[1..close], after.get(close + 1..).unwrap_or(""))
                    }
                    _ => {
                        let end = after.find(char::is_whitespace).unwrap_or(after.len());
                        (&after[..end], &after[end..])
                    }
                };
                rest = next;
                value
            } else {
                ""
            };
            if name.eq_ignore_ascii_case(key) {
                return Some(value);
            }
        }
    }
}

enum Token {
    Start(Tag),
    End(String),
    Text(String),
}

/// Tags whose surrounding newlines are layout, not text.
fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "blockquote"
            | "pre"
            | "ul"
            | "ol"
            | "li"
            | "table"
            | "thead"
            | "tbody"
            | "tr"
            | "th"
            | "td"
            | "hr"
            | "div"
            | "br"
    )
}

/// Splits ironmark's HTML into tags and decoded text.
fn tokens(html: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut rest = html;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            out.push(Token::Text(decode(rest)));
            break;
        };
        if lt > 0 {
            out.push(Token::Text(decode(&rest[..lt])));
        }
        rest = &rest[lt..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |i| &comment[i + 3..]);
            continue;
        }
        let Some(gt) = rest.find('>') else {
            out.push(Token::Text(decode(rest)));
            break;
        };
        let inner = &rest[1..gt];
        rest = &rest[gt + 1..];
        if let Some(name) = inner.strip_prefix('/') {
            out.push(Token::End(name.trim().to_ascii_lowercase()));
            continue;
        }
        let end = inner.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(inner.len());
        let name = inner[..end].to_ascii_lowercase();
        if name.is_empty() || !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        let attrs = decode(&inner[end..]);
        out.push(Token::Start(Tag { name, attrs }));
    }
    out
}

/// Decodes the character references ironmark writes.
fn decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let semi = rest.find(';').filter(|&i| i <= 10);
        let decoded = semi.and_then(|i| {
            let entity = &rest[1..i];
            let c = match entity {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => '\u{a0}',
                _ => {
                    let num = entity.strip_prefix('#')?;
                    let code = match num.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => num.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, i + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Parses CommonMark with ironmark's extensions: tables, strikethrough,
/// task lists and autolinks.
pub fn parse(source: &str) -> Vec<Block> {
    let options = ironmark::ParseOptions { hard_breaks: false, ..Default::default() };
    let html = ironmark::render_html(source, &options);
    let tokens = tokens(&html);
    let block_at = |i: usize| match tokens.get(i) {
        Some(Token::Start(tag)) => is_block(&tag.name),
        Some(Token::End(name)) => is_block(name),
        _ => true,
    };
    let mut b = Builder::default();
    for (i, token) in tokens.iter().enumerate() {
        match token {
            Token::Start(tag) => b.start(tag),
            Token::End(name) => b.end(name),
            Token::Text(text) => {
                // Newlines between block tags are layout.
                let layout = text.trim().is_empty() && (i == 0 || block_at(i - 1) || block_at(i + 1));
                if b.code.is_none() && layout {
                    continue;
                }
                b.text(text);
            }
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
    fn code_keeps_its_list_and_quote() {
        let blocks = parse("- item\n\n  ```sh\n  echo hi\n  ```\n\n> note\n>\n> ```\n> plain\n> ```\n");
        let code: Vec<_> = blocks
            .iter()
            .filter_map(|b| match b {
                Block::Code { text, depth, quote, .. } => Some((text.as_str(), *depth, *quote)),
                _ => None,
            })
            .collect();
        assert_eq!(code, [("echo hi", Some(0), false), ("plain", None, true)]);
        let quoted: Vec<bool> = blocks.iter().map(Block::quoted).collect();
        assert_eq!(quoted, [false, false, true, true]);
    }

    #[test]
    fn code_quotes_tables_images_rules() {
        let src =
            "```rust\nfn x() {}\n```\n\n> quoted\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n![alt text](img/a.png)\n\n---\n";
        let blocks = parse(src);
        let Block::Code { lang, text, syntax, depth, quote } = &blocks[0] else { panic!("{:?}", blocks[0]) };
        assert_eq!((lang.as_str(), text.as_str(), *depth, *quote), ("rust", "fn x() {}", None, false));
        assert!(!syntax.is_empty(), "rust code is highlighted");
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

    #[test]
    fn breaks_loose_items_html_and_entities() {
        let blocks = parse("a *b*\n*c* &amp; d  \ne\n\n- one\n\n  two\n- [ ] todo\n\n<div>\nkept <!-- gone --> text\n</div>\n\n**[x](u)** ![i](p.png) after\n");
        let Block::Paragraph(spans) = &blocks[0] else { panic!("{:?}", blocks[0]) };
        assert_eq!(plain(spans), "a b c & d\ne");
        let texts: Vec<String> = blocks[1..4]
            .iter()
            .map(|b| match b {
                Block::Item { marker, spans, .. } => format!("{marker:?} {}", plain(spans)),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(texts, ["Bullet one", "Continued two", "Task(false) todo"]);
        let Block::Paragraph(spans) = &blocks[4] else { panic!("{:?}", blocks[4]) };
        assert_eq!(plain(spans), "kept  text");
        let Block::Paragraph(spans) = &blocks[5] else { panic!("{:?}", blocks[5]) };
        assert_eq!(plain(spans), "x");
        assert!(spans[0].style.bold && spans[0].link.as_deref() == Some("u"));
        assert_eq!(blocks[6], Block::Image { src: "p.png".into(), alt: "i".into() });
        let Block::Paragraph(spans) = &blocks[7] else { panic!("{:?}", blocks[7]) };
        assert_eq!(plain(spans), "after");
    }
}
