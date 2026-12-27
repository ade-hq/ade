//! What the person reads when the core brought back the agents that were stopped with the window.

use std::sync::Arc;

use chrono::{DateTime, Local};

use super::{Language, Notifications, agent::client_name, stopped::russian_date};
use crate::{
    supervisor::Service,
    wire::session::{RestoreEntry, RestoreOutcome, UnavailableReason},
};

impl Notifications {
    pub(crate) fn window_restored(&self, service: &Arc<Service>, entries: &[RestoreEntry]) {
        let language = Language::chosen(service);
        let mut first_link = None;
        let mut counts = [0; 7];
        let text = entries
            .iter()
            .map(|entry| {
                let (index, state) = state(entry, language);
                counts[index] += 1;
                let mut line = format!("{}: {state}", entry.title);
                if !matches!(entry.outcome, RestoreOutcome::Removed)
                    && let Some(link) = service
                        .remote
                        .terminal_link(&entry.terminal_id, &entry.project_id)
                {
                    line.push('\n');
                    line.push_str(&link);
                    first_link.get_or_insert(link);
                }
                line
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.deliver(
            service,
            language,
            (summary(counts, language), text),
            first_link,
        );
    }
}

/// What became of one agent, and its place in the counts of the summary.
fn state(entry: &RestoreEntry, language: Language) -> (usize, String) {
    let (index, english, russian) = match &entry.outcome {
        RestoreOutcome::Continued => (0, "session resumed".into(), "сессия возобновлена".into()),
        RestoreOutcome::Interrupted => (
            1,
            "interrupted mid-turn; continue when ready".into(),
            "остановлен посреди работы, продолжите, когда нужно".into(),
        ),
        RestoreOutcome::WaitingLimit { resets_at } => {
            let account = entry
                .account_label
                .as_ref()
                .map_or_else(String::new, |account| format!(" ({account})"));
            let reset = resets_at
                .as_deref()
                .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
                .map(|at| at.with_timezone(&Local));
            let (at, russian_at) = reset.map_or_else(Default::default, |at| {
                (
                    at.format(" at %d %b %H:%M").to_string(),
                    format!(", {}", russian_date(&at)),
                )
            });
            (
                2,
                format!("waiting for the account limit to reset{account}{at}"),
                format!("ждёт сброса лимита{account}{russian_at}"),
            )
        }
        RestoreOutcome::StartedNew => {
            let client = client_name(entry.client);
            (
                3,
                format!(
                    "started a new session: adehq cannot resume sessions with this version of {client}"
                ),
                format!(
                    "начата новая сессия, adehq не поддерживает возобновление с этой версией {client}"
                ),
            )
        }
        RestoreOutcome::Removed => (
            4,
            "role or project removed".into(),
            "роль или проект удалены".into(),
        ),
        RestoreOutcome::Unavailable {
            reason: Some(UnavailableReason::Key),
        } => (
            6,
            "not started: an API key pays on this account".into(),
            "не запущен: на этом аккаунте платит ключ API".into(),
        ),
        RestoreOutcome::Unavailable {
            reason: Some(UnavailableReason::LimitsUnknown),
        } => {
            let name = entry.account_label.as_deref();
            (
                6,
                name.map_or_else(
                    || "not started: the account's limits are unknown".into(),
                    |name| format!("not started: the limits of “{name}” are unknown"),
                ),
                name.map_or_else(
                    || "не запущен: лимиты аккаунта неизвестны".into(),
                    |name| format!("не запущен: лимиты аккаунта «{name}» неизвестны"),
                ),
            )
        }
        RestoreOutcome::Unavailable {
            reason: Some(UnavailableReason::SignedOut),
        } => {
            let name = entry.account_label.as_deref();
            (
                6,
                name.map_or_else(
                    || "not started: the account is not signed in".into(),
                    |name| format!("not started: the account “{name}” is not signed in"),
                ),
                name.map_or_else(
                    || "не запущен: в аккаунте не выполнен вход".into(),
                    |name| format!("не запущен: в аккаунте «{name}» не выполнен вход"),
                ),
            )
        }
        RestoreOutcome::PayerHidden { .. } => {
            let name = entry.account_label.as_deref();
            (
                6,
                name.map_or_else(
                    || "not started: it is not known who pays".into(),
                    |name| format!("not started: it is not known who pays for “{name}”"),
                ),
                name.map_or_else(
                    || "не запущен: неизвестно, кто платит".into(),
                    |name| format!("не запущен: неизвестно, кто платит за «{name}»"),
                ),
            )
        }
        RestoreOutcome::Unavailable { reason: None } => (
            4,
            "could not restore the session".into(),
            "не удалось восстановить сессию".into(),
        ),
        RestoreOutcome::CheckingPayer => (
            5,
            "checking who pays: the plan or a key".into(),
            "проверяем, кто платит: подписка или ключ".into(),
        ),
        RestoreOutcome::PayerSilent => {
            let client = client_name(entry.client);
            (
                6,
                format!("not started: {client} did not say who pays"),
                format!("не запущен: {client} не ответил, кто платит"),
            )
        }
    };
    let text = match language {
        Language::English => english,
        Language::Russian => russian,
    };
    (index, text)
}

/// The window's own summary (`summaryCount` in ui/src/i18n).
fn summary(counts: [usize; 7], language: Language) -> String {
    let [
        resumed,
        interrupted,
        waiting,
        anew,
        skipped,
        checking,
        silent,
    ] = counts;
    let restored = resumed + interrupted + waiting + anew;
    if restored == 0 && checking + silent > 0 {
        return nobody_is_back([checking, silent, skipped], language);
    }
    let (total, parts) = match language {
        Language::English => (
            format!(
                "Restored {restored} {}",
                if restored == 1 { "agent" } else { "agents" }
            ),
            [
                format!("{resumed} resumed"),
                format!("{interrupted} interrupted"),
                format!("{waiting} waiting for a limit reset"),
                format!("{anew} started anew"),
                format!("{skipped} skipped"),
                format!("{checking} being checked"),
                format!("{silent} not started"),
            ],
        ),
        Language::Russian => {
            let verb =
                |count: usize, one, many| format!("{count} {}", russian(count, [one, many, many]));
            (
                format!(
                    "{} {restored} {}",
                    russian(restored, ["Восстановлен", "Восстановлено", "Восстановлено"]),
                    russian(restored, ["агент", "агента", "агентов"]),
                ),
                [
                    verb(resumed, "продолжает", "продолжают"),
                    verb(interrupted, "прерван", "прерваны"),
                    verb(waiting, "ждёт сброса лимита", "ждут сброса лимита"),
                    verb(anew, "начал заново", "начали заново"),
                    format!("пропущено {skipped}"),
                    verb(checking, "проверяется", "проверяются"),
                    verb(silent, "не запущен", "не запущены"),
                ],
            )
        }
    };
    let parts: Vec<_> = counts
        .into_iter()
        .zip(parts)
        .filter(|(count, _)| *count > 0)
        .map(|(_, part)| part)
        .collect();
    if parts.is_empty() {
        total
    } else {
        format!("{total}: {}", parts.join(", "))
    }
}

/// The summary while no agent is back and some of them still wait for who pays: it begins with that.
fn nobody_is_back([checking, silent, skipped]: [usize; 3], language: Language) -> String {
    let agents = |count: usize| match language {
        Language::English if count == 1 => "agent",
        Language::English => "agents",
        Language::Russian => russian(count, ["агент", "агента", "агентов"]),
    };
    let one = |count, one, many| russian(count, [one, many, many]);
    let mut parts = Vec::new();
    match (language, checking) {
        (Language::English, 0) => {
            parts.push(format!("Not started: {silent} {}", agents(silent)));
        }
        (Language::Russian, 0) => parts.push(format!(
            "{}: {silent} {}",
            one(silent, "Не запущен", "Не запущены"),
            agents(silent)
        )),
        (Language::English, _) => {
            parts.push(format!("Checking {checking} {}", agents(checking)));
            if silent > 0 {
                parts.push(format!("{silent} not started"));
            }
        }
        (Language::Russian, _) => {
            let whom = one(checking, "агента", "агентов");
            parts.push(format!("Проверяем {checking} {whom}"));
            if silent > 0 {
                parts.push(format!(
                    "{silent} {}",
                    one(silent, "не запущен", "не запущены")
                ));
            }
        }
    }
    if skipped > 0 {
        parts.push(match language {
            Language::English => format!("{skipped} skipped"),
            Language::Russian => format!("пропущено {skipped}"),
        });
    }
    parts.join(", ")
}

/// The form that a Russian word takes after `count`: 1 агент, 2 агента, 5 агентов.
fn russian(count: usize, [one, few, many]: [&'static str; 3]) -> &'static str {
    match (count % 10, count % 100) {
        (_, 11..=14) => many,
        (1, _) => one,
        (2..=4, _) => few,
        _ => many,
    }
}
