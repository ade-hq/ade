//! The owner's own client icons (core-ipc 14, ADE-23e). The repository ships neutral marks for
//! the clients whose vendors have not agreed to their artwork in a public build. On the owner's
//! machine the real icons sit in `<data>/client-icons/`, outside the repository. The core reads
//! that folder once at start and serves what it found through `account.client_icons`, so the
//! window and the paired phone show the same icons. A file that is missing, unreadable, too large
//! or not what its name says is skipped, and the UI keeps the mark it ships.

use std::{fs, io::Read, path::Path};

use base64::{Engine, engine::general_purpose::STANDARD};

use crate::wire::accounts::{ClientIcon, ClientIconId, IconMediaType};

/// The folder's name under the data directory.
pub(crate) const FOLDER: &str = "client-icons";
/// The largest file served, 256 KiB: seven icons stay well inside one frame (core-ipc 2.4).
pub(crate) const MAX_BYTES: u64 = 256 * 1024;

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// `<dir>/<client>.svg`, else `<dir>/<client>.png`, for each client in wire order. Never fails:
/// an absent folder serves nothing.
pub(crate) fn load(dir: &Path) -> Vec<ClientIcon> {
    ClientIconId::ALL
        .into_iter()
        .filter_map(|client| {
            [("svg", IconMediaType::Svg), ("png", IconMediaType::Png)]
                .into_iter()
                .find_map(|(extension, media_type)| {
                    let bytes = read_bounded(&dir.join(format!("{}.{extension}", client.stem())))?;
                    usable(&bytes, media_type).then(|| ClientIcon {
                        client,
                        media_type,
                        data: STANDARD.encode(&bytes),
                    })
                })
        })
        .collect()
}

/// The file's bytes, or None when it cannot be read as a regular file of 1 to `MAX_BYTES` bytes.
fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty() && bytes.len() as u64 <= MAX_BYTES).then_some(bytes)
}

/// A cheap check that the file is what its extension says, so a renamed file shows the shipped
/// mark instead of a broken image. The UI draws it through an img element, where an SVG runs no
/// script.
fn usable(bytes: &[u8], media_type: IconMediaType) -> bool {
    match media_type {
        IconMediaType::Png => bytes.starts_with(PNG_SIGNATURE),
        IconMediaType::Svg => std::str::from_utf8(bytes).is_ok_and(|text| text.contains("<svg")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/></svg>"#;

    fn png() -> Vec<u8> {
        [PNG_SIGNATURE, &b"fixture"[..]].concat()
    }

    fn icon(client: ClientIconId, media_type: IconMediaType, bytes: &[u8]) -> ClientIcon {
        ClientIcon {
            client,
            media_type,
            data: STANDARD.encode(bytes),
        }
    }

    #[test]
    fn serves_present_icons_and_skips_absent_or_unreadable_ones() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        // Present: served byte for byte.
        fs::write(path("codex.svg"), SVG).unwrap();
        fs::write(path("gemini_cli.png"), png()).unwrap();
        // Unreadable as a file: a folder in its place.
        fs::create_dir(path("claude_code.svg")).unwrap();
        // Too large by one byte.
        let mut large = SVG.to_vec();
        large.resize(MAX_BYTES as usize + 1, b' ');
        fs::write(path("qwen_code.svg"), large).unwrap();
        // Not what its name says, and empty.
        fs::write(path("cursor.png"), SVG).unwrap();
        fs::write(path("copilot_cli.svg"), b"").unwrap();
        // antigravity: absent.

        assert_eq!(
            load(dir.path()),
            [
                icon(ClientIconId::Codex, IconMediaType::Svg, SVG),
                icon(ClientIconId::GeminiCli, IconMediaType::Png, &png()),
            ]
        );
    }

    #[test]
    fn svg_comes_first_and_an_unusable_svg_leaves_the_png() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::write(path("codex.svg"), SVG).unwrap();
        fs::write(path("codex.png"), png()).unwrap();
        fs::write(path("antigravity.svg"), b"not an image").unwrap();
        fs::write(path("antigravity.png"), png()).unwrap();
        // The largest file that is still served.
        let mut largest = SVG.to_vec();
        largest.resize(MAX_BYTES as usize, b' ');
        fs::write(path("cursor.svg"), &largest).unwrap();

        assert_eq!(
            load(dir.path()),
            [
                icon(ClientIconId::Codex, IconMediaType::Svg, SVG),
                icon(ClientIconId::Antigravity, IconMediaType::Png, &png()),
                icon(ClientIconId::Cursor, IconMediaType::Svg, &largest),
            ]
        );
    }

    #[test]
    fn an_absent_folder_serves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(&dir.path().join(FOLDER)).is_empty());
    }

    #[test]
    fn the_size_limit_matches_the_schema() {
        // The schema's data limit (common.schema.json, ClientIcon) is base64 of MAX_BYTES.
        assert_eq!(MAX_BYTES.div_ceil(3) * 4, 349_528);
    }
}
