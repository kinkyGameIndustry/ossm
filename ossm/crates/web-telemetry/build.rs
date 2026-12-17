//! Bundle the Live viewer into a single HTTP response. Other assets load on
//! demand. Compress and fingerprint the exact bytes served at each URL.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use flate2::{Compression, write::GzEncoder};

/// `(URL path, file in assets/, content type)`
const FILES: &[(&str, &str, &str)] = &[
    (
        "/ossm-setup.html",
        "ossm-setup.html",
        "text/html; charset=utf-8",
    ),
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

// Source modules also run directly in the simulator. The only static imports
// in the viewer come from these two modules, already in scope in the bundle.
fn live_page() -> String {
    let html = include_str!("assets/index.html");
    let secure = include_str!("assets/ossm-secure.js");
    let updates = include_str!("assets/updates.js")
        .strip_prefix(r#"import { sha256 } from "./ossm-secure.js";"#)
        .expect("update the Live bundle imports");
    let viewer = include_str!("assets/viewer.js")
        .strip_prefix(r#"import { setupUpdates } from "./updates.js";"#)
        .and_then(|js| {
            js.trim_start()
                .strip_prefix(r#"import { startSession, decodeKey } from "./ossm-secure.js";"#)
        })
        .expect("update the Live bundle imports");
    let (before, after) = html
        .split_once(r#"<script type="module" src="./viewer.js"></script>"#)
        .expect("viewer script tag");
    // Isolate viewer locals from the helpers in updates.js.
    format!(
        "{before}<script type=\"module\">\n{secure}\n{updates}\n{{\n{viewer}\n}}\n</script>{after}"
    )
}

fn main() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let out_dir = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    let out_dir = Path::new(&out_dir);
    println!("cargo:rerun-if-changed=build.rs");

    for file in ["index.html", "viewer.js", "updates.js", "ossm-secure.js"] {
        println!("cargo:rerun-if-changed={}", assets.join(file).display());
    }
    let page = out_dir.join("index.html");
    std::fs::write(&page, live_page()).expect("write Live page");
    let mut table = String::from("const ASSETS: &[Asset] = &[\n");
    for (path, file, content_type) in FILES {
        let source = if *file == "index.html" {
            page.clone()
        } else {
            let path = assets.join(file);
            println!("cargo:rerun-if-changed={}", path.display());
            path
        };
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
