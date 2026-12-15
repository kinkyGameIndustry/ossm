//! Compresses the viewer files with gzip and gives each an ETag, so a
//! browser downloads them once (about 100 KB instead of 270 KB) and on a
//! reload only asks whether they changed.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use flate2::{Compression, write::GzEncoder};

/// `(URL path, file in assets/, content type)`
const FILES: &[(&str, &str, &str)] = &[
    ("/viewer.js", "viewer.js", "text/javascript; charset=utf-8"),
    ("/updates.js", "updates.js", "text/javascript; charset=utf-8"),
    ("/", "index.html", "text/html; charset=utf-8"),
    ("/index.html", "index.html", "text/html; charset=utf-8"),
    (
        "/trajectory_recorder.js",
        "trajectory_recorder.js",
        "text/javascript; charset=utf-8",
    ),
    (
        "/ossm-secure.js",
        "ossm-secure.js",
        "text/javascript; charset=utf-8",
    ),
    (
        "/trajectory_recorder_bg.wasm",
        "trajectory_recorder_bg.wasm",
        "application/wasm",
    ),
];

fn main() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let out_dir = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    let out_dir = Path::new(&out_dir);
    println!("cargo:rerun-if-changed=build.rs");

    let mut table = String::from("const ASSETS: &[Asset] = &[\n");
    for (path, file, content_type) in FILES {
        let source = assets.join(file);
        println!("cargo:rerun-if-changed={}", source.display());
        let body = std::fs::read(&source).unwrap_or_else(|e| panic!("{}: {e}", source.display()));

        let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(&body).expect("gzip into memory");
        let gzip = out_dir.join(format!("{file}.gz"));
        std::fs::write(&gzip, encoder.finish().expect("gzip into memory")).expect("write gzip");

        let _ = writeln!(
            table,
            "    Asset {{ path: {path:?}, content_type: {content_type:?}, etag: \"\\\"{:016x}\\\"\", \
             body: include_bytes!({:?}), gzip: include_bytes!({:?}) }},",
            fnv1a(&body),
            source.display().to_string(),
            gzip.display().to_string(),
        );
    }
    table.push_str("];\n");
    std::fs::write(out_dir.join("assets.rs"), table).expect("write assets.rs");
}

/// 64-bit FNV-1a: enough to tell versions of a file apart
fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}
