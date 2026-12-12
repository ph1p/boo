//! Loads image files into RGBA pixels, off the UI thread.

mod svg;

use std::path::{Path, PathBuf};
use std::time::Duration;

/// An image ready for upload as a texture.
pub struct Decoded {
    /// Pixel size of `rgba`, possibly scaled down to fit the GPU.
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
    /// Size of the image in the file.
    pub original: [u32; 2],
    /// Upper-case format name, like "PNG".
    pub format: String,
    pub bytes: u64,
}

/// Decodes `path`, scaled to fit `max_side` pixels per side.
///
/// Formats the `image` crate is not built with (HEIC, AVIF, TIFF, ICO) go
/// through `sips` on macOS.
pub fn decode(path: &Path, max_side: usize) -> Result<Decoded, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.is_dir() {
        return Err("This is a folder.".into());
    }
    let format = path.extension().map(|e| e.to_string_lossy().to_ascii_uppercase()).unwrap_or_default();
    if format == "SVG" || format == "SVGZ" {
        return svg::render(path, max_side, meta.len());
    }
    let image = match open(path) {
        Ok(image) => image,
        Err(error) => match convert(path) {
            Some(png) => {
                let image = open(&png);
                let _ = std::fs::remove_file(&png);
                image.map_err(|_| error)?
            }
            None => return Err(error),
        },
    };
    let original = [image.width(), image.height()];
    let max = u32::try_from(max_side.max(1)).unwrap_or(u32::MAX);
    let image = if original[0] > max || original[1] > max { image.thumbnail(max, max) } else { image };
    let rgba = image.into_rgba8();
    Ok(Decoded {
        size: [rgba.width() as usize, rgba.height() as usize],
        rgba: rgba.into_raw(),
        original,
        format: if format == "JPG" { "JPEG".into() } else { format },
        bytes: meta.len(),
    })
}

fn open(path: &Path) -> Result<image::DynamicImage, String> {
    image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| match e {
            image::ImageError::Unsupported(_) => "This image format is not supported.".to_string(),
            other => other.to_string(),
        })
}

/// Converts `path` to a temporary PNG with the system tools, if any.
#[cfg(target_os = "macos")]
fn convert(path: &Path) -> Option<PathBuf> {
    let out = temp_png(path);
    let source = path.to_str()?;
    let target = out.to_str()?;
    let result = boo_plugin::process::run(
        "/usr/bin/sips",
        &["-s", "format", "png", source, "--out", target],
        None,
        Duration::from_secs(20),
    );
    match result {
        Ok(output) if output.success() && out.exists() => Some(out),
        _ => {
            let _ = std::fs::remove_file(&out);
            None
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn convert(_path: &Path) -> Option<PathBuf> {
    let _ = Duration::ZERO;
    None
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn temp_png(path: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    std::env::temp_dir().join(format!("boo-image-{}-{:x}.png", std::process::id(), hasher.finish()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(path: &Path, w: u32, h: u32) {
        image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255])).save(path).unwrap();
    }

    #[test]
    fn decodes_and_downscales() {
        let dir = std::env::temp_dir().join(format!("boo-image-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.png");
        write_png(&path, 40, 20);
        let full = decode(&path, 4096).unwrap();
        assert_eq!(full.size, [40, 20]);
        assert_eq!(full.original, [40, 20]);
        assert_eq!(full.format, "PNG");
        assert_eq!(full.rgba.len(), 40 * 20 * 4);
        let small = decode(&path, 10).unwrap();
        assert_eq!(small.size, [10, 5]);
        assert_eq!(small.original, [40, 20]);
        assert!(decode(&dir, 10).is_err());
        std::fs::write(dir.join("b.png"), b"not an image").unwrap();
        assert!(decode(&dir.join("b.png"), 10).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
