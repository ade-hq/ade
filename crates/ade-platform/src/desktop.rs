//! What the desktop window takes from the OS (ADE-19, contract section 8).

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(crate) mod editors;

pub const EDITOR_SUPPORTED: bool = cfg!(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
));

#[derive(serde::Serialize)]
pub struct EditorOption {
    id: String,
    label: String,
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub use editors::{editor_options, open_editor};

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub fn editor_options() -> Vec<EditorOption> {
    Vec::new()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub fn open_editor(
    _id: &str,
    _command: Option<&str>,
    _folder: &std::path::Path,
) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(target_os = "linux")]
mod kwin;

#[cfg(target_os = "linux")]
pub use kwin::place_qwen_window;

#[cfg(not(target_os = "linux"))]
pub async fn place_qwen_window(_directory: &std::path::Path, _title: &str, _park: bool) -> bool {
    false
}

/// Whether the page's top bar is the desktop window's header, with no system title bar above it:
/// on Linux and macOS (platform.md 8). Windows (snap layouts) keeps the system title bar until its
/// own work.
pub const OWN_WINDOW_FRAME: bool = cfg!(any(target_os = "linux", target_os = "macos"));

/// Whether the system draws the window buttons in that header: on macOS (ADE-199) the window keeps
/// its frame, so the traffic lights, rounded corners, shadow and edge resizing stay the system's,
/// and only its title bar is hidden over the page. On Linux the window has no system frame and the
/// page draws the window buttons.
pub const TRAFFIC_LIGHTS: bool = cfg!(target_os = "macos");

/// Gives the desktop window builder the frame `OWN_WINDOW_FRAME` and `TRAFFIC_LIGHTS` describe. A
/// macro keeps the macOS-only Tauri methods out of other builds and keeps Tauri out of the core's
/// dependencies.
#[macro_export]
#[cfg(target_os = "macos")]
macro_rules! system_window_frame {
    ($builder:expr) => {
        // The traffic lights' inset from the window's top left corner centres them on the first
        // row of the header, whose start leaves them room (ui/src/shell/shell.css). The first
        // press on an inactive window reaches the page, so a move from the header starts on it
        // as from a system title bar (tauri#4316); the page lets a first press elsewhere only
        // activate the window (ui/src/shell/WindowControls.tsx, platform.md 8).
        $builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            .traffic_light_position(tauri::LogicalPosition::new(20.0, 21.0))
            .accept_first_mouse(true)
    };
}

/// No system frame on Linux: the page draws the whole header.
#[macro_export]
#[cfg(target_os = "linux")]
macro_rules! system_window_frame {
    ($builder:expr) => {
        $builder.decorations(false)
    };
}

/// The system title bar elsewhere.
#[macro_export]
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
macro_rules! system_window_frame {
    ($builder:expr) => {
        $builder.decorations(true)
    };
}

/// How the desktop WebView can persist each account in its own browser profile.
pub enum WebviewProfile {
    Directory,
    Identifier,
    Unsupported,
}

pub fn webview_profile() -> WebviewProfile {
    if !cfg!(target_os = "macos") {
        return WebviewProfile::Directory;
    }
    // WKWebView silently uses its default data store before macOS 14.
    let major = std::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|version| version.trim().split('.').next()?.parse::<u32>().ok());
    if major.is_some_and(|version| version >= 14) {
        WebviewProfile::Identifier
    } else {
        WebviewProfile::Unsupported
    }
}

/// Removes the desktop's named WKWebView profile or confirms it is already absent.
/// A macro keeps the platform-specific Tauri methods out of builds without them and
/// keeps Tauri out of the core's dependencies.
#[macro_export]
#[cfg(target_os = "macos")]
macro_rules! remove_wkwebview_profile {
    ($app:expr, $id:expr) => {{
        let (app, id) = ($app, $id);
        app.remove_profile(id).await.is_ok()
            || app
                .fetch_profile_identifiers()
                .await
                .is_ok_and(|profiles| !profiles.contains(&id))
    }};
}

/// Named WKWebView profiles can only be removed on macOS.
#[macro_export]
#[cfg(not(target_os = "macos"))]
macro_rules! remove_wkwebview_profile {
    ($app:expr, $id:expr) => {{
        let _ = ($app, $id);
        false
    }};
}

/// The locale the desktop window's page takes its language from, as a BCP 47 tag. On Linux,
/// WebKitGTK derives `navigator.language` from the web process's `LC_CTYPE` and falls back to
/// `en-US` when the C library lacks that locale (WebKit `Source/WTF/wtf/unix/LanguageUnix.cpp`),
/// so `LANGUAGE` and `LC_MESSAGES` never reach the page; this reads them as gettext does. `None`
/// elsewhere: WebView2 and WKWebView follow the system's language setting.
pub fn interface_locale() -> Option<String> {
    if cfg!(target_os = "linux") {
        crate::portable::locale::messages_locale(|name| std::env::var(name).ok())
    } else {
        None
    }
}

/// Show an owner notification via the running desktop session.
#[cfg(target_os = "linux")]
pub async fn desktop_notification(title: &str, body: &str, link: Option<&str>) -> bool {
    use std::{collections::HashMap, time::Duration};

    use zbus::Variant;

    fn escape(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }

    let result = tokio::time::timeout(Duration::from_secs(3), async {
        let bus = zbus::Connection::session().await?;
        let proxy = zbus::Proxy::new(
            &bus,
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
        )
        .await?;
        let capabilities: Vec<String> = proxy.call("GetCapabilities", &()).await?;
        let has = |name| capabilities.iter().any(|item| item == name);
        let mut body = if has("body-markup") {
            escape(body)
        } else {
            body.into()
        };
        if let Some(link) = link {
            body.push('\n');
            if has("body-markup") && has("body-hyperlinks") {
                body.push_str(&format!("<a href=\"{}\">Open terminal</a>", escape(link)));
            } else if has("body-markup") {
                body.push_str(&escape(link));
            } else {
                body.push_str(link);
            }
        }
        let actions: Vec<&str> = Vec::new();
        let hints: HashMap<&str, Variant<'_>> = HashMap::new();
        proxy
            .call::<_, _, u32>(
                "Notify",
                &("adehq", 0_u32, "", title, body, actions, hints, -1_i32),
            )
            .await
    })
    .await;
    result.is_ok_and(|result| result.is_ok())
}

#[cfg(not(target_os = "linux"))]
pub async fn desktop_notification(_title: &str, _body: &str, _link: Option<&str>) -> bool {
    false
}
