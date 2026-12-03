use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn escape_rust_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn content_type_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "json" => "application/json; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dist_dir = manifest_dir
        .parent()
        .map(|p| p.join("web-dist"))
        .unwrap_or_else(|| manifest_dir.join("web-dist"));
    let assets_dir = dist_dir.join("assets");
    let index_path = dist_dir.join("index.html");

    println!("cargo:rerun-if-changed={}", dist_dir.display());
    println!("cargo:rerun-if-changed={}", assets_dir.display());
    println!("cargo:rerun-if-changed={}", index_path.display());

    let mut out = String::new();
    if index_path.is_file() {
        let idx = escape_rust_str(&index_path.to_string_lossy());
        out.push_str(&format!(
            "pub const EMBEDDED_INDEX_HTML: Option<&str> = Some(include_str!(\"{idx}\"));\n"
        ));
    } else {
        out.push_str("pub const EMBEDDED_INDEX_HTML: Option<&str> = None;\n");
    }

    out.push_str("pub const EMBEDDED_ASSETS: &[(&str, &str, &[u8])] = &[\n");
    if assets_dir.is_dir() {
        let mut files: Vec<PathBuf> = fs::read_dir(&assets_dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for file in files {
            println!("cargo:rerun-if-changed={}", file.display());
            if let Some(name) = file.file_name().and_then(|n| n.to_str()) {
                let route = format!("/assets/{name}");
                let mime = content_type_for(&file);
                let abs = escape_rust_str(&file.to_string_lossy());
                out.push_str(&format!(
                    "    (\"{route}\", \"{mime}\", include_bytes!(\"{abs}\")),\n"
                ));
            }
        }
    }
    out.push_str("];\n");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("embedded_web_dist.rs"), out).expect("write embedded_web_dist.rs");
}
