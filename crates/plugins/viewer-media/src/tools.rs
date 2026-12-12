//! External tools (poppler, ffmpeg, Quick Look) behind small, testable parsers.
//! Every function here blocks; call them from a `Task`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use boo_plugin::egui::ColorImage;
use boo_plugin::process;

const TIMEOUT: Duration = Duration::from_secs(30);

/// The command for `name`: on `PATH`, or in a package manager folder a GUI
/// app's `PATH` often lacks.
pub fn tool(name: &str) -> Option<String> {
    if process::exists(name) {
        return Some(name.to_string());
    }
    let dirs: &[&str] = if cfg!(unix) { &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] } else { &[] };
    dirs.iter().map(|d| Path::new(d).join(name)).find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

/// A private temporary folder, removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(label: &str) -> std::io::Result<Self> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("boo-{label}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a PDF says about itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PdfInfo {
    pub pages: usize,
    pub title: Option<String>,
    pub producer: Option<String>,
    pub page_size: Option<String>,
    pub bytes: u64,
}

/// Parses `pdfinfo` output.
pub fn parse_pdfinfo(text: &str) -> PdfInfo {
    let mut info = PdfInfo::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        let value_opt = (!value.is_empty()).then(|| value.to_string());
        match key.trim() {
            "Pages" => info.pages = value.parse().unwrap_or(0),
            "Title" => info.title = value_opt,
            "Producer" => info.producer = value_opt,
            "Page size" => info.page_size = value_opt,
            _ => {}
        }
    }
    info
}

/// Rough page count without poppler: `/Type /Page` objects that are not `/Pages`.
pub fn count_pages(bytes: &[u8]) -> usize {
    let mut count = 0;
    let needle = b"/Type";
    let mut i = 0;
    while let Some(pos) = find(&bytes[i..], needle) {
        let mut j = i + pos + needle.len();
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if bytes[j..].starts_with(b"/Page") && bytes.get(j + 5).is_none_or(|b| !b.is_ascii_alphanumeric()) {
            count += 1;
        }
        i = j;
    }
    count
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub fn pdf_info(path: &Path) -> Result<PdfInfo, String> {
    let bytes = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    let path_str = path.to_str().ok_or("The path is not valid UTF-8.")?;
    if let Some(pdfinfo) = tool("pdfinfo") {
        if let Ok(output) = process::run(&pdfinfo, &[path_str], None, TIMEOUT) {
            if output.success() {
                let mut info = parse_pdfinfo(&output.stdout);
                info.bytes = bytes;
                if info.pages > 0 {
                    return Ok(info);
                }
            }
        }
    }
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    if !data.starts_with(b"%PDF") {
        return Err("This is not a PDF file.".into());
    }
    Ok(PdfInfo { pages: count_pages(&data).max(1), bytes, ..PdfInfo::default() })
}

/// Renders page `page` (1-based) of `path` to an image at `dpi`.
pub fn render_pdf_page(path: &Path, page: usize, dpi: u32, dir: &Path) -> Result<ColorImage, String> {
    let path_str = path.to_str().ok_or("The path is not valid UTF-8.")?;
    let prefix = dir.join(format!("page-{page}"));
    let prefix_str = prefix.to_str().ok_or("The temp path is not valid UTF-8.")?;
    if let Some(pdftoppm) = tool("pdftoppm") {
        let (n, dpi) = (page.to_string(), dpi.to_string());
        let args = ["-png", "-r", &dpi, "-f", &n, "-l", &n, "-singlefile", path_str, prefix_str];
        let output = process::run(&pdftoppm, &args, None, TIMEOUT)?;
        if !output.success() {
            return Err(first_line(&output.stderr, "pdftoppm could not render this page."));
        }
        return load_png(&prefix.with_extension("png"));
    }
    system_render(path_str, page, &prefix)
}

#[cfg(target_os = "macos")]
fn system_render(path: &str, page: usize, prefix: &Path) -> Result<ColorImage, String> {
    if page != 1 {
        return Err("Install poppler (pdftoppm) to see pages past the first.".into());
    }
    let out = prefix.with_extension("png");
    let target = out.to_str().ok_or("The temp path is not valid UTF-8.")?;
    let output = process::run("/usr/bin/sips", &["-s", "format", "png", path, "--out", target], None, TIMEOUT)?;
    if !output.success() {
        return Err(first_line(&output.stderr, "sips could not render this PDF."));
    }
    load_png(&out)
}

#[cfg(not(target_os = "macos"))]
fn system_render(_path: &str, _page: usize, _prefix: &Path) -> Result<ColorImage, String> {
    Err("Install poppler (pdftoppm) to preview PDF pages.".into())
}

fn first_line(text: &str, fallback: &str) -> String {
    text.lines().find(|l| !l.trim().is_empty()).map_or_else(|| fallback.to_string(), |l| l.trim().to_string())
}

/// Decodes a PNG or JPEG file and deletes it.
pub fn load_png(path: &Path) -> Result<ColorImage, String> {
    let image = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string());
    let _ = std::fs::remove_file(path);
    let image = image?;
    let image = if image.width() > 4096 || image.height() > 4096 { image.thumbnail(4096, 4096) } else { image };
    let rgba = image.into_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

/// What a video file is, as far as the system tools can tell.
#[derive(Default)]
pub struct VideoInfo {
    pub bytes: u64,
    pub duration: Option<f64>,
    pub size: Option<(u32, u32)>,
    pub codec: Option<String>,
    pub poster: Option<ColorImage>,
    /// Why there is no poster frame.
    pub note: Option<String>,
}

/// Parses `ffprobe -show_entries stream=codec_name,width,height:format=duration -of default=nw=1`.
pub fn parse_ffprobe(text: &str) -> (Option<f64>, Option<(u32, u32)>, Option<String>) {
    let (mut duration, mut width, mut height, mut codec) = (None, None, None, None);
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        match key.trim() {
            "duration" => duration = duration.or(value.trim().parse().ok()),
            "width" => width = width.or(value.trim().parse().ok()),
            "height" => height = height.or(value.trim().parse().ok()),
            "codec_name" => codec = codec.or(Some(value.trim().to_string())),
            _ => {}
        }
    }
    (duration, width.zip(height), codec)
}

pub fn video_info(path: &Path, dir: &Path) -> VideoInfo {
    let mut info = VideoInfo { bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0), ..VideoInfo::default() };
    let Some(path_str) = path.to_str() else { return info };
    if let Some(ffprobe) = tool("ffprobe") {
        let args = [
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,width,height:format=duration",
            "-of",
            "default=nw=1",
            path_str,
        ];
        if let Ok(output) = process::run(&ffprobe, &args, None, TIMEOUT) {
            (info.duration, info.size, info.codec) = parse_ffprobe(&output.stdout);
        }
    }
    match poster(path_str, dir) {
        Ok(image) => info.poster = Some(image),
        Err(note) => info.note = Some(note),
    }
    info
}

fn poster(path: &str, dir: &Path) -> Result<ColorImage, String> {
    if let Some(ffmpeg) = tool("ffmpeg") {
        let out = dir.join("poster.png");
        let target = out.to_str().ok_or("The temp path is not valid UTF-8.")?;
        for seek in ["1", "0"] {
            let args = [
                "-v",
                "error",
                "-ss",
                seek,
                "-i",
                path,
                "-frames:v",
                "1",
                "-vf",
                "scale='min(1280,iw)':-2",
                "-y",
                target,
            ];
            if process::run(&ffmpeg, &args, None, TIMEOUT).is_ok_and(|o| o.success()) && out.exists() {
                return load_png(&out);
            }
        }
        return Err("ffmpeg could not read a frame from this file.".into());
    }
    system_poster(path, dir)
}

#[cfg(target_os = "macos")]
fn system_poster(path: &str, dir: &Path) -> Result<ColorImage, String> {
    let target = dir.to_str().ok_or("The temp path is not valid UTF-8.")?;
    let output = process::run("/usr/bin/qlmanage", &["-t", "-s", "1280", "-o", target, path], None, TIMEOUT)?;
    let name = Path::new(path).file_name().map(|n| format!("{}.png", n.to_string_lossy())).unwrap_or_default();
    let out = dir.join(name);
    if !output.success() || !out.exists() {
        return Err("Quick Look made no preview of this file.".into());
    }
    load_png(&out)
}

#[cfg(not(target_os = "macos"))]
fn system_poster(_path: &str, _dir: &Path) -> Result<ColorImage, String> {
    Err("Install ffmpeg to see a frame of this video.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdfinfo_and_page_count() {
        let info = parse_pdfinfo("Title:          Report\nProducer:  x\nPages:          12\nPage size:      612 x 792 pts (letter)\nAuthor:\n");
        assert_eq!(info.pages, 12);
        assert_eq!(info.title.as_deref(), Some("Report"));
        assert_eq!(info.page_size.as_deref(), Some("612 x 792 pts (letter)"));
        let pdf =
            b"%PDF-1.4 << /Type /Pages /Kids [] >> << /Type /Page >> << /Type/Page/Parent 1 0 R >> /Type /PageLabel";
        assert_eq!(count_pages(pdf), 2);
    }

    #[test]
    fn ffprobe_output() {
        let (duration, size, codec) = parse_ffprobe("codec_name=h264\nwidth=1920\nheight=1080\nduration=12.500000\n");
        assert_eq!(duration, Some(12.5));
        assert_eq!(size, Some((1920, 1080)));
        assert_eq!(codec.as_deref(), Some("h264"));
        assert_eq!(parse_ffprobe("duration=N/A"), (None, None, None));
    }

    #[test]
    fn temp_dirs_clean_up() {
        let dir = TempDir::new("test").unwrap();
        let path = dir.path().to_path_buf();
        std::fs::write(path.join("x"), b"1").unwrap();
        drop(dir);
        assert!(!path.exists());
    }
}
