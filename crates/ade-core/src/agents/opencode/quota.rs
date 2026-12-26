//! Console budgets and OpenCode Go allowances are separate meters.

use serde::Deserialize;
use serde_json::{Number, Value};

use crate::{
    supervisor::timestamp,
    wire::accounts::{AccountLimitReading, AccountLimitWindow, LimitSource, LimitVerdict},
};

#[derive(Deserialize)]
struct ConsoleLimits {
    #[serde(default)]
    go: Option<GoLimits>,
    budgets: Vec<Budget>,
}

#[derive(Deserialize)]
struct GoLimits {
    rolling: Option<Meter>,
    weekly: Option<Meter>,
    monthly: Option<Meter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meter {
    percent: f64,
    limited: bool,
    resets_at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Budget {
    id: String,
    limit: f64,
    spent: f64,
    resets_at: i64,
    shared: bool,
}

/// What one answer of the usage route holds.
pub(crate) enum Answer {
    Windows(AccountLimitReading),
    /// `null` from a home with no Console workspace, or a workspace with neither a Go meter nor a
    /// budget: OpenCode reports no limits.
    NoWindows,
    /// Another shape, or limits that it names and that cannot be shown.
    Unread,
}

pub(crate) fn answer(data: Value, at: i64) -> Answer {
    if names_no_limit(&data) {
        Answer::NoWindows
    } else {
        read(data, at).map_or(Answer::Unread, Answer::Windows)
    }
}

fn names_no_limit(data: &Value) -> bool {
    data.is_null()
        || ConsoleLimits::deserialize(data).is_ok_and(|limits| {
            limits.budgets.is_empty()
                && limits.go.is_none_or(|go| {
                    matches!((go.rolling, go.weekly, go.monthly), (None, None, None))
                })
        })
}

pub(crate) fn read(data: Value, at: i64) -> Option<AccountLimitReading> {
    let data: ConsoleLimits = serde_json::from_value(data).ok()?;
    let mut windows = Vec::new();
    if let Some(go) = data.go {
        for (name, meter) in [
            ("OpenCode Go rolling", go.rolling),
            ("OpenCode Go weekly", go.weekly),
            ("OpenCode Go monthly", go.monthly),
        ] {
            if let Some(meter) =
                meter.filter(|meter| (0.0..=100.0).contains(&meter.percent) && meter.resets_at > at)
            {
                windows.push(AccountLimitWindow {
                    model: None,
                    name: name.into(),
                    used_percent: Number::from_f64(meter.percent),
                    resets_at: Some(timestamp(meter.resets_at)),
                    window_minutes: None,
                    reached: meter.limited,
                    read_at: None,
                });
            }
        }
    }
    for (index, budget) in data.budgets.into_iter().enumerate() {
        if budget.id.is_empty()
            || budget.limit <= 0.0
            || budget.spent < 0.0
            || budget.resets_at <= at
        {
            continue;
        }
        let percent = (100.0 * (budget.spent / budget.limit)).min(100.0);
        let unit = if budget.shared {
            "shared budget"
        } else {
            "budget"
        };
        windows.push(AccountLimitWindow {
            model: None,
            name: format!("OpenCode Console {unit} {}", index + 1),
            used_percent: Number::from_f64(percent),
            resets_at: Some(timestamp(budget.resets_at)),
            window_minutes: None,
            reached: budget.spent >= budget.limit,
            read_at: None,
        });
    }
    if windows.is_empty() {
        return None;
    }
    Some(AccountLimitReading {
        codex_credits: None,
        codex_reset_grants: None,
        incomplete: false,
        source: LimitSource::OpenCode2Console,
        read_at: timestamp(at),
        // The API describes one Console workspace. It cannot guarantee the
        // selected model has quota, especially for third-party integrations.
        verdict: LimitVerdict::Unknown,
        windows,
        set_aside: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_limits_keep_go_budget_and_unknown_coverage_distinct() {
        let data: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/opencode/v2/limits.json"
        ))
        .unwrap();
        let result = read(data.clone(), 1).unwrap();
        assert_eq!(result.verdict, LimitVerdict::Unknown);
        let rolling = &result.windows[0];
        assert_eq!(rolling.name, "OpenCode Go rolling");
        assert_eq!(
            rolling.used_percent.as_ref().and_then(Number::as_f64),
            Some(25.0)
        );
        assert!(!rolling.reached);
        assert_eq!(result.windows[1].name, "OpenCode Go weekly");
        assert!(result.windows[1].reached);
        assert_eq!(result.windows[2].name, "OpenCode Console shared budget 1");
        assert_eq!(read(data.clone(), 604_800_000).unwrap().windows.len(), 1);
        assert!(read(data, 2_592_000_000).is_none());
        assert!(read(Value::Null, 1).is_none());
    }
}
