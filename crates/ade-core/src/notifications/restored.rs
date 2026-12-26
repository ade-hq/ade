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
        let mut counts = [0; 5];
        // Agents of one project that stand for one reason on one account are told in one line.
        let mut groups: Vec<Vec<&RestoreEntry>> = Vec::new();
        for entry in entries {
            let same = |group: &&mut Vec<&RestoreEntry>| {
                let first = group[0];
                matches!(
                    entry.outcome,
                    RestoreOutcome::PaidKey | RestoreOutcome::SignInUnknown
                ) && first.outcome == entry.outcome
                    && first.project_id == entry.project_id
                    && first.account_label == entry.account_label
            };
            match groups.iter_mut().find(same) {
                Some(group) => group.push(entry),
                None => groups.push(vec![entry]),
            }
        }
        let text = groups
            .iter()
            .map(|group| {
                let entry = group[0];
                let (index, state) = state(entry, group.len() > 1, language);
                counts[index] += group.len();
                let titles: Vec<_> = group.iter().map(|one| one.title.as_str()).collect();
                let mut line = format!("{}: {state}", titles.join(", "));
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

/// What became of one agent, or of `many` alike, and its place in the counts of the summary.
fn state(entry: &RestoreEntry, many: bool, language: Language) -> (usize, String) {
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
        RestoreOutcome::PaidKey | RestoreOutcome::SignInUnknown => {
            let account = entry.account_label.as_deref().unwrap_or("?");
            let stands = if many {
                "не запущены"
            } else {
                "не запущен"
            };
            let (english, russian) = if entry.outcome == RestoreOutcome::PaidKey {
                (
                    format!(
                        "the account “{account}” is now signed in with a paid key. Work on it is \
                         paid for through that key."
                    ),
                    format!(
                        "в аккаунт «{account}» теперь вошли с платным ключом. Работа на нём \
                         оплачивается по этому ключу."
                    ),
                )
            } else {
                let client = client_name(entry.client);
                (
                    format!("{client} did not say who is signed in to the account “{account}”."),
                    format!("{client} не ответил, кто вошёл в аккаунт «{account}»."),
                )
            };
            (
                4,
                format!("not started: {english}"),
                format!("{stands}: {russian}"),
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
fn summary(counts: [usize; 5], language: Language) -> String {
    let [resumed, interrupted, waiting, anew, skipped] = counts;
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
