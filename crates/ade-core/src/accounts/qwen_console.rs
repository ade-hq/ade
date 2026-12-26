//! Display readings from the desktop's Qwen WebView. A console login is separate from
//! the CLI sign-in, so this never changes session quota evidence or the spend gates.

use std::{collections::HashMap, sync::Mutex};

use serde_json::json;

use super::{Result, get};
use crate::{
    ipc::{error, internal},
    supervisor::{Service, now, timestamp},
    usage::forecast,
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountLimitReading, AccountLimitWindow, LimitSource,
            LimitVerdict, QwenConsoleArgs, QwenConsoleReport,
        },
        common::ErrorCode,
        usage::UsageNoneWhy,
    },
};

const LEASE_MS: i64 = 90_000;
const HOUR_MS: i64 = 3_600_000;
pub(crate) const FRESH_MS: i64 = 70 * 60_000;
const MAX_AGE_MS: i64 = 2 * HOUR_MS;
const MAX_RESET_AHEAD_MS: i64 = 40 * 24 * HOUR_MS;

#[derive(Default)]
pub(crate) struct Readings(Mutex<HashMap<String, Entry>>);

struct Entry {
    report: QwenConsoleReport,
    deadline: i64,
    latest_month: Option<AccountLimitReading>,
    history: Vec<AccountLimitReading>,
}

pub(crate) enum Display {
    Missing(UsageNoneWhy),
    Month {
        reading: AccountLimitReading,
        history: Vec<AccountLimitReading>,
    },
}

fn month_reading(report: &QwenConsoleReport) -> Option<AccountLimitReading> {
    let QwenConsoleReport::Month {
        used_percent,
        resets_at_ms,
        read_at_ms,
    } = report
    else {
        return None;
    };
    Some(AccountLimitReading {
        codex_credits: None,
        codex_reset_grants: None,
        incomplete: false,
        source: LimitSource::QwenConsole,
        read_at: timestamp(*read_at_ms),
        verdict: LimitVerdict::Room,
        windows: vec![AccountLimitWindow {
            model: None,
            name: "month".into(),
            used_percent: Some(used_percent.clone()),
            resets_at: Some(timestamp(*resets_at_ms)),
            window_minutes: None,
            reached: used_percent.as_f64() == Some(100.0),
            read_at: None,
        }],
        set_aside: Vec::new(),
    })
}

impl Readings {
    fn update(&self, id: &str, report: &QwenConsoleReport, at: i64) -> bool {
        let mut entries = self.0.lock().expect("Qwen readings poisoned");
        entries.retain(|_, entry| entry.deadline > at - forecast::HISTORY_SPAN);
        if *report == QwenConsoleReport::Closed {
            return entries.remove(id).is_some_and(|entry| entry.deadline > at);
        }
        let entry = entries.entry(id.into()).or_insert_with(|| Entry {
            report: QwenConsoleReport::Closed,
            deadline: at,
            latest_month: None,
            history: Vec::new(),
        });
        let changed = entry.deadline <= at || entry.report != *report;
        entry.deadline = at + LEASE_MS;
        entry.report = report.clone();
        if let Some(reading) = month_reading(report) {
            if entry.latest_month.as_ref() != Some(&reading) {
                forecast::sample(&mut entry.history, entry.latest_month.as_ref(), &reading);
                entry.latest_month = Some(reading);
            }
        } else if matches!(
            report,
            QwenConsoleReport::SignIn | QwenConsoleReport::Unavailable
        ) {
            entry.history.clear();
            entry.latest_month = None;
        }
        changed
    }

    pub(crate) fn display(&self, id: &str, at: i64) -> (Display, Option<i64>) {
        use QwenConsoleReport as Report;
        use UsageNoneWhy as Why;

        let entries = self.0.lock().expect("Qwen readings poisoned");
        let Some(entry) = entries.get(id).filter(|entry| at < entry.deadline) else {
            return (Display::Missing(Why::QwenConsoleClosed), None);
        };
        let display = match &entry.report {
            Report::Closed => Display::Missing(Why::QwenConsoleClosed),
            Report::Loading => Display::Missing(Why::QwenConsoleLoading),
            Report::SignIn => Display::Missing(Why::QwenConsoleSignIn),
            Report::Unavailable => Display::Missing(Why::QwenConsoleUnavailable),
            Report::Month { .. } => match entry.latest_month.clone() {
                Some(reading) => Display::Month {
                    reading,
                    history: entry.history.clone(),
                },
                None => Display::Missing(Why::QwenConsoleUnavailable),
            },
        };
        (display, Some(entry.deadline))
    }
}

impl Service {
    pub(crate) fn report_qwen_console(&self, args: &QwenConsoleArgs) -> Result<()> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let store = handle.lock().expect("store poisoned");
        let row = get(&store, &args.account_id)?;
        if row.account.client != AccountClient::QwenCode
            || row.account.kind != AccountKind::Subscription
        {
            return Err(error(
                ErrorCode::InvalidArgument,
                "Expected a Qwen Code subscription",
                false,
                json!({"pointer": "/args/account_id"}),
            ));
        }
        let at = now();
        if let QwenConsoleReport::Month {
            used_percent,
            resets_at_ms,
            read_at_ms,
        } = &args.report
            && (!used_percent
                .as_f64()
                .is_some_and(|p| (0.0..=100.0).contains(&p))
                || !(at - MAX_AGE_MS..=at).contains(read_at_ms)
                || !(*read_at_ms + 1..=at + MAX_RESET_AHEAD_MS).contains(resets_at_ms))
        {
            return Err(error(
                ErrorCode::InvalidArgument,
                "Invalid monthly Qwen reading",
                false,
                json!({"pointer": "/args/report"}),
            ));
        }
        if self
            .accounts
            .limits
            .qwen_console
            .update(&args.account_id, &args.report, at)
        {
            self.publish_account(row, false);
        }
        Ok(())
    }
}
