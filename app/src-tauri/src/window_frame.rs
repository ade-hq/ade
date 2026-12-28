//! The desktop window's own frame (ADE-19). On Linux the window has no system title bar: ADE's top
//! bar is the header, and its buttons and drags reach the window through Tauri's window API here.
//! Resizing needs no code: for an undecorated resizable window on Linux, tauri-runtime-wry 2.13
//! starts the compositor's resize from a 5 px inset at every edge and corner
//! (`undecorated_resizing.rs`, `attach_resize_handler`). On macOS (ADE-199) the top bar is the
//! header too, but the window keeps its frame: the title bar is hidden over the page, the traffic
//! lights stay the system's, and the header only drags and zooms the window through this file.
//!
//! The window also tells the interface the system locale before the page loads
//! (`ade_platform::interface_locale`), and the system's colour scheme then and on each change
//! (ADE-204). Where the system draws the frame, the page tells the window the theme the person
//! chose, and the frame takes it (ADE-608).

use ade_platform::{
    EDITOR_SUPPORTED, HeaderDoubleClick, OWN_WINDOW_FRAME, SchemeUnread, SystemScheme,
    TRAFFIC_LIGHTS, interface_locale, system_scheme,
};
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tauri::{
    AppHandle, Manager, Theme, WebviewWindow, WebviewWindowBuilder, webview::PageLoadEvent,
};

/// How long a busy WebView2 gets before the one more try. Its team advises to wait and try again,
/// without a time (WebView2Feedback #2065); the person sees no window meanwhile, so it is short.
const BUSY_WAIT: Duration = Duration::from_secs(3);
/// `HRESULT_FROM_WIN32(ERROR_BUSY)` as `windows::core::Error` prints it: the browser process of
/// WebView2's data folder is still closing. Only Windows has it. Tauri passes the error on whole,
/// in `Runtime(CreateWebview(..))`, but a crate that depends on `tauri` alone cannot name its type.
const BUSY: &str = "0x800700AA";
/// The waits before another try of a read of the system's scheme that got no answer. At login
/// adehq can open before the desktop's portal has started; half a minute covers that start. A
/// system that still says nothing is asked again when its scheme changes.
const SCHEME_WAITS: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
];

/// What the interface reads as `window.__ADE_DESKTOP__` (ui/src/desktop.ts).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopWindow {
    locale: Option<String>,
    own_frame: bool,
    editor_supported: bool,
    traffic_lights: bool,
    /// Absent where only the window's theme tells it, which exists once the window does, and where
    /// the system has not answered yet; the page's media query stands in until then.
    color_scheme: Option<SystemScheme>,
}

/// `open`, with one more try when ADE is opened again while its last window is still closing.
pub fn open_waiting(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    once_more_if_busy(|| open(app), std::thread::sleep)
}

/// A failed try leaves nothing behind: Tauri registers the window and its label on success alone.
fn once_more_if_busy(
    mut open: impl FnMut() -> Result<(), Box<dyn Error>>,
    wait: impl FnOnce(Duration),
) -> Result<(), Box<dyn Error>> {
    match open() {
        Err(error) if error.to_string().contains(BUSY) => {
            wait(BUSY_WAIT);
            open()
        }
        result => result,
    }
}

/// Opens the window `tauri.conf.json` describes there with `create: false`: with the system frame
/// this OS keeps (`ade_platform::system_window_frame!`), and with the desktop facts the interface
/// reads first.
fn open(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    let config = app
        .config()
        .app
        .windows
        .first()
        .ok_or("tauri.conf.json describes no window")?;
    let mut config = config.clone();
    // The compositor can choose the startup output before the window has a
    // monitor. With no requested position, keep the window within every
    // work area the runtime reports.
    for monitor in app.available_monitors().unwrap_or_default() {
        let area = monitor.work_area().size;
        fit_to_work_area(&mut config, area.width, area.height, monitor.scale_factor());
    }
    let facts = DesktopWindow {
        locale: interface_locale(),
        own_frame: OWN_WINDOW_FRAME,
        editor_supported: EDITOR_SUPPORTED,
        traffic_lights: TRAFFIC_LIGHTS,
        color_scheme: tauri::async_runtime::block_on(system_scheme())
            .ok()
            .flatten(),
    };
    let script = format!(
        "Object.defineProperty(window, \"__ADE_DESKTOP__\", {{ value: Object.freeze({}) }});",
        serde_json::to_string(&facts)?
    );
    // The terminal pastes and copies from script here (ADE-459): WebKitGTK has no Ctrl+Shift+V
    // outside a Latin layout. This window shows only the bundled interface; the consoles with
    // vendor pages build their own windows and do not get this.
    let builder = WebviewWindowBuilder::from_config(app, &config)?
        .initialization_script(script)
        .enable_clipboard_access()
        .on_page_load(|window, payload| {
            if matches!(payload.event(), PageLoadEvent::Finished) {
                tell_scheme(window.app_handle());
            }
        });
    ade_platform::system_window_frame!(builder).build()?;
    Ok(())
}

fn fit_to_work_area(
    config: &mut tauri::utils::config::WindowConfig,
    width: u32,
    height: u32,
    scale: f64,
) {
    if width == 0 || height == 0 || !scale.is_finite() || scale <= 0.0 {
        return;
    }
    let width = (f64::from(width) / scale).floor().max(1.0);
    let height = (f64::from(height) / scale).floor().max(1.0);
    config.min_width = config.min_width.map(|limit| limit.min(width));
    config.min_height = config.min_height.map(|limit| limit.min(height));
    config.width = config.width.min(width);
    config.height = config.height.min(height);
}

/// The reads of the system's scheme, numbered as they begin: the answer of an older one never
/// replaces the answer of a newer one.
#[derive(Default)]
pub struct SchemeReads(Mutex<Reads>);

#[derive(Default)]
struct Reads {
    begun: u64,
    /// The last read that has told its answer, or that a choice of the theme has made void.
    told: u64,
    /// The person chose the window's theme. The window then answers with that choice and not with
    /// the system's theme (tao 0.38: `current_theme` on Windows and on macOS), so none is read.
    chosen: bool,
}

impl SchemeReads {
    fn reads(&self) -> MutexGuard<'_, Reads> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new read; none while the person's choice stands in for the system's theme.
    fn begin(&self) -> Option<u64> {
        let mut reads = self.reads();
        if reads.chosen {
            return None;
        }
        reads.begun += 1;
        Some(reads.begun)
    }

    /// Another try of `read`; none once a later read has begun, which makes tries of its own.
    fn again(&self, read: u64) -> Option<u64> {
        let mut reads = self.reads();
        if reads.chosen || reads.begun != read {
            return None;
        }
        reads.begun += 1;
        Some(reads.begun)
    }

    /// Tells the answer of `read` unless a later one's is told. The lock is held meanwhile, so two
    /// answers reach the page in their order.
    fn tell(&self, read: u64, tell: impl FnOnce()) {
        let mut reads = self.reads();
        if read > reads.told {
            reads.told = read;
            tell();
        }
    }

    /// Notes whether the person chose the theme. A read under way may have asked the window on
    /// either side of the change, so it tells nothing.
    fn choose(&self, chosen: bool) {
        let mut reads = self.reads();
        reads.chosen = chosen;
        reads.told = reads.begun;
    }
}

/// The choice of «Тема» in «Настройки» (`ui/src/shell/themes.ts`).
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    Dark,
    Light,
    System,
}

/// Gives the frame that the system draws the chosen theme, or the system's own again. On Linux
/// the page draws the frame itself and does not ask.
#[tauri::command]
pub fn window_theme(window: WebviewWindow, choice: ThemeChoice) -> Result<(), String> {
    let theme = match choice {
        ThemeChoice::Dark => Some(Theme::Dark),
        ThemeChoice::Light => Some(Theme::Light),
        ThemeChoice::System => None,
    };
    let reads = window.state::<SchemeReads>();
    // Until the choice is off the window again, its theme is not the system's.
    reads.choose(true);
    window.set_theme(theme).map_err(|error| error.to_string())?;
    if theme.is_none() {
        reads.choose(false);
        // macOS sends no event for this change.
        tell_scheme(window.app_handle());
    }
    Ok(())
}

/// Tells the interface the system's colour scheme once the system answers;
/// `ui/src/shell/themes.ts` listens. Until then the page keeps what it has.
pub fn tell_scheme(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        read_scheme(
            &window.state::<SchemeReads>(),
            || scheme_now(&window),
            tokio::time::sleep,
            |scheme| show_scheme(&window, scheme),
        )
        .await;
    });
}

/// Reads until the system answers, at most once more after each of `SCHEME_WAITS`, and tells that
/// answer.
async fn read_scheme<R, W>(
    reads: &SchemeReads,
    mut read: impl FnMut() -> R,
    mut wait: impl FnMut(Duration) -> W,
    tell: impl FnOnce(SystemScheme),
) where
    R: Future<Output = Result<SystemScheme, SchemeUnread>>,
    W: Future<Output = ()>,
{
    let Some(mut number) = reads.begin() else {
        return;
    };
    let mut waits = SCHEME_WAITS.into_iter();
    loop {
        if let Ok(scheme) = read().await {
            reads.tell(number, || tell(scheme));
            return;
        }
        let Some(time) = waits.next() else {
            return;
        };
        wait(time).await;
        let Some(next) = reads.again(number) else {
            return;
        };
        number = next;
    }
}

/// What the platform reads, else the window's theme, which follows the system's setting.
async fn scheme_now(window: &WebviewWindow) -> Result<SystemScheme, SchemeUnread> {
    if let Some(scheme) = system_scheme().await? {
        return Ok(scheme);
    }
    match window.theme() {
        Ok(Theme::Dark) => Ok(SystemScheme::Dark),
        Ok(Theme::Light) => Ok(SystemScheme::Light),
        _ => Err(SchemeUnread),
    }
}

fn show_scheme(window: &WebviewWindow, scheme: SystemScheme) {
    let Ok(detail) = serde_json::to_string(&scheme) else {
        return;
    };
    // A window that closed meanwhile has no page to tell.
    let _ = window.eval(format!(
        "window.dispatchEvent(new CustomEvent(\"ade-color-scheme\", {{ detail: {detail} }}));"
    ));
}

/// Whether the main window is in full screen by macOS's notices, where the page keeps no room for
/// the traffic lights (ADE-633, `ui/src/shell/traffic-lights.ts`). False from the moment the way
/// out begins: Tauri's `is_fullscreen` says yes until its animation ends, and by then the window
/// with its lights has long been seen (545 ms after the page's new size on macOS 15).
#[derive(Default)]
pub struct FullScreen(AtomicBool);

/// Follows macOS's notices. The page asks at its new size on the way in; on the way out it is told
/// at once, before macOS shows the smaller window.
pub fn watch_full_screen(app: &AppHandle) {
    let app = app.clone();
    ade_platform::on_full_screen(move |native, enters| {
        let Some(window) = app.get_webview_window("main") else {
            return;
        };
        let ours = ade_platform::is_native_window!(window, native);
        if !ours {
            return;
        }
        window
            .state::<FullScreen>()
            .0
            .store(enters, Ordering::Relaxed);
        if !enters {
            // A window that closed meanwhile has no page to tell.
            let _ = window.eval("window.dispatchEvent(new Event(\"ade-full-screen-ends\"));");
        }
    });
}

/// Whether the page is in full screen. A way in that macOS broke off leaves no notice, but Tauri
/// then says no.
#[tauri::command]
pub fn window_full_screen(window: tauri::Window) -> Result<bool, String> {
    let entered = window.state::<FullScreen>().0.load(Ordering::Relaxed);
    let full = window.is_fullscreen().map_err(|error| error.to_string())?;
    Ok(entered && full)
}

/// What the header asks of its window.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindowAction {
    Minimize,
    ToggleMaximize,
    Close,
    /// A press on the header's empty space moved past the drag threshold: the compositor moves
    /// the window from here, so KDE's quick tiling and maximize at the top edge apply.
    Drag,
}

impl WindowAction {
    #[cfg(feature = "e2e")]
    fn name(self) -> &'static str {
        match self {
            Self::Minimize => "minimize",
            Self::ToggleMaximize => "toggle-maximize",
            Self::Close => "close",
            Self::Drag => "drag",
        }
    }
}

#[tauri::command]
pub fn window_action(window: tauri::Window, action: WindowAction) -> Result<(), String> {
    // The e2e build records an action once its window call returned Ok, so an arm that skips
    // the call records nothing.
    let called = |result: tauri::Result<()>| {
        #[cfg(feature = "e2e")]
        if result.is_ok() {
            crate::e2e::window_action(action.name());
        }
        result
    };
    match action {
        WindowAction::Minimize => called(window.minimize()),
        // On macOS only the header's double-click asks for this, and the person's choice in the
        // system decides what it does; elsewhere it always zooms.
        WindowAction::ToggleMaximize => match HeaderDoubleClick::chosen() {
            HeaderDoubleClick::Nothing => Ok(()),
            HeaderDoubleClick::Minimize => called(window.minimize()),
            HeaderDoubleClick::Zoom => match window.is_maximized() {
                Ok(true) => called(window.unmaximize()),
                Ok(false) => called(window.maximize()),
                Err(error) => Err(error),
            },
        },
        // Emits CloseRequested first, as the system frame's close button does.
        WindowAction::Close => called(window.close()),
        WindowAction::Drag => called(window.start_dragging()),
    }
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn window_limits_visible(window: tauri::Window) -> Result<bool, String> {
    let visible = window.is_visible().map_err(|error| error.to_string())?;
    let minimized = window.is_minimized().map_err(|error| error.to_string())?;
    Ok(visible && !minimized)
}

/// Whether the window is maximized: the middle button shows restore then.
#[tauri::command]
pub fn window_maximized(window: tauri::Window) -> Result<bool, String> {
    window.is_maximized().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::future::ready;
    use tokio::sync::oneshot;

    const BUSY_ERROR: &str = "runtime error: failed to create webview: WebView2 error: \
        WindowsError(Error { code: HRESULT(0x800700AA), message: \"in use\" })";
    const OTHER_ERROR: &str = "runtime error: failed to create webview: WebView2 error: \
        WindowsError(Error { code: HRESULT(0x80070005), message: \"denied\" })";

    fn window_config() -> tauri::utils::config::WindowConfig {
        tauri::utils::config::WindowConfig {
            width: 1200.0,
            height: 800.0,
            min_width: Some(800.0),
            min_height: Some(600.0),
            ..Default::default()
        }
    }

    #[test]
    fn a_large_or_unknown_work_area_keeps_the_window_sizes() {
        for (width, height, scale) in [(1920, 1080, 1.0), (0, 0, 1.0)] {
            let mut config = window_config();
            fit_to_work_area(&mut config, width, height, scale);
            assert_eq!(
                (config.min_width, config.min_height),
                (Some(800.0), Some(600.0))
            );
            assert_eq!((config.width, config.height), (1200.0, 800.0));
        }
    }

    #[test]
    fn a_scaled_work_area_caps_each_dimension_in_logical_pixels() {
        for (width, height, scale, expected) in [
            (1920, 1080, 2.0, (960.0_f64, 540.0_f64)),
            (1366, 768, 1.5, (910.0, 512.0)),
            (760, 700, 1.0, (760.0, 700.0)),
        ] {
            let mut config = window_config();
            fit_to_work_area(&mut config, width, height, scale);
            assert_eq!((config.width, config.height), expected);
            assert_eq!(config.min_width, Some(expected.0.min(800.0)));
            assert_eq!(config.min_height, Some(expected.1.min(600.0)));
        }
    }

    /// Opens a window whose tries end with `results`; returns the end, the tries and the waits.
    fn run(results: &[Result<(), &str>]) -> (Result<(), String>, usize, Vec<Duration>) {
        let mut tries = 0;
        let mut waits = Vec::new();
        let end = once_more_if_busy(
            || {
                tries += 1;
                results[tries - 1].map_err(Into::into)
            },
            |time| waits.push(time),
        );
        (end.map_err(|error| error.to_string()), tries, waits)
    }

    #[test]
    fn a_busy_web_view_gets_one_more_try_after_a_wait() {
        assert_eq!(
            run(&[Err(BUSY_ERROR), Ok(())]),
            (Ok(()), 2, vec![BUSY_WAIT])
        );
    }

    #[test]
    fn a_web_view_that_stays_busy_is_not_tried_a_third_time() {
        assert_eq!(
            run(&[Err(BUSY_ERROR), Err(BUSY_ERROR), Ok(())]),
            (Err(BUSY_ERROR.to_owned()), 2, vec![BUSY_WAIT])
        );
    }

    #[test]
    fn any_other_end_of_the_first_try_stands() {
        assert_eq!(run(&[Ok(())]), (Ok(()), 1, vec![]));
        assert_eq!(
            run(&[Err(OTHER_ERROR), Ok(())]),
            (Err(OTHER_ERROR.to_owned()), 1, vec![])
        );
    }

    /// What one reading of the scheme did: the reads made, the waits and what the page was told.
    #[derive(Default)]
    struct Told {
        reads: Cell<usize>,
        waits: RefCell<Vec<Duration>>,
        told: RefCell<Vec<SystemScheme>>,
    }

    impl Told {
        /// Reads a system that gives `answers` in turn.
        async fn read(&self, answers: &[Result<SystemScheme, SchemeUnread>]) {
            read_scheme(
                &SchemeReads::default(),
                || {
                    self.reads.set(self.reads.get() + 1);
                    ready(answers[self.reads.get() - 1])
                },
                |time| {
                    self.waits.borrow_mut().push(time);
                    ready(())
                },
                |scheme| self.told.borrow_mut().push(scheme),
            )
            .await;
        }
    }

    #[tokio::test]
    async fn a_read_without_an_answer_is_made_again_and_only_the_answer_is_told() {
        let system = Told::default();
        system
            .read(&[
                Err(SchemeUnread),
                Err(SchemeUnread),
                Ok(SystemScheme::Light),
            ])
            .await;
        assert_eq!(system.reads.get(), 3);
        assert_eq!(*system.waits.borrow(), SCHEME_WAITS[..2]);
        assert_eq!(*system.told.borrow(), [SystemScheme::Light]);
    }

    #[tokio::test]
    async fn a_system_that_never_answers_is_asked_a_limited_number_of_times() {
        let system = Told::default();
        system.read(&[Err(SchemeUnread); 20]).await;
        assert_eq!(system.reads.get(), SCHEME_WAITS.len() + 1);
        assert_eq!(*system.waits.borrow(), SCHEME_WAITS);
        assert!(system.told.borrow().is_empty());
    }

    #[tokio::test]
    async fn an_older_answer_does_not_replace_a_newer_one() {
        let reads = SchemeReads::default();
        let told = RefCell::new(Vec::new());
        let (answer, answered) = oneshot::channel();
        let mut answered = Some(answered);
        // Polled in order: the older read has begun and waits when the newer one begins.
        tokio::join!(
            biased;
            read_scheme(
                &reads,
                || {
                    let answered = answered.take().expect("one read");
                    async move { answered.await.expect("an answer") }
                },
                |_| ready(()),
                |scheme| told.borrow_mut().push(scheme),
            ),
            async {
                read_scheme(
                    &reads,
                    || ready(Ok(SystemScheme::Light)),
                    |_| ready(()),
                    |scheme| told.borrow_mut().push(scheme),
                )
                .await;
                answer.send(Ok(SystemScheme::Unstated)).unwrap();
            }
        );
        assert_eq!(*told.borrow(), [SystemScheme::Light]);
    }

    #[tokio::test]
    async fn a_chosen_theme_is_never_told_as_the_systems() {
        let reads = SchemeReads::default();
        let tries = Cell::new(0);
        let told = RefCell::new(Vec::new());
        let read = async |choose: bool| {
            read_scheme(
                &reads,
                || {
                    tries.set(tries.get() + 1);
                    if choose {
                        reads.choose(true);
                    }
                    ready(Ok(SystemScheme::Dark))
                },
                |_| ready(()),
                |scheme| told.borrow_mut().push(scheme),
            )
            .await;
        };
        // The choice comes while the window's theme is read.
        read(true).await;
        assert_eq!((tries.get(), told.borrow().len()), (1, 0));
        read(false).await;
        assert_eq!(tries.get(), 1, "nothing is read under a choice");
        reads.choose(false);
        read(false).await;
        assert_eq!(*told.borrow(), [SystemScheme::Dark]);
    }

    #[tokio::test]
    async fn a_read_that_waits_gives_way_to_a_later_one() {
        let reads = SchemeReads::default();
        let tries = Cell::new(0);
        let told = RefCell::new(Vec::new());
        read_scheme(
            &reads,
            || {
                tries.set(tries.get() + 1);
                ready(Err(SchemeUnread))
            },
            // A change of the system's scheme comes during the first wait.
            |_| {
                read_scheme(
                    &reads,
                    || ready(Ok(SystemScheme::Dark)),
                    |_| ready(()),
                    |scheme| told.borrow_mut().push(scheme),
                )
            },
            |scheme| told.borrow_mut().push(scheme),
        )
        .await;
        assert_eq!(tries.get(), 1);
        assert_eq!(*told.borrow(), [SystemScheme::Dark]);
    }
}
