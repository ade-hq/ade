//! What the desktop window takes from the OS (ADE-19, contract section 8).

/// Whether the desktop window draws its own header instead of the system title bar: on Linux.
/// Windows (snap layouts) and macOS (traffic lights) keep the system frame until their own work.
pub const OWN_WINDOW_FRAME: bool = cfg!(target_os = "linux");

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
