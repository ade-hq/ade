//! Embeds the built web UI (`ui/dist`) for the LAN listener (core IPC §4.7), so the core always
//! serves the interface of its own build. `bun run build` makes `ui/dist`; the desktop window's
//! Tauri build needs the same directory.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("out dir"));
    speech_notice(&manifest.join("../../third-party/notices"), &out);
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
    fs::write(out.join("web_assets.rs"), table).expect("write the asset table");
}

fn speech_notice(notices: &Path, out: &Path) {
    let template = notices.join("speech-runtime.txt");
    println!("cargo:rerun-if-changed={}", template.display());
    let template = fs::read_to_string(template).expect("read the speech notice template");
    let mut bundled = Vec::new();
    for line in template.split_inclusive('\n') {
        if let Some(name) = line.strip_prefix("@include ") {
            let name = name.trim_end_matches(['\r', '\n']);
            assert!(
                name.strip_suffix(".txt").is_some_and(|stem| {
                    !stem.is_empty()
                        && stem.bytes().all(|byte| {
                            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                        })
                }),
                "invalid speech notice file name: {name}"
            );
            let path = notices.join("speech-runtime").join(name);
            println!("cargo:rerun-if-changed={}", path.display());
            let bytes = fs::read(&path).unwrap_or_else(|error| {
                panic!("read the pinned speech notice {}: {error}", path.display())
            });
            bundled.extend_from_slice(&bytes);
            if !bytes.ends_with(b"\n") {
                bundled.push(b'\n');
            }
        } else {
            bundled.extend_from_slice(line.as_bytes());
        }
    }
    fs::write(out.join("speech-runtime.txt"), bundled).expect("write the bundled speech notice");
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
