//! Sampling and projecting provider limit readings within one window cycle.

use serde_json::Number;

use crate::{
    supervisor::timestamp,
    wire::{
        accounts::{AccountLimitReading, AccountLimitWindow, parse_limit_timestamp},
        usage::{
            UsageForecast, UsageForecastBoundary as Boundary, UsageForecastEstimate,
            UsageForecastUncertainty as Uncertainty, UsageForecastVerdict as Verdict,
        },
    },
};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const SAMPLE_INTERVAL: i64 = 5 * MINUTE;
const MIN_SPAN: i64 = 30 * MINUTE;
pub(crate) const MAX_GAP: i64 = 2 * HOUR;
// Claude's usage reply can shift the same reset by several hundred ms.
pub(crate) const RESET_TOLERANCE_MS: u64 = 2_000;
pub(crate) const HISTORY_SPAN: i64 = 24 * HOUR;
const MAX_SAMPLES: usize = 512;

fn observed_at(reading: &AccountLimitReading) -> Option<i64> {
    parse_limit_timestamp(&reading.read_at)
}

fn percent(window: &AccountLimitWindow) -> Option<f64> {
    window
        .used_percent
        .as_ref()
        .and_then(Number::as_f64)
        .filter(|used| (0.0..=100.0).contains(used))
}

fn reset_at(window: &AccountLimitWindow) -> Option<i64> {
    window.resets_at.as_deref().and_then(parse_limit_timestamp)
}

fn boundary(
    older: &AccountLimitReading,
    newer: &AccountLimitReading,
    name: &str,
) -> Option<Boundary> {
    let window = |reading: &AccountLimitReading| {
        reading
            .windows
            .iter()
            .position(|window| window.name == name)
    };
    let (Some(old_at), Some(new_at)) = (observed_at(older), observed_at(newer)) else {
        return Some(Boundary::Gap);
    };
    let (Some(old), Some(new)) = (window(older), window(newer)) else {
        return Some(Boundary::Gap);
    };
    let (old, new) = (&older.windows[old], &newer.windows[new]);
    let old_reset = reset_at(old);
    let (old_percent, new_percent) = (percent(old), percent(new));
    let idle = old_percent == Some(0.0) && new_percent == Some(0.0) && !old.reached && !new.reached;
    let reset_changed = match (old_reset, reset_at(new)) {
        (Some(old), Some(new)) => !idle && old.abs_diff(new) > RESET_TOLERANCE_MS,
        (old, new) => old != new,
    };
    if reset_changed && old_reset.is_some_and(|end| end <= new_at) {
        return Some(Boundary::Reset);
    }
    if old_percent.is_some() != new_percent.is_some()
        || !(0..=MAX_GAP).contains(&new_at.saturating_sub(old_at))
    {
        return Some(Boundary::Gap);
    }
    (older.source != newer.source
        || old.model != new.model
        || old.window_minutes != new.window_minutes
        || reset_changed
        || old.reached != new.reached
        || old_percent
            .zip(new_percent)
            .is_some_and(|(old, new)| new < old))
    .then_some(Boundary::Discontinuity)
}

/// The measured use of a window since its current cycle began, oldest first and ending with
/// `reading`. Empty without a known reset, because nothing else tells one cycle from the next.
pub(crate) fn cycle(
    history: &[AccountLimitReading],
    reading: &AccountLimitReading,
    window: &AccountLimitWindow,
) -> Vec<(i64, f64)> {
    let (Some(at), Some(reset), Some(used)) =
        (observed_at(reading), reset_at(window), percent(window))
    else {
        return Vec::new();
    };
    let mut samples: Vec<_> = history
        .iter()
        .filter(|sample| sample.source == reading.source)
        .filter_map(|sample| {
            let time = observed_at(sample).filter(|time| *time < at)?;
            let older = sample
                .windows
                .iter()
                .find(|old| old.name == window.name && old.model == window.model)?;
            (reset_at(older)?.abs_diff(reset) <= RESET_TOLERANCE_MS)
                .then_some((time, percent(older)?))
        })
        .collect();
    samples.sort_by_key(|(time, _)| *time);
    samples.push((at, used));
    samples
}

/// The current reading remains in its original slot. Keep snapshots of earlier
/// readings and both sides of a break so downsampling cannot hide a reset or gap.
pub(crate) fn sample(
    history: &mut Vec<AccountLimitReading>,
    previous: Option<&AccountLimitReading>,
    current: &AccountLimitReading,
) {
    let Some(at) = observed_at(current) else {
        return;
    };
    history.retain(|reading| {
        observed_at(reading)
            .is_some_and(|time| (at.saturating_sub(HISTORY_SPAN)..at).contains(&time))
    });
    let last = history.last().and_then(observed_at);
    let broke = previous.is_some_and(|prev| {
        prev.windows
            .iter()
            .chain(&current.windows)
            .any(|window| boundary(prev, current, &window.name).is_some())
    });
    if let Some((prev, prev_at)) = previous.zip(previous.and_then(observed_at))
        && (at.saturating_sub(HISTORY_SPAN)..at).contains(&prev_at)
        && last.is_none_or(|last| last < prev_at)
        && (last.is_none() || broke)
    {
        history.push(prev.clone());
    }
    if broke || last.is_none_or(|last| at - last >= SAMPLE_INTERVAL) {
        history.push(current.clone());
    }
    if history.len() > MAX_SAMPLES {
        history.drain(..history.len() - MAX_SAMPLES);
    }
}

pub(super) fn project(
    history: &[AccountLimitReading],
    reading: &AccountLimitReading,
    window: &AccountLimitWindow,
    as_of: i64,
) -> UsageForecast {
    let mut result = UsageForecast {
        verdict: Verdict::NotEnoughData,
        boundary: None,
        estimate: None,
    };
    let (Some(at), Some(reset), Some(used)) =
        (observed_at(reading), reset_at(window), percent(window))
    else {
        return result;
    };
    if at > as_of || reset <= as_of || used >= 100.0 || window.reached {
        return result;
    }

    let mut adjacent = reading;
    let mut selected = (at, used);
    let mut intervals = 0;
    let mut slowest = f64::INFINITY;
    let mut fastest = 0.0_f64;
    for sample in history.iter().rev() {
        if observed_at(sample) == Some(at) {
            continue;
        }
        if let Some(boundary) = boundary(sample, adjacent, &window.name) {
            result.boundary = Some(boundary);
            break;
        }
        adjacent = sample;
        let Some((time, consumed)) = observed_at(sample).zip(
            sample
                .windows
                .iter()
                .find(|candidate| candidate.name == window.name)
                .and_then(percent),
        ) else {
            break;
        };
        if time < at.saturating_sub(HISTORY_SPAN) {
            break;
        }
        if selected.0 - time >= SAMPLE_INTERVAL {
            let rate = (selected.1 - consumed) / (selected.0 - time) as f64;
            slowest = slowest.min(rate);
            fastest = fastest.max(rate);
            intervals += 1;
            selected = (time, consumed);
        }
    }

    let span = at - selected.0;
    if intervals < 2 || span < MIN_SPAN {
        return result;
    }
    let per_ms = (used - selected.1) / span as f64;
    let remaining = 100.0 - used;
    let threshold = remaining / (reset - at) as f64;
    let runs_out = (per_ms > threshold)
        .then(|| at + (remaining / per_ms).ceil() as i64)
        .filter(|end| *end < reset);
    result.verdict = if runs_out.is_some() {
        Verdict::RunsOutBeforeReset
    } else {
        Verdict::LastsUntilReset
    };
    result.estimate = Some(UsageForecastEstimate {
        rate_pp_per_hour: Number::from_f64(per_ms * HOUR as f64).expect("finite quota rate"),
        sample_span_ms: span,
        runs_out_at: runs_out.map(timestamp),
        uncertainty: if slowest <= threshold && fastest > threshold {
            Uncertainty::Variable
        } else {
            Uncertainty::Approximate
        },
    });
    result
}
