//! A start that ends before the window is open (ADE-480). An installed desktop has no console, so
//! the reason goes into `desktop.log` beside the core's log, and one system message names that
//! file. Three things end a start: an error of `main`, a panic on the main thread, and GTK's own
//! exit, which only Linux has. A start that hangs instead is given up after `PAGE_BOUND` (ADE-507).
//! The page adds why it cannot reach the core to the same file, for as long as the window is open.
//!
//! The message is shown by a second, short process of this same executable (`--start-failed`).
//! The failing one cannot always show it: its event loop may be in the middle of the callback that
//! failed, its GTK belongs to one thread, and its display connection may be the thing that broke.
//!
//! Nobody may be there to press the button: with `ADE_NO_START_MESSAGE=1` or `ADE_SMOKE_TEST=1`,
//! and in the e2e build, only the file is written.

use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::panic::{self, PanicHookInfo};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use ade_platform::{
    Paths, PlatformConfig, PlatformError, ProjectOpeningStep, native_paths, record_desktop_failure,
    record_project_opening_slow, system_language,
};

/// The first argument of the process that only shows the message; the log's path may follow.
pub const MESSAGE_FLAG: &str = "--start-failed";
/// Either one set to `1` keeps the message off the screen.
const SILENT: [&str; 2] = ["ADE_NO_START_MESSAGE", "ADE_SMOKE_TEST"];
/// What a panic of the main thread ends with anyway.
const FAILED: i32 = 101;
/// How long the page may take, from the start of this process, to report that it is in the window.
/// A healthy start needs nothing outside this program for that: the page and its files are inside
/// it, and it reports before it turns to the core, so no migration and no network is in this time,
/// only the start of the web view's own processes.
const PAGE_BOUND: Duration = Duration::from_secs(60);

struct Start {
    paths: Option<Arc<dyn Paths>>,
    main: ThreadId,
}

static START: OnceLock<Start> = OnceLock::new();
static OPENED: AtomicBool = AtomicBool::new(false);
static TOLD: AtomicBool = AtomicBool::new(false);

/// From now on a start that ends leaves its reason. Called once, on the main thread, before Tauri.
pub fn watch(config: PlatformConfig) {
    let start = Start {
        paths: native_paths(config).ok(),
        main: thread::current().id(),
    };
    if START.set(start).is_err() {
        return;
    }
    let _ = ade_platform::own_exe();
    let default = panic::take_hook();
    panic::set_hook(Box::new(move |panic| {
        default(panic);
        panicked(panic);
    }));
    ade_platform::on_toolkit_end(|words| {
        let log = save(words);
        if !OPENED.load(Ordering::Acquire) {
            tell(log);
        }
    });
    let _ = thread::Builder::new()
        .name("page-watch".into())
        .spawn(give_up_on_the_page);
}

/// Ends a start whose page never came: nothing in its empty window can say what is wrong.
fn give_up_on_the_page() {
    thread::sleep(PAGE_BOUND);
    // A start that failed by itself may have its message open now, waiting to be read.
    if OPENED.load(Ordering::Acquire) || TOLD.load(Ordering::Acquire) {
        return;
    }
    tell(save(&format!(
        "the window's page did not report that it is ready within {PAGE_BOUND:?}"
    )));
    // It may have come after all while the message was open.
    if !OPENED.load(Ordering::Acquire) {
        std::process::exit(FAILED);
    }
}

/// Why the page cannot reach the core. The page calls this once per change of the reason.
#[tauri::command(async)]
pub fn core_not_reached(webview: tauri::Webview, reason: String) {
    if webview.label() == "main"
        && let Some(paths) = START.get().and_then(|start| start.paths.as_ref())
    {
        let _ = record_core_reason(paths.as_ref(), &reason)
            .inspect_err(|error| print(&format!("adehq could not write its log: {error}")));
    }
}

fn record_core_reason(paths: &dyn Paths, reason: &str) -> Result<PathBuf, PlatformError> {
    record_desktop_failure(paths, &format!("the window has no core: {reason}"))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestOccupant {
    operation: String,
    count: u32,
    oldest_ms: u64,
}

fn operation_name(operation: &str) -> bool {
    operation.len() <= 64
        && operation.contains('.')
        && operation.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_')
        })
}

#[tauri::command(async)]
pub fn core_request_problem(
    webview: tauri::Webview,
    operation: String,
    kind: String,
    pending: u32,
    occupants: Option<Vec<RequestOccupant>>,
) {
    if webview.label() != "main"
        || !operation_name(&operation)
        || !matches!(
            kind.as_str(),
            "before_welcome"
                | "request_limit"
                | "request_pressure"
                | "request_id_in_use"
                | "request_frame"
                | "reply_handler"
                | "core_bye"
                | "untranslated_core_error"
        )
    {
        return;
    }
    if kind == "request_pressure" {
        let Some(occupants) = occupants else { return };
        if !(48..=64).contains(&pending)
            || occupants.len() > pending as usize
            || occupants
                .iter()
                .any(|entry| !operation_name(&entry.operation) || !(1..=64).contains(&entry.count))
            || occupants.iter().map(|entry| entry.count).sum::<u32>() != pending
        {
            return;
        }
        static LAST_PRESSURE: Mutex<Option<Instant>> = Mutex::new(None);
        let Ok(mut last) = LAST_PRESSURE.lock() else {
            return;
        };
        let now = Instant::now();
        if last.is_some_and(|last| now.duration_since(last) < Duration::from_secs(60)) {
            return;
        }
        *last = Some(now);
        let rows = occupants
            .iter()
            .map(|entry| {
                format!(
                    "{}={} oldest={}ms",
                    entry.operation, entry.count, entry.oldest_ms
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        save(&format!(
            "core request pressure (pending={pending}): {rows}"
        ));
        return;
    }
    save(&format!(
        "core request {operation}: {kind} (pending={pending})"
    ));
}

#[tauri::command(async)]
pub fn project_opening_slow(
    webview: tauri::Webview,
    step: ProjectOpeningStep,
    step_ms: u64,
    total_ms: u64,
) {
    let window = webview.window();
    if webview.label() == "main"
        && matches!(window.is_visible(), Ok(true))
        && matches!(window.is_minimized(), Ok(false))
        && let Some(paths) = START.get().and_then(|start| start.paths.as_ref())
    {
        let _ = record_project_opening_slow(paths.as_ref(), step, step_ms, total_ms);
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalRenderer {
    Dom,
    Webgl,
}

#[derive(serde::Deserialize)]
pub enum TerminalRepairResult {
    #[serde(rename = "repaired")]
    Repaired,
    #[serde(rename = "not repaired")]
    NotRepaired,
    #[serde(rename = "late size")]
    LateSize,
}

#[tauri::command(async)]
pub fn terminal_view_repair(
    webview: tauri::Webview,
    result: TerminalRepairResult,
    renderer: TerminalRenderer,
    old_cols: u16,
    new_cols: u16,
    elapsed_ms: u64,
) {
    if webview.label() != "main" {
        return;
    }
    save(&terminal_view_repair_line(
        result, renderer, old_cols, new_cols, elapsed_ms,
    ));
}

fn terminal_view_repair_line(
    result: TerminalRepairResult,
    renderer: TerminalRenderer,
    old_cols: u16,
    new_cols: u16,
    elapsed_ms: u64,
) -> String {
    let result = match result {
        TerminalRepairResult::Repaired => "repaired",
        TerminalRepairResult::NotRepaired => "not repaired",
        TerminalRepairResult::LateSize => "late size",
    };
    let renderer = match renderer {
        TerminalRenderer::Dom => "dom",
        TerminalRenderer::Webgl => "webgl",
    };
    format!(
        "terminal view {result} (renderer={renderer} old_cols={old_cols} new_cols={new_cols} elapsed_ms={elapsed_ms})"
    )
}

#[cfg(test)]
#[path = "failed_start/terminal_repair_tests.rs"]
mod terminal_repair_tests;

/// The page is in the window: from here a failure is no failed start.
pub fn opened() {
    OPENED.store(true, Ordering::Release);
}

/// Ends the start with the error and what caused it.
pub fn end(error: &(dyn Error + 'static)) -> ! {
    let reason = chain(error);
    let log = save(&reason);
    print(&format!("adehq could not start: {reason}"));
    tell(log);
    std::process::exit(FAILED)
}

fn panicked(panic: &PanicHookInfo<'_>) {
    let thread = thread::current();
    let name = thread.name().unwrap_or("unnamed");
    if OPENED.load(Ordering::Acquire) {
        // A panic's words can quote the text it stumbled over, and dialogues exist by now.
        if let Some(place) = panic.location() {
            save(&format!(
                "thread '{name}' panicked at {place} after the window opened"
            ));
        }
        return;
    }
    let log = save(&format!("thread '{name}' {panic}"));
    // Another thread's panic ends the start only through the main one, which then comes here too.
    if START.get().is_some_and(|start| start.main == thread.id()) {
        tell(log);
        std::process::exit(FAILED);
    }
}

/// The error and its causes, a line each. Many errors already repeat their cause.
fn chain(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        let words = error.to_string();
        if !text.contains(&words) {
            text.push_str("\ncaused by: ");
            text.push_str(&words);
        }
        cause = error.source();
    }
    text
}

fn save(reason: &str) -> Option<PathBuf> {
    let paths = START.get()?.paths.as_ref()?;
    record_desktop_failure(paths.as_ref(), reason)
        .inspect_err(|error| print(&format!("adehq could not write its log: {error}")))
        .ok()
}

/// `eprintln!` panics on a closed stderr, and that panic would take the place of the reason.
fn print(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// Shows the message once and waits until it is closed: a session that ends with this process
/// would take the message with it.
fn tell(log: Option<PathBuf>) {
    if TOLD.swap(true, Ordering::AcqRel) || silent(|name| std::env::var_os(name)) {
        return;
    }
    let Ok(program) = ade_platform::own_exe() else {
        return;
    };
    let _ = Command::new(program)
        .arg(MESSAGE_FLAG)
        .args(log)
        .stdin(Stdio::null())
        .status();
}

fn silent(variable: impl Fn(&str) -> Option<OsString>) -> bool {
    cfg!(feature = "e2e")
        || SILENT
            .iter()
            .any(|name| variable(name).as_deref() == Some(OsStr::new("1")))
}

/// The whole life of the second process. Without a screen it ends at once.
pub fn show_message(log: Option<OsString>) {
    let words = words(system_language().as_deref());
    let detail = match log {
        Some(log) => format!("{} {}", words.log, log.to_string_lossy()),
        None => words.no_log.to_owned(),
    };
    ade_platform::system_message("adehq", words.failed, &detail, words.close);
}

struct Words {
    failed: &'static str,
    log: &'static str,
    no_log: &'static str,
    close: &'static str,
}

/// The rule of `ui/src/strings.ts`: English for a language the interface does not have.
fn words(language: Option<&str>) -> Words {
    match language.and_then(|tag| tag.split('-').next()) {
        Some(base) if base.eq_ignore_ascii_case("ru") => Words {
            failed: "Не удалось запустить adehq.",
            log: "Причина записана в файл:",
            no_log: "Записать причину в журнал тоже не удалось.",
            close: "Закрыть",
        },
        _ => Words {
            failed: "adehq could not start.",
            log: "The reason is in this file:",
            no_log: "The reason could not be written to the log either.",
            close: "Close",
        },
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    #[test]
    fn the_message_speaks_the_systems_language_or_english() {
        for tag in ["ru", "ru-RU", "RU-ru"] {
            assert_eq!(words(Some(tag)).close, "Закрыть", "{tag}");
        }
        for tag in [None, Some("en-US"), Some("th-TH"), Some("rue"), Some("")] {
            assert_eq!(words(tag).close, "Close", "{tag:?}");
        }
    }

    #[derive(Debug)]
    struct Outer(io::Error);

    impl std::fmt::Display for Outer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("the window did not open")
        }
    }

    impl Error for Outer {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn a_reason_names_every_cause_once() {
        assert_eq!(
            chain(&Outer(io::Error::other("no web view"))),
            "the window did not open\ncaused by: no web view"
        );
        assert_eq!(
            chain(&Outer(io::Error::other("the window did not open"))),
            "the window did not open"
        );
    }

    #[test]
    #[cfg(not(feature = "e2e"))]
    fn either_switch_keeps_the_message_away() {
        let set = |wanted: &'static str, value: &'static str| {
            silent(move |name| (name == wanted).then(|| value.into()))
        };
        assert!(set("ADE_NO_START_MESSAGE", "1"));
        assert!(set("ADE_SMOKE_TEST", "1"));
        assert!(!set("ADE_NO_START_MESSAGE", "0"));
        assert!(!silent(|_| None));
    }
    #[test]
    fn the_reason_the_page_has_no_core_joins_the_same_file() {
        let root = std::env::temp_dir().join(format!("ade-no-core-log-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let paths = ade_platform::fake::test_paths(&root, "log").unwrap();
        record_desktop_failure(paths.as_ref(), "an earlier start").unwrap();
        let path = record_core_reason(
            paths.as_ref(),
            "no_answer: core_unreachable: connect to the core did not finish within 10s",
        )
        .unwrap();
        assert_eq!(path, paths.dirs().logs.join("desktop.log"));
        let text = std::fs::read_to_string(path).unwrap();
        let newest = text.trim_end().rsplit("\n\n").next().unwrap();
        let (heading, reason) = newest.split_once('\n').unwrap();
        assert!(heading.contains(&format!(" adehq {} ", ade_platform::build_id())));
        assert_eq!(
            reason,
            "  the window has no core: no_answer: core_unreachable: \
             connect to the core did not finish within 10s"
        );
        assert!(text.contains("  an earlier start\n"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
