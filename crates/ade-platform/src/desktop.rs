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

/// Where in a file an editor puts the caret. Both count from 1.
#[derive(Clone, Copy, serde::Deserialize)]
pub struct FilePlace {
    pub line: u32,
    pub column: Option<u32>,
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub use editors::{editor_options, editor_takes_line, open_editor, open_file};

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

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub fn open_file(
    _id: &str,
    _command: Option<&str>,
    _file: &std::path::Path,
    _place: Option<FilePlace>,
) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub fn editor_takes_line(_id: &str, _command: Option<&str>) -> bool {
    false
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

/// What a double-click on the header's empty space does to the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderDoubleClick {
    Zoom,
    Minimize,
    Nothing,
}

impl HeaderDoubleClick {
    /// What the person chose in macOS for a window's title bar (ADE-647). It is read at each call,
    /// so another choice counts from the next double-click.
    #[cfg(target_os = "macos")]
    pub fn chosen() -> Self {
        use objc2_foundation::{NSString, NSUserDefaults};
        let choice = NSUserDefaults::standardUserDefaults()
            .stringForKey(&NSString::from_str("AppleActionOnDoubleClick"));
        Self::from_setting(choice.map(|choice| choice.to_string()).as_deref())
    }

    /// Linux and Windows always zoom.
    #[cfg(not(target_os = "macos"))]
    pub fn chosen() -> Self {
        Self::Zoom
    }

    /// `Maximize`, the newer `Fill` and no choice at all zoom.
    #[cfg(any(target_os = "macos", test))]
    fn from_setting(choice: Option<&str>) -> Self {
        match choice {
            Some("Minimize") => Self::Minimize,
            Some("None") => Self::Nothing,
            _ => Self::Zoom,
        }
    }
}

/// Gives the desktop window builder the frame `OWN_WINDOW_FRAME` and `TRAFFIC_LIGHTS` describe. A
/// macro keeps the macOS-only Tauri methods out of other builds and keeps Tauri out of the core's
/// dependencies.
#[macro_export]
#[cfg(target_os = "macos")]
macro_rules! system_window_frame {
    ($builder:expr) => {
        // The traffic lights stand in the middle of the header's first row, 28 px from the top,
        // whose start leaves them room (ui/src/shell/shell.css). Their middle is 2 px below the
        // second number: measured in pictures of the window with 21, where it was at 23 px on
        // macOS 15 and on macOS 26. The first press on an inactive window reaches the page and
        // acts there as on an active window: from the header it starts a move as from a system
        // title bar (tauri#4316), and on a control it acts (platform.md 8).
        $builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            .traffic_light_position(tauri::LogicalPosition::new(20.0, 26.0))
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

/// Whether a window cannot open when the system names no version of its web view. Tauri tries
/// anyway on macOS, where the web view is part of the system.
pub const WEBVIEW_MUST_BE_FOUND: bool = cfg!(not(target_os = "macos"));

/// Whether the point of a file dragged onto the window comes in physical pixels. WebView2 gives
/// the client point of the screen; GTK and macOS give the web view's own units (wry 0.58.2,
/// `drag_drop.rs` of each system).
pub const DROP_POINT_PHYSICAL: bool = cfg!(windows);

/// Whether the app stays when its last window closes: on macOS, where the Dock opens the window
/// again and a quit is a request of its own.
pub const APP_OUTLIVES_WINDOW: bool = cfg!(target_os = "macos");

#[cfg(target_os = "macos")]
pub use crate::macos::on_quit_request;

/// Elsewhere the app ends with its window, and closing the window is the only way to end it.
#[cfg(not(target_os = "macos"))]
pub fn on_quit_request(
    _may_quit: impl Fn() -> bool + Send + Sync + 'static,
) -> Result<(), crate::PlatformError> {
    Ok(())
}

#[cfg(target_os = "macos")]
pub use crate::macos::on_full_screen;

/// Elsewhere no traffic lights stand over the page, so nobody needs to know.
#[cfg(not(target_os = "macos"))]
pub fn on_full_screen(_tell: impl Fn(*mut std::ffi::c_void, bool) + Clone + 'static) {}

/// Whether a Tauri window is the native one that `on_full_screen` names. A macro for the reason of
/// `remove_wkwebview_profile`. Runs on the main thread.
#[macro_export]
#[cfg(target_os = "macos")]
macro_rules! is_native_window {
    ($window:expr, $native:expr) => {
        $window.ns_window().is_ok_and(|own| own == $native)
    };
}

/// Elsewhere `on_full_screen` names none.
#[macro_export]
#[cfg(not(target_os = "macos"))]
macro_rules! is_native_window {
    ($window:expr, $native:expr) => {{
        let _ = (&$window, $native);
        false
    }};
}

/// A click on the app's Dock icon, as `Some(whether a window of the app is visible)`. A macro keeps
/// the event only macOS has out of other builds and Tauri out of the core's dependencies.
#[macro_export]
#[cfg(target_os = "macos")]
macro_rules! dock_click {
    ($event:expr) => {
        match $event {
            ::tauri::RunEvent::Reopen {
                has_visible_windows,
                ..
            } => Some(*has_visible_windows),
            _ => None,
        }
    };
}

/// Only macOS has a Dock.
#[macro_export]
#[cfg(not(target_os = "macos"))]
macro_rules! dock_click {
    ($event:expr) => {{
        let _ = $event;
        None::<bool>
    }};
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

/// The colour scheme the system states (ADE-204), as the interface reads it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SystemScheme {
    Dark,
    Light,
    /// The system states no preference.
    #[serde(rename = "none")]
    Unstated,
}

/// The system did not say its colour scheme this time, which is not "no preference": the next read
/// may be answered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SchemeUnread;

/// The colour scheme from the desktop portal. The window's own theme cannot tell "no preference"
/// from light on Linux: tao 0.38 reads the same setting and answers light for both. A desktop
/// without the portal states none. `None` elsewhere: Windows and macOS always state a scheme, and
/// the window's theme is it.
#[cfg(target_os = "linux")]
pub async fn system_scheme() -> Result<Option<SystemScheme>, SchemeUnread> {
    portal_scheme(zbus::connection::Builder::session())
        .await
        .map(Some)
}

#[cfg(not(target_os = "linux"))]
pub async fn system_scheme() -> Result<Option<SystemScheme>, SchemeUnread> {
    Ok(None)
}

#[cfg(target_os = "linux")]
async fn portal_scheme(bus: zbus::connection::Builder<'_>) -> Result<SystemScheme, SchemeUnread> {
    use std::time::Duration;

    use zbus::{OwnedVariant, Variant};

    // `Read` answers a variant inside a variant.
    fn number(value: &Variant<'_>) -> Option<u32> {
        match value {
            Variant::U32(number) => Some(*number),
            Variant::Variant(inner) => number(inner),
            _ => None,
        }
    }

    // The bus holds a call to a portal that is still starting, so at login the time can run out.
    let read = tokio::time::timeout(Duration::from_secs(1), async {
        let bus = bus.build().await?;
        let proxy = zbus::Proxy::new(
            &bus,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
        )
        .await?;
        proxy
            .call::<_, _, OwnedVariant>("Read", &("org.freedesktop.appearance", "color-scheme"))
            .await
    })
    .await
    .map_err(|_| SchemeUnread)?;
    match read {
        Ok(value) => Ok(match number(&value) {
            Some(1) => SystemScheme::Dark,
            Some(2) => SystemScheme::Light,
            _ => SystemScheme::Unstated,
        }),
        Err(error) if lacks_scheme(&error) => Ok(SystemScheme::Unstated),
        Err(_) => Err(SchemeUnread),
    }
}

/// Whether the error says that this desktop has no such setting. Any other error, a portal that
/// failed to start among them, says nothing about the setting.
#[cfg(target_os = "linux")]
fn lacks_scheme(error: &zbus::Error) -> bool {
    use zbus::{Error, fdo};

    match error {
        // No session bus.
        Error::Connection(error, _) => error.kind() == std::io::ErrorKind::NotFound,
        // No portal, or one without the settings.
        Error::FDO(error) => matches!(
            **error,
            fdo::Error::ServiceUnknown(_)
                | fdo::Error::UnknownObject(_)
                | fdo::Error::UnknownInterface(_)
                | fdo::Error::UnknownMethod(_)
        ),
        Error::MethodError(name, ..) => name.as_str() == "org.freedesktop.portal.Error.NotFound",
        _ => false,
    }
}

/// The system's interface language as a BCP 47 tag, where no page can tell it: on Linux
/// `interface_locale`, elsewhere the first of the languages the user chose in the system, which
/// WebView2 and WKWebView follow too.
pub fn system_language() -> Option<String> {
    #[cfg(target_os = "windows")]
    return crate::windows::message::language();
    #[cfg(target_os = "macos")]
    return crate::macos::locale::preferred_language();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    interface_locale()
}

#[cfg(all(target_os = "linux", feature = "window"))]
mod message;

#[cfg(all(target_os = "macos", feature = "window"))]
pub use crate::macos::message::system_message;
#[cfg(all(target_os = "windows", feature = "window"))]
pub use crate::windows::message::system_message;
#[cfg(all(target_os = "linux", feature = "window"))]
pub use message::{name_windows, on_toolkit_end, system_message};

/// Only GTK ends the process by itself; elsewhere a lost display is an error or a panic.
#[cfg(all(not(target_os = "linux"), feature = "window"))]
pub fn on_toolkit_end(_ended: impl Fn(&str) + Send + Sync + 'static) {}

/// Only a Linux desktop finds a window's icon by the window's name.
#[cfg(all(not(target_os = "linux"), feature = "window"))]
pub fn name_windows() {}

/// What a press on a notice opens: an address of ADE's interface, with the activation token the
/// desktop gave for that press.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opening {
    pub address: String,
    pub token: Option<String>,
}

/// The window's argument before the address it opens on.
const OPEN_FLAG: &str = "--open";
/// Where GTK 3 looks for the token of its start, on Wayland as on X11.
const TOKEN_ENV: &str = "DESKTOP_STARTUP_ID";

impl Opening {
    /// The address this process was started on, if any. Read before GTK starts: it takes the token
    /// out of the environment.
    pub fn from_process() -> Option<Self> {
        let token = std::env::var(TOKEN_ENV).ok();
        Self::from_args(std::env::args_os().skip(1), token)
    }

    fn from_args(
        mut args: impl Iterator<Item = std::ffi::OsString>,
        token: Option<String>,
    ) -> Option<Self> {
        if args.next()? != OPEN_FLAG {
            return None;
        }
        Some(Self {
            address: args.next()?.into_string().ok()?,
            token: token.filter(|token| !token.is_empty()),
        })
    }
}

#[cfg(target_os = "linux")]
mod notices;

#[cfg(target_os = "linux")]
pub use notices::{DesktopLink, desktop_notification};

#[cfg(target_os = "macos")]
pub use crate::macos::notices::{DesktopLink, desktop_notification};

/// Whether the window shows the number of rows that wait for the owner on its Dock icon
/// (platform.md 17.1).
pub const DOCK_BADGE: bool = cfg!(target_os = "macos");

/// The core's notices and the window they open: nothing here yet on Windows.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub struct DesktopLink;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
impl DesktopLink {
    pub(crate) fn new(_instance: Option<&str>) -> Self {
        Self
    }

    pub async fn notify(
        &self,
        _title: &str,
        _body: &str,
        _link: Option<&str>,
        _label: &str,
        _address: &str,
    ) -> bool {
        false
    }

    pub async fn serve_window(
        &self,
        _started_on: Option<&Opening>,
        _open: impl Fn(Opening) -> bool + Send + Sync + 'static,
    ) -> bool {
        false
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub async fn desktop_notification(_title: &str, _body: &str, _link: Option<(&str, &str)>) -> bool {
    false
}

/// Brings a Tauri window forward with the activation token of a press. A macro for the reason of
/// `remove_wkwebview_profile`: the core must not link GTK. Runs on the main thread. The desktop may
/// decline, so nothing depends on it.
#[macro_export]
#[cfg(target_os = "linux")]
macro_rules! raise_window {
    ($window:expr, $token:expr) => {{
        use $crate::gtk::prelude::*;
        let token: Option<String> = $token;
        if let Ok(window) = $window.gtk_window() {
            if let Some(token) = &token {
                window.set_startup_id(token);
            }
            // On Wayland the token has already asked. Presenting would ask again with a token of
            // GTK's own, which the compositor has no reason to accept.
            if token.is_none() || !window.display().backend().is_wayland() {
                window.deiconify();
                window.present();
            }
        }
    }};
}

/// Brings a Tauri window forward.
#[macro_export]
#[cfg(not(target_os = "linux"))]
macro_rules! raise_window {
    ($window:expr, $token:expr) => {{
        let _: Option<String> = $token;
        let _ = $window.unminimize();
        let _ = $window.set_focus();
    }};
}

#[cfg(test)]
mod tests {
    use super::{HeaderDoubleClick, Opening};

    #[test]
    fn a_double_click_on_the_header_follows_the_choice_in_macos() {
        let chosen = HeaderDoubleClick::from_setting;
        assert_eq!(chosen(Some("Minimize")), HeaderDoubleClick::Minimize);
        assert_eq!(chosen(Some("None")), HeaderDoubleClick::Nothing);
        for zooms in [None, Some("Maximize"), Some("Fill"), Some("")] {
            assert_eq!(chosen(zooms), HeaderDoubleClick::Zoom, "{zooms:?}");
        }
    }

    fn started(args: &[&str], token: Option<&str>) -> Option<Opening> {
        Opening::from_args(args.iter().map(Into::into), token.map(Into::into))
    }

    #[test]
    fn a_start_names_its_address_only_after_the_flag() {
        let address = "?section=overview&waiting=01a254bc";
        assert_eq!(
            started(&["--open", address], Some("token")),
            Some(Opening {
                address: address.into(),
                token: Some("token".into()),
            })
        );
        assert_eq!(
            started(&["--open", address], Some("")).unwrap().token,
            None,
            "an empty variable is no token"
        );
        assert_eq!(started(&["--open"], None), None);
        assert_eq!(started(&[address], None), None);
        assert_eq!(started(&[], Some("token")), None);
    }
}

/// The portal's setting, read over a session bus of the test's own.
#[cfg(all(test, target_os = "linux"))]
mod scheme_tests {
    use zbus::connection::Builder;
    use zbus::{Connection, OwnedVariant, Variant};

    use super::notices::tests::Bus;
    use super::{SchemeUnread, SystemScheme, portal_scheme};

    #[derive(Debug, zbus::DBusError)]
    #[zbus(prefix = "org.freedesktop.portal.Error")]
    enum PortalError {
        #[zbus(error)]
        ZBus(zbus::Error),
        Failed(String),
        NotFound(String),
    }

    /// What the portal does with a read of the colour scheme.
    enum Portal {
        States(u32),
        LacksIt,
        Fails,
        /// As while it starts: the call is taken and not answered.
        StaysSilent,
    }

    #[zbus::interface(name = "org.freedesktop.portal.Settings")]
    impl Portal {
        async fn read(&self, namespace: String, key: String) -> Result<OwnedVariant, PortalError> {
            let asked = (namespace.as_str(), key.as_str());
            if asked != ("org.freedesktop.appearance", "color-scheme") {
                return Err(PortalError::Failed("another setting".into()));
            }
            match self {
                Self::States(number) => {
                    let value = Variant::Variant(Box::new(Variant::U32(*number)));
                    Ok(OwnedVariant::try_from(value)?)
                }
                Self::LacksIt => Err(PortalError::NotFound("Requested setting not found".into())),
                Self::Fails => Err(PortalError::Failed("no backend".into())),
                Self::StaysSilent => std::future::pending().await,
            }
        }
    }

    async fn start(bus: &Bus, portal: Portal) -> Connection {
        Builder::address(bus.address.as_str())
            .serve_at("/org/freedesktop/portal/desktop", portal)
            .name("org.freedesktop.portal.Desktop")
            .build()
            .await
            .unwrap()
    }

    async fn read(portal: Portal) -> Result<SystemScheme, SchemeUnread> {
        let bus = Bus::start();
        let _portal = start(&bus, portal).await;
        portal_scheme(Builder::address(bus.address.as_str())).await
    }

    #[tokio::test]
    async fn the_portal_states_a_scheme_or_no_preference() {
        assert_eq!(read(Portal::States(1)).await, Ok(SystemScheme::Dark));
        assert_eq!(read(Portal::States(2)).await, Ok(SystemScheme::Light));
        assert_eq!(read(Portal::States(0)).await, Ok(SystemScheme::Unstated));
    }

    #[tokio::test]
    async fn a_desktop_without_the_setting_states_no_preference() {
        assert_eq!(read(Portal::LacksIt).await, Ok(SystemScheme::Unstated));
        let bus = Bus::start();
        assert_eq!(
            portal_scheme(Builder::address(bus.address.as_str())).await,
            Ok(SystemScheme::Unstated),
            "a bus without the portal"
        );
        assert_eq!(
            portal_scheme(Builder::address("unix:path=/nonexistent/bus")).await,
            Ok(SystemScheme::Unstated),
            "no bus"
        );
    }

    #[tokio::test]
    async fn a_portal_that_does_not_answer_states_nothing() {
        assert_eq!(read(Portal::StaysSilent).await, Err(SchemeUnread));
        assert_eq!(read(Portal::Fails).await, Err(SchemeUnread));
    }
}
