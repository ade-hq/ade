//! Embeds the built web UI (`ui/dist`) for the LAN listener (core IPC §4.7), so the core always
//! serves the interface of its own build. `bun run build` makes `ui/dist`; the desktop window's
//! Tauri build needs the same directory.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let dist = manifest.join("../../ui/dist");
    println!("cargo:rerun-if-changed={}", dist.display());
    let dist = dist.canonicalize().unwrap_or_else(|_| {
        panic!(
            "{} is missing: build the web UI first (bun run build)",
            dist.display()
        )
    });
    let mut files = Vec::new();
    collect(&dist, &dist, &mut files);
    files.sort();
    assert!(
        files.iter().any(|(path, _)| path == "/index.html"),
        "{} has no index.html: build the web UI first (bun run build)",
        dist.display()
    );
    let mut table = String::from("pub(crate) static ASSETS: &[Asset] = &[\n");
    for (path, file) in &files {
        table.push_str(&format!(
            "    Asset {{ path: {path:?}, kind: {kind:?}, body: include_bytes!({file:?}) }},\n",
            kind = kind(path),
            file = file.display().to_string(),
        ));
    }
    table.push_str("];\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("out dir")).join("web_assets.rs");
    fs::write(out, table).expect("write the asset table");
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .expect("read ui/dist")
        .map(|entry| entry.expect("read ui/dist entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect(root, &path, files);
            continue;
        }
        let relative = path.strip_prefix(root).expect("file under ui/dist");
        let url = relative
            .components()
            .map(|part| part.as_os_str().to_str().expect("UTF-8 asset name"))
            .collect::<Vec<_>>()
            .join("/");
        files.push((format!("/{url}"), path));
    }
}

fn kind(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
