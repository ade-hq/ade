//! Display readings from the desktop's Qwen WebView. A console login is separate from
//! the CLI sign-in, so this never changes session quota evidence or the spend gates.

use std::{collections::HashMap, sync::Mutex};

use serde_json::json;

use super::{Result, get};
use crate::{
    ipc::{error, internal},
    supervisor::{Service, now, timestamp},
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
pub(crate) struct Readings(Mutex<HashMap<String, (QwenConsoleReport, i64)>>);

pub(crate) enum Display {
    Missing(UsageNoneWhy),
    Month(AccountLimitReading),
}

impl Readings {
    fn update(&self, id: &str, report: &QwenConsoleReport, at: i64) -> bool {
        let mut entries = self.0.lock().expect("Qwen readings poisoned");
        entries.retain(|_, (_, deadline)| *deadline > at);
        if *report == QwenConsoleReport::Closed {
            return entries.remove(id).is_some();
        }
        let previous = entries.insert(id.into(), (report.clone(), at + LEASE_MS));
        previous.is_none_or(|(old, _)| old != *report)
    }

    pub(crate) fn display(&self, id: &str, at: i64) -> (Display, Option<i64>) {
        use QwenConsoleReport as Report;
        use UsageNoneWhy as Why;

        let entries = self.0.lock().expect("Qwen readings poisoned");
        let Some((report, deadline)) = entries.get(id).filter(|(_, until)| at < *until) else {
            return (Display::Missing(Why::QwenConsoleClosed), None);
        };
        let display = match report {
            Report::Closed => Display::Missing(Why::QwenConsoleClosed),
            Report::Loading => Display::Missing(Why::QwenConsoleLoading),
            Report::SignIn => Display::Missing(Why::QwenConsoleSignIn),
            Report::Unavailable => Display::Missing(Why::QwenConsoleUnavailable),
            Report::Month {
                used_percent,
                resets_at_ms,
                read_at_ms,
            } => Display::Month(AccountLimitReading {
                source: LimitSource::QwenConsole,
                read_at: timestamp(*read_at_ms),
                verdict: LimitVerdict::Room,
                windows: vec![AccountLimitWindow {
                    name: "month".into(),
                    used_percent: Some(used_percent.clone()),
                    resets_at: Some(timestamp(*resets_at_ms)),
                    window_minutes: None,
                    reached: used_percent.as_f64() == Some(100.0),
                }],
            }),
        };
        (display, Some(*deadline))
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
