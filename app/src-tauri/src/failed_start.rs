//! A start that ends before the window is open (ADE-480). An installed desktop has no console, so
//! the reason goes into `desktop.log` beside the core's log, and one system message names that
//! file. Three things end a start: an error of `main`, a panic on the main thread, and GTK's own
//! exit, which only Linux has.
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
use std::sync::{Arc, OnceLock};
use std::thread::{self, ThreadId};

use ade_platform::{Paths, PlatformConfig, native_paths, record_desktop_failure, system_language};

/// The first argument of the process that only shows the message; the log's path may follow.
pub const MESSAGE_FLAG: &str = "--start-failed";
/// Either one set to `1` keeps the message off the screen.
const SILENT: [&str; 2] = ["ADE_NO_START_MESSAGE", "ADE_SMOKE_TEST"];
/// What a panic of the main thread ends with anyway.
const FAILED: i32 = 101;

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
}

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
}
