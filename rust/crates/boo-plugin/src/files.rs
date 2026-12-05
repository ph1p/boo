//! Which tab type a file opens in (Swift's `ContentType` file association).

use boo_core::content::ContentType;

pub const IMAGE_EXTENSIONS: &[&str] =
    &["png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "avif", "bmp", "tiff", "tif", "ico"];
pub const MARKDOWN_EXTENSIONS: &[&str] = &["md", "markdown", "mdown", "mkd", "mkdn"];
pub const HTML_EXTENSIONS: &[&str] = &["html", "htm", "xhtml"];
pub const PDF_EXTENSIONS: &[&str] = &["pdf"];
pub const CAST_EXTENSIONS: &[&str] = &["cast"];
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "m4v", "mov", "qt", "3gp", "3g2", "webm"];

/// The lowercased extension of `path`, `""` without one.
pub fn extension(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rfind('.') {
        Some(0) | None => String::new(),
        Some(dot) => name[dot + 1..].to_ascii_lowercase(),
    }
}

fn is_in(path: &str, set: &[&str]) -> bool {
    let ext = extension(path);
    set.contains(&ext.as_str())
}

pub fn is_image(path: &str) -> bool {
    is_in(path, IMAGE_EXTENSIONS)
}

pub fn is_markdown(path: &str) -> bool {
    is_in(path, MARKDOWN_EXTENSIONS)
}

pub fn is_html(path: &str) -> bool {
    is_in(path, HTML_EXTENSIONS)
}

/// The viewer tab type for `path` by extension; `None` for text and
/// unknown files.
pub fn content_type_for(path: &str) -> Option<ContentType> {
    let ext = extension(path);
    let ext = ext.as_str();
    if MARKDOWN_EXTENSIONS.contains(&ext) {
        Some(ContentType::MarkdownPreview)
    } else if IMAGE_EXTENSIONS.contains(&ext) {
        Some(ContentType::ImageViewer)
    } else if PDF_EXTENSIONS.contains(&ext) {
        Some(ContentType::PdfViewer)
    } else if CAST_EXTENSIONS.contains(&ext) {
        Some(ContentType::CastPlayer)
    } else if VIDEO_EXTENSIONS.contains(&ext) {
        Some(ContentType::VideoPlayer)
    } else {
        None
    }
}

/// Whether the first 8 KB of `path` read as text (no NUL byte, valid UTF-8
/// up to a cut character).
pub fn looks_like_text(path: &str) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let mut buf = [0u8; 8192];
    let Ok(n) = file.read(&mut buf) else { return false };
    let head = &buf[..n];
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        // A multibyte character cut at the end of the buffer is fine.
        Err(e) => e.error_len().is_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(extension("/a/b/README.MD"), "md");
        assert_eq!(extension("/a/.gitignore"), "");
        assert_eq!(extension("/a.b/c"), "");
        assert_eq!(content_type_for("x.png"), Some(ContentType::ImageViewer));
        assert_eq!(content_type_for("x.md"), Some(ContentType::MarkdownPreview));
        assert_eq!(content_type_for("x.rs"), None);
    }

    #[test]
    fn text_detection() {
        let dir = std::env::temp_dir().join(format!("boo-plugin-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("a.txt");
        let bin = dir.join("a.bin");
        std::fs::write(&text, "héllo").unwrap();
        std::fs::write(&bin, [0u8, 1, 2]).unwrap();
        assert!(looks_like_text(text.to_str().unwrap()));
        assert!(!looks_like_text(bin.to_str().unwrap()));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
