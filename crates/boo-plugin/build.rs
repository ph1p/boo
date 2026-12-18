//! Packs the bundled fonts with zlib: the binary carries them compressed and
//! inflates them once at startup.

use std::io::Write;
use std::path::Path;

use flate2::write::ZlibEncoder;
use flate2::Compression;

const FONTS: &[&str] = &["assets/lucide.ttf", "assets/SymbolsNerdFontMono-Regular.ttf"];

fn main() {
    let out = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    for font in FONTS {
        println!("cargo::rerun-if-changed={font}");
        let bytes = std::fs::read(font).unwrap_or_else(|err| panic!("{font}: {err}"));
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(&bytes).expect("compress into memory");
        let name = Path::new(font).file_name().expect("a file").to_string_lossy();
        std::fs::write(Path::new(&out).join(format!("{name}.z")), encoder.finish().expect("compress"))
            .expect("write OUT_DIR");
    }
}
