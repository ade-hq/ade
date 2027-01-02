//! What the person reads when unattended recovery gave up on a role (recovery.md).

use std::{borrow::Cow, sync::Arc};

use super::{Asks, Language, Notifications, client_name};
use crate::{
    remote,
    supervisor::{Service, recovery_reason::FreshAfterBilling},
    wire::{
        accounts::Account,
        agents::{AccountClient, RecoveryChargeGroup, RecoverySuccessorCharges},
        terminals::SignedOut,
    },
};

pub(crate) fn unreadable_conversation(language: Language) -> &'static str {
    match language {
        Language::English => {
            "Not recovered: the previous conversation could not be read. Restart the agent with a new session."
        }
        Language::Russian => {
            "Не восстановлен: прежний разговор не удалось прочитать. Перезапустите агента с новой сессией."
        }
    }
}

fn fresh_after_billing_russian(outcome: FreshAfterBilling) -> &'static str {
    match outcome {
        FreshAfterBilling::WithContext => {
            "Прежний разговор не продолжен: не удалось подтвердить, что за него платит подписка. Начата новая сессия, контекст ей передан. Прежний сохранён."
        }
        FreshAfterBilling::WithoutContext => {
            "Прежний разговор не продолжен: не удалось подтвердить, что за него платит подписка. Начата новая сессия без контекста. Прежний сохранён."
        }
    }
}

impl Notifications {
    pub(crate) fn recovery_waiting_for_charges(
        &self,
        service: &Arc<Service>,
        account: &Account,
        count: usize,
        single: Option<(&str, &str)>,
        target: (&str, &str),
    ) {
        service.trace("notifications.recovery_waiting_for_charges");
        let language = Language::chosen(service);
        let program = client_name(account.client);
        let account = &account.label;
        let text = match language {
            Language::English => {
                let agents = if count == 1 { "agent" } else { "agents" };
                format!(
                    "{program} has not said for half an hour whether “{account}” has extra charges. adehq will ask again, or start the {agents} yourself."
                )
            }
            Language::Russian => {
                format!(
                    "{program} полчаса не отвечает, есть ли доплата на «{account}». adehq спросит ещё, или запустите сами."
                )
            }
        };
        self.recovery_waiting_for_account(service, (language, text), count, single, target);
    }

    pub(crate) fn recovery_waiting_for_reset(
        &self,
        service: &Arc<Service>,
        client: AccountClient,
        reader: bool,
        count: usize,
        single: Option<(&str, &str)>,
        target: (&str, &str),
    ) {
        service.trace("notifications.recovery_waiting_for_reset");
        let language = Language::chosen(service);
        let program = client_name(client);
        let text = match (language, reader) {
            (Language::English, true) => format!(
                "The {program} limit is used up and its reset time is unknown. Letters are waiting, and adehq keeps checking. You can also go on earlier, in the agent's tab."
            ),
            (Language::Russian, true) => format!(
                "Лимит {program} исчерпан, время сброса неизвестно. Письма ждут, adehq проверяет сам. Можно продолжить и раньше, во вкладке агента."
            ),
            (Language::English, false) => format!(
                "The {program} limit is used up and its reset time is unknown. Letters are waiting. Go on yourself, in the agent's tab."
            ),
            (Language::Russian, false) => format!(
                "Лимит {program} исчерпан, время сброса неизвестно. Письма ждут. Продолжите сами, во вкладке агента."
            ),
        };
        self.recovery_waiting_for_account(service, (language, text), count, single, target);
    }

    /// Letters or events wait for a client that has long not said who is signed in, or has said
    /// that nobody is signed in (accounts.md 1.7).
    pub(crate) fn silent_about_payer(
        &self,
        service: &Arc<Service>,
        account: &Account,
        signed_out: Option<SignedOut>,
        count: usize,
        single: Option<(&str, &str)>,
        target: (&str, &str),
    ) {
        let trace = match signed_out {
            None => "notifications.silent_about_payer",
            Some(_) => "notifications.signed_out_about_payer",
        };
        service.trace(trace);
        let language = Language::chosen(service);
        let program = client_name(account.client);
        let label = &account.label;
        let text = match (language, signed_out) {
            (Language::English, None) => format!(
                "{program} has not said for half an hour who is signed in to “{label}”. Letters are waiting, and adehq will ask again. You can also go on without an answer, in the agent's tab."
            ),
            (Language::Russian, None) => format!(
                "{program} полчаса не отвечает, кто вошёл в «{label}». Письма ждут, adehq спросит ещё. Можно продолжить и без ответа, во вкладке агента."
            ),
            (Language::English, Some(SignedOut::Nobody)) => {
                let agents = if count == 1 { "agent" } else { "agents" };
                format!(
                    "Nobody is signed in to “{label}”. Letters for the {agents} have waited for half an hour. Sign in, and adehq delivers them."
                )
            }
            (Language::Russian, Some(SignedOut::Nobody)) => {
                let agents = if count == 1 {
                    "агента"
                } else {
                    "агентов"
                };
                format!(
                    "В «{label}» никто не вошёл. Письма для {agents} ждут полчаса. Войдите в аккаунт, и adehq их передаст."
                )
            }
            (Language::English, Some(SignedOut::Expired)) => {
                let agents = if count == 1 { "agent" } else { "agents" };
                format!(
                    "The sign-in to “{label}” has expired. Letters for the {agents} have waited for half an hour. Sign in, and adehq delivers them."
                )
            }
            (Language::Russian, Some(SignedOut::Expired)) => {
                let agents = if count == 1 {
                    "агента"
                } else {
                    "агентов"
                };
                format!(
                    "Вход в «{label}» истёк. Письма для {agents} ждут полчаса. Войдите в аккаунт, и adehq их передаст."
                )
            }
        };
        self.recovery_waiting_for_account(service, (language, text), count, single, target);
    }

    fn recovery_waiting_for_account(
        &self,
        service: &Arc<Service>,
        (language, text): (Language, String),
        count: usize,
        single: Option<(&str, &str)>,
        (terminal, project): (&str, &str),
    ) {
        let title = match (single, language) {
            (Some((agent, project)), _) => format!("{agent}, {project}"),
            (None, Language::English) => format!("Agents waiting: {count}"),
            (None, Language::Russian) => format!("Агенты ждут: {count}"),
        };
        let (_, label) = Asks::TurnEnded.words(language);
        self.deliver_labelled(
            service,
            (title, text),
            service.remote.terminal_link(terminal, project),
            label,
            Some(remote::terminal_address(terminal, project)),
        );
    }

    pub(crate) fn recovery_replaced(
        &self,
        service: &Arc<Service>,
        (project, role): (Option<String>, Option<String>),
        outcome: FreshAfterBilling,
        link: Option<String>,
    ) {
        let language = Language::chosen(service);
        let (unnamed, text) = match language {
            Language::English => ("A role", outcome.english()),
            Language::Russian => ("Роль", fresh_after_billing_russian(outcome)),
        };
        let project = project.as_deref().unwrap_or("adehq");
        let role = role.as_deref().unwrap_or(unnamed);
        self.deliver(
            service,
            language,
            (format!("{role}, {project}"), text.into()),
            link,
        );
    }

    pub(crate) fn recovery_successor_charges(
        &self,
        service: &Arc<Service>,
        (project, role): (Option<String>, Option<String>),
        charges: &RecoverySuccessorCharges,
        link: Option<String>,
    ) {
        let language = Language::chosen(service);
        let unnamed = match language {
            Language::English => "A role",
            Language::Russian => "Роль",
        };
        let project = project.as_deref().unwrap_or("adehq");
        let role = role.as_deref().unwrap_or(unnamed);
        self.deliver(
            service,
            language,
            (
                format!("{role}, {project}"),
                successor_charge_words(charges, language),
            ),
            link,
        );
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
            _ if reason == Some("handover_transcript_unavailable") => (
                match language {
                    Language::English => "A role",
                    Language::Russian => "Роль",
                },
                unreadable_conversation(language).into(),
            ),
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

pub(crate) fn successor_charge_words(
    charges: &RecoverySuccessorCharges,
    language: Language,
) -> String {
    let possible = charge_names(&charges.possible, language);
    let unchecked = charge_names(&charges.unchecked, language);
    match language {
        Language::English => {
            let details = match (possible.is_empty(), unchecked.is_empty()) {
                (true, _) => {
                    format!("it was not checked whether {unchecked} can have extra charges")
                }
                (_, true) => format!("extra charges are possible on {possible}"),
                _ => format!(
                    "extra charges are possible on {possible} and were not checked on {unchecked}"
                ),
            };
            format!(
                "The agent was not restored: it could not be confirmed that a subscription pays for the previous conversation, and {details}. Start the agent yourself."
            )
        }
        Language::Russian => {
            let details = match (possible.is_empty(), unchecked.is_empty()) {
                (true, _) => format!("возможна ли доплата на {unchecked}, не проверено"),
                (_, true) => format!("на {possible} возможна доплата"),
                _ => format!("на {possible} возможна доплата, на {unchecked} она не проверена"),
            };
            format!(
                "Агент не восстановлен: не удалось подтвердить, что за прежний разговор платит подписка, а {details}. Запустите агента сами."
            )
        }
    }
}

fn charge_names(group: &RecoveryChargeGroup, language: Language) -> String {
    let names: Vec<_> = group
        .names
        .iter()
        .map(|name| match language {
            Language::English => format!("“{name}”"),
            Language::Russian => format!("«{name}»"),
        })
        .collect();
    let join = match language {
        Language::English => " and ",
        Language::Russian => " и ",
    };
    if group.more == 0 {
        return names.join(join);
    }
    let more = group.more;
    let more = match language {
        Language::English => format!("{more} more"),
        Language::Russian => format!("ещё {more}"),
    };
    format!("{}{join}{more}", names.join(", "))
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
        "no_resume_account" => (
            "no eligible account could resume the conversation",
            "ни один подходящий аккаунт не смог продолжить разговор",
        ),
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
        "handover_transcript_unavailable" => (
            "the previous conversation could not be read",
            "прежний разговор не удалось прочитать",
        ),
        "no_account" => ("the role has no account", "у роли нет аккаунта"),
        "account_policy" => (
            "the account is not allowed here",
            "аккаунт здесь не разрешён",
        ),
        "account_removed" => ("the account was removed", "аккаунт удалён"),
        "key_spending_off" => (
            "adehq cannot start agents on this key yet",
            "adehq пока не запускает агентов на этом ключе",
        ),
        "key_spending_restored" => (
            "spending on the key is off after a restore from a backup",
            "траты на ключе выключены после восстановления из копии",
        ),
        "key_spending_replaced" => (
            "spending on the key is off since the key was replaced",
            "траты на ключе выключены после замены ключа",
        ),
        "key_missing" => (
            "the key is missing on this device",
            "на этом устройстве нет ключа",
        ),
        "key_locked" => ("the key store is locked", "хранилище ключей закрыто"),
        "key_rejected" => ("the vendor rejected the key", "поставщик отклонил ключ"),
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
