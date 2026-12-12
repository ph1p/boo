//! SVG files, rendered to pixels with resvg.

use std::path::Path;
use std::sync::OnceLock;

use resvg::{tiny_skia, usvg};

use super::Decoded;

/// The longest side an SVG is rendered at when it is small: room to zoom
/// in before it softens.
const MIN_SIDE: f32 = 2048.0;
/// The longest side it is ever rendered at.
const MAX_SIDE: f32 = 4096.0;

/// The system fonts for SVG text, loaded when text first needs one.
fn fonts() -> &'static usvg::FontdbResolver {
    static FONTS: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    FONTS.get_or_init(usvg::FontdbResolver::system)
}

/// Renders the SVG at `path` sharp enough to zoom into, at most `max_side`
/// pixels per side. `original` is its own size in CSS pixels.
pub fn render(path: &Path, max_side: usize, bytes: u64) -> Result<Decoded, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let options = usvg::Options { resources_dir: path.parent().map(Path::to_path_buf), ..Default::default() };
    let resolvers = usvg::Resolvers { font: fonts(), ..Default::default() };
    let tree =
        usvg::Tree::from_data(&data, &options, &resolvers).map_err(|e| format!("This SVG could not be read: {e}."))?;
    let size = tree.size();
    let longest = size.width().max(size.height());
    let target = (longest * 2.0).clamp(MIN_SIDE, MAX_SIDE).min(max_side.max(1) as f32);
    let scale = target / longest;
    let width = (size.width() * scale).round().max(1.0) as u32;
    let height = (size.height() * scale).round().max(1.0) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("This SVG has no size.")?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    Ok(Decoded {
        size: [width as usize, height as usize],
        rgba,
        original: [size.width().round().max(1.0) as u32, size.height().round().max(1.0) as u32],
        format: "SVG".into(),
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_sharp_and_keeps_its_size() {
        let dir = std::env::temp_dir().join(format!("boo-svg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.svg");
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#f00"/></svg>"##;
        std::fs::write(&path, svg).unwrap();
        let image = render(&path, 8192, 1).unwrap();
        assert_eq!(image.original, [40, 20]);
        assert_eq!(image.size, [2048, 1024]);
        assert_eq!(&image.rgba[..4], &[255, 0, 0, 255]);
        let small = render(&path, 100, 1).unwrap();
        assert_eq!(small.size, [100, 50]);
        std::fs::write(&path, "<svg").unwrap();
        assert!(render(&path, 100, 1).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
