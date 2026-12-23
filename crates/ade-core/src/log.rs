//! The core's log (logging.md, ADE-40): one text line per event on stderr, which the systemd user
//! unit hands to the journal and a detached core writes to `core.log`. The platform layer emits its
//! events into the same subscriber. Events carry ids, operation names, error codes and exit
//! statuses, never file contents, arguments, environment values, tokens or URLs (logging.md 3.2).

use std::io;

use serde::Serialize;
use serde_json::Value;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::{filter::Targets, fmt::MakeWriter, layer::SubscriberExt};

/// The variable that sets the level (logging.md 2.2).
pub const LEVEL_ENV: &str = "ADE_LOG";

/// HTTP client crates that stay at `warn` at every level: their debug lines can contain request
/// URLs, and a URL can carry a token (logging.md 2.3).
const QUIET_TARGETS: [&str; 4] = ["reqwest", "hyper", "hyper_util", "h2"];

/// The level `ADE_LOG` names, in any case; `None` for anything that is not a level.
pub fn parse_level(value: &str) -> Option<LevelFilter> {
    match value.trim().to_ascii_lowercase().as_str() {
        "off" => Some(LevelFilter::OFF),
        "error" => Some(LevelFilter::ERROR),
        "warn" => Some(LevelFilter::WARN),
        "info" => Some(LevelFilter::INFO),
        "debug" => Some(LevelFilter::DEBUG),
        "trace" => Some(LevelFilter::TRACE),
        _ => None,
    }
}

/// The subscriber the service installs, writing to `writer`; tests pass a buffer.
pub fn subscriber<W>(
    level: LevelFilter,
    writer: W,
) -> impl tracing::Subscriber + Send + Sync + 'static
where
    W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
{
    // `error` and `off` are already stricter than `warn` (logging.md 2.3).
    let quiet = if level == LevelFilter::OFF || level == LevelFilter::ERROR {
        level
    } else {
        LevelFilter::WARN
    };
    let targets = QUIET_TARGETS
        .into_iter()
        .fold(Targets::new().with_default(level), |targets, target| {
            targets.with_target(target, quiet)
        });
    let lines = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(writer);
    tracing_subscriber::registry().with(targets).with(lines)
}

/// Installs the stderr log of the service at the level `ADE_LOG` names, `info` by default
/// (logging.md 2.1, 2.2). A second call changes nothing.
pub fn init() {
    let value = std::env::var(LEVEL_ENV).ok();
    let named = value.as_deref().and_then(parse_level);
    let log = subscriber(named.unwrap_or(LevelFilter::INFO), io::stderr);
    if tracing::subscriber::set_global_default(log).is_err() {
        return;
    }
    if value.is_some() && named.is_none() {
        // The value itself stays out of the log (logging.md 3.2).
        tracing::warn!("{LEVEL_ENV} is not a level; the log uses info");
    }
}

/// A wire value as the log shows it: an enum's name bare, anything else as JSON (logging.md 3.1).
pub(crate) fn wire(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(text)) => text,
        Ok(other) => other.to_string(),
        Err(_) => String::new(),
    }
}
