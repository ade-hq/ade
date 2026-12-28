//! What the person reads when the core brought back the agents that were stopped with the window.

use std::sync::Arc;

use chrono::{DateTime, Local};

use super::{Language, Notifications, agent::client_name, stopped::russian_date};
use crate::{
    supervisor::Service,
    wire::session::{RestoreEntry, RestoreOutcome},
};

impl Notifications {
    pub(crate) fn window_restored(&self, service: &Arc<Service>, entries: &[RestoreEntry]) {
        let language = Language::chosen(service);
        let mut first_link = None;
        let mut counts = [0; 6];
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
        RestoreOutcome::LimitUnknown => {
            let account = entry
                .account_label
                .as_ref()
                .map_or_else(String::new, |account| format!(" ({account})"));
            (
                5,
                format!("could not check the limit{account}. Press Start to try again"),
                format!(
                    "не удалось узнать лимит{account}. Нажмите «Запустить», чтобы попробовать ещё раз"
                ),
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
        RestoreOutcome::Unavailable => (
            4,
            "could not restore the session".into(),
            "не удалось восстановить сессию".into(),
        ),
    };
    let text = match language {
        Language::English => english,
        Language::Russian => russian,
    };
    (index, text)
}

/// The window's own summary (`summaryCount` in ui/src/i18n).
fn summary(counts: [usize; 6], language: Language) -> String {
    let [resumed, interrupted, waiting, anew, skipped, unknown] = counts;
    // An agent that adehq could not start is not restored.
    let restored = resumed + interrupted + waiting + anew;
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
                format!("{unknown} not started: limit unknown"),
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
                    format!(
                        "{}: лимит неизвестен",
                        verb(unknown, "не запущен", "не запущены")
                    ),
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

/// The form that a Russian word takes after `count`: 1 агент, 2 агента, 5 агентов.
fn russian(count: usize, [one, few, many]: [&'static str; 3]) -> &'static str {
    match (count % 10, count % 100) {
        (_, 11..=14) => many,
        (1, _) => one,
        (2..=4, _) => few,
        _ => many,
    }
}
