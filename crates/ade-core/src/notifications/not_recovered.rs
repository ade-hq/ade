//! What the person reads when unattended recovery gave up on a role (recovery.md).

use std::{borrow::Cow, sync::Arc};

use super::{Language, Notifications, client_name};
use crate::{supervisor::Service, wire::agents::AccountClient};

impl Notifications {
    pub(crate) fn recovery_waiting_for_charges(
        &self,
        service: &Arc<Service>,
        account: String,
        client: AccountClient,
        link: Option<String>,
    ) {
        service.trace("notifications.recovery_waiting_for_charges");
        let language = Language::chosen(service);
        let program = client_name(client);
        let text = match language {
            Language::English => {
                format!("The agent comes back once {program} says whether there are extra charges.")
            }
            Language::Russian => {
                format!("Агент вернётся, когда {program} ответит, есть ли доплата.")
            }
        };
        self.deliver(service, language, (account, text), link);
    }

    /// The names are `None` where the record cannot be read. The link opens the role's tab.
    pub(crate) fn recovery_failed(
        &self,
        service: &Arc<Service>,
        (project, role): (Option<String>, Option<String>),
        reason: Option<&str>,
        client: Option<AccountClient>,
        link: Option<String>,
    ) {
        service.trace("notifications.recovery_failed");
        let language = Language::chosen(service);
        let why = reason
            .and_then(|code| words(code, language, client))
            .map_or_else(String::new, |why| format!(": {why}"));
        let missing_program = reason == Some("client_not_installed");
        let needs_new_session = matches!(reason, Some("not_resumable" | "unsupported_resume"));
        let (unnamed, text) = match language {
            Language::English if reason == Some("extra_charges_unchecked") => (
                "A role",
                format!("Not recovered{why}. Start the agent yourself."),
            ),
            Language::Russian if reason == Some("extra_charges_unchecked") => (
                "Роль",
                format!("Не восстановлен{why}. Запустите агента сами."),
            ),
            Language::English => (
                "A role",
                if missing_program {
                    let why = if client.is_some() {
                        why.as_str()
                    } else {
                        ": The agent program was not found on the computer"
                    };
                    format!("Not recovered{why}. Install it, then press Start.")
                } else if needs_new_session {
                    format!("Not recovered{why}. Restart the agent with a new session.")
                } else {
                    format!("Not recovered{why}. Resume it when ready.")
                },
            ),
            Language::Russian => (
                "Роль",
                if missing_program {
                    if client.is_some() {
                        format!("Не восстановлен{why}. Установите его и нажмите «Запустить».")
                    } else {
                        "Не восстановлен: Программа агента не найдена на компьютере. Установите её и нажмите «Запустить».".into()
                    }
                } else if needs_new_session {
                    format!("Не восстановлен{why}. Перезапустите агента с новой сессией.")
                } else {
                    format!("Не восстановлен{why}. Возобновите его, когда нужно.")
                },
            ),
        };
        let project = project.unwrap_or_else(|| "adehq".into());
        let role = role.unwrap_or_else(|| unnamed.into());
        self.deliver(
            service,
            language,
            (format!("{project} · {role}"), text),
            link,
        );
    }
}

/// The window's words for the codes that a failed recovery can have (`control.recovery.reasons` in
/// ui/src/i18n). `None` for any other: a recovery can also end with the code of an error.
pub(crate) fn words(
    code: &str,
    language: Language,
    client: Option<AccountClient>,
) -> Option<Cow<'static, str>> {
    if code == "client_not_installed" {
        return Some(match (language, client.map(client_name)) {
            (Language::English, Some(name)) => {
                format!("{name} was not found on the computer").into()
            }
            (Language::Russian, Some(name)) => format!("{name} не найден на компьютере").into(),
            (Language::English, None) => "the agent program was not found on the computer".into(),
            (Language::Russian, None) => "программа агента не найдена на компьютере".into(),
        });
    }
    let (english, russian) = match code {
        "attempts" => ("three attempts failed", "три попытки не удались"),
        "deadline" => ("eight days passed", "прошло восемь дней"),
        "no_evidence" => ("no limit reading for a day", "сутки нет данных о лимите"),
        "project_paused" => ("the project is paused", "проект на паузе"),
        "invalid_pick_policy" => (
            "the model selection rules cannot be read",
            "правила выбора моделей не читаются",
        ),
        "opencode_model_not_chosen" => (
            "no model is chosen for OpenCode",
            "для OpenCode не выбрана модель",
        ),
        "opencode_model_not_found" => (
            "OpenCode did not find the model",
            "OpenCode не нашёл модель",
        ),
        "opencode_model_not_confirmed" => (
            "OpenCode did not confirm the model",
            "OpenCode не подтвердил модель",
        ),
        "opencode_content_unreadable" => (
            "OpenCode's settings in the environment could not be read",
            "не прочитаны настройки OpenCode в переменной окружения",
        ),
        "crash_budget" => (
            "three crash recoveries today",
            "три восстановления после сбоя за сутки",
        ),
        "possible_survivors" => (
            "the old process may still run",
            "старый процесс может ещё работать",
        ),
        "session_open" => (
            "the conversation is open in a terminal",
            "разговор открыт в терминале",
        ),
        "unverified" => ("the session is not confirmed", "сессия не подтверждена"),
        "lease_held" => (
            "the session is still in use by another run",
            "сессия ещё занята другим запуском",
        ),
        "binding_changed" => ("the session changed", "сессия сменилась"),
        "not_resumable" => ("the session cannot be resumed", "сессию нельзя возобновить"),
        "unsupported_resume" => (
            "the agent program cannot resume this session",
            "программа агента не может возобновить эту сессию",
        ),
        "no_account" => ("the role has no account", "у роли нет аккаунта"),
        "account_policy" => (
            "the account is not allowed here",
            "аккаунт здесь не разрешён",
        ),
        "account_removed" => ("the account was removed", "аккаунт удалён"),
        "metered" => (
            "work on this account can cost money",
            "работа на этом аккаунте может стоить денег",
        ),
        "extra_charges_unchecked" => (
            "could not check whether there are extra charges",
            "не удалось проверить, возможна ли доплата",
        ),
        "sign_in" => ("the account needs a sign-in", "аккаунту нужен вход"),
        "checkout" => ("the worktree is gone", "рабочей копии больше нет"),
        "identity_mismatch" => ("another session answered", "ответила другая сессия"),
        "billing_route" => (
            "subscription billing could not be verified",
            "не удалось подтвердить оплату по подписке",
        ),
        "home" => (
            "the account's folder is not usable",
            "папка аккаунта недоступна",
        ),
        _ => return None,
    };
    Some(match language {
        Language::English => Cow::Borrowed(english),
        Language::Russian => Cow::Borrowed(russian),
    })
}
