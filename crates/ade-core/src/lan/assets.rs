//! The web UI the core was built with (`build.rs` embeds `ui/dist`).

use std::sync::OnceLock;

pub(crate) struct Asset {
    pub(crate) path: &'static str,
    pub(crate) kind: &'static str,
    pub(crate) body: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));

/// The marker the interface reads to pick the core over this listener (`ui/src/data/lan.ts`).
pub(crate) const MARKER: &str = r#"<meta name="ade-core" content="lan" />"#;

/// The asset at a request path: `/` is `index.html`, which carries the marker.
pub(crate) fn find(path: &str) -> Option<(&'static str, &'static [u8])> {
    let path = if path == "/" { "/index.html" } else { path };
    let asset = ASSETS.iter().find(|asset| asset.path == path)?;
    if asset.path == "/index.html" {
        return Some((asset.kind, index(asset.body)));
    }
    Some((asset.kind, asset.body))
}

fn index(body: &'static [u8]) -> &'static [u8] {
    static MARKED: OnceLock<Vec<u8>> = OnceLock::new();
    MARKED.get_or_init(|| {
        let text = String::from_utf8_lossy(body);
        let marked = match text.find("<head>") {
            Some(at) => {
                let end = at + "<head>".len();
                format!("{}\n    {MARKER}{}", &text[..end], &text[end..])
            }
            None => format!("{MARKER}\n{text}"),
        };
        marked.into_bytes()
    })
}
