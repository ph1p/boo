//! Gzips the remote-control client's wasm: the binary carries it compressed
//! and serves it as is with `Content-Encoding: gzip`.

use std::io::Write;
use std::path::Path;

use flate2::write::GzEncoder;
use flate2::Compression;

const WASM: &str = "assets/remote-control/ghostty-vt.wasm";

fn main() {
    println!("cargo::rerun-if-changed={WASM}");
    let bytes = std::fs::read(WASM).unwrap_or_else(|err| panic!("{WASM}: {err}"));
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(&bytes).expect("compress into memory");
    let out = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    std::fs::write(Path::new(&out).join("ghostty-vt.wasm.gz"), encoder.finish().expect("compress"))
        .expect("write OUT_DIR");
}
