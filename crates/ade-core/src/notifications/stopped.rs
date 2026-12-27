//! What the person reads when the core itself stops an agent (accounts.md 4.4).

use std::{fmt::Display, sync::Arc};

use chrono::{DateTime, Datelike, Local, TimeZone};

use super::{Language, Notifications, client_name};
use crate::{
    supervisor::Service,
    tasks::ended::AfterStop,
    wire::accounts::{AccountClient, ClientVersion, LimitGateKind},
};

/// Why the core stopped an agent.
pub(crate) enum Stopped<'a> {
    /// A bound of the account, and its percentage.
    Gate(LimitGateKind, u8, &'a str),
    /// The account left the project's plan; `None` when the person removed it from adehq.
    Removed(Option<&'a str>),
    /// The client stood at its limit, and the plan had no account for it.
    NoSuccessor,
    /// The same stop, which also ended a command of the agent's own.
    WithCommand(&'a Stopped<'a>),
    /// The same, where nothing waited for the command since one more turn could cost money.
    WithCommandAtCost(&'a Stopped<'a>),
    /// The same, where adehq could not check whether another turn was free.
    WithCommandWithUnknownCost(&'a Stopped<'a>),
}

/// What keeps an account from the agent until the person acts, with the account's name.
pub(crate) enum NotMoved<'a> {
    /// The client has named a key there.
    Key(AccountClient, Option<&'a str>),
    /// The installed version of Claude Code does not tell the limits.
    Version(ClientVersion, Option<&'a str>),
}

impl Notifications {
    /// Told once for each agent and account. Opens the agent's tab.
    pub(crate) fn not_moved(
        &self,
        service: &Arc<Service>,
        why: &NotMoved<'_>,
        (project, agent): (&str, &str),
        (terminal, project_id): (&str, &str),
    ) {
        service.trace(match why {
            NotMoved::Key(..) => "notifications.key_named",
            NotMoved::Version(..) => "notifications.client_version",
        });
        let language = Language::chosen(service);
        self.deliver(
            service,
            language,
            (format!("{project} · {agent}"), why.text(language)),
            service.remote.terminal_link(terminal, project_id),
        );
    }

    /// Told once, when the core has asked for the last time (accounts.md 5.3). Opens the agent's tab.
    pub(crate) fn sign_in_unanswered(
        &self,
        service: &Arc<Service>,
        client: AccountClient,
        (project, agent): (&str, &str),
        (terminal, project_id): (&str, &str),
    ) {
        service.trace("notifications.sign_in_unanswered");
        let language = Language::chosen(service);
        self.deliver(
            service,
            language,
            (format!("{project} · {agent}"), not_moved(client, language)),
            service.remote.terminal_link(terminal, project_id),
        );
    }

    /// Told once, when the core has looked for the last time at an account whose limits nobody knows
    /// (accounts.md 5.3). Opens the agent's tab.
    pub(crate) fn limits_unknown(
        &self,
        service: &Arc<Service>,
        account: Option<&str>,
        (project, agent): (&str, &str),
        (terminal, project_id): (&str, &str),
    ) {
        service.trace("notifications.limits_unknown");
        let language = Language::chosen(service);
        self.deliver(
            service,
            language,
            (
                format!("{project} · {agent}"),
                limits_unknown(account, language),
            ),
            service.remote.terminal_link(terminal, project_id),
        );
    }

    /// The notice opens the agent's tab.
    pub(super) fn agent_stopped(
        &self,
        service: &Arc<Service>,
        (project, agent): (&str, &str),
        (terminal, project_id): (&str, &str),
        why: &Stopped<'_>,
        after: &AfterStop,
    ) {
        let language = Language::chosen(service);
        let text = why.text(after, &Local::now(), language);
        self.deliver(
            service,
            language,
            (format!("{project} · {agent}"), text),
            service.remote.terminal_link(terminal, project_id),
        );
    }

    pub(crate) fn cut_turn_stopped(
        &self,
        service: &Arc<Service>,
        (project, role): (&str, &str),
        (terminal, project_id): (&str, &str),
        target: AccountClient,
    ) {
        let language = Language::chosen(service);
        let began = if target == AccountClient::Antigravity {
            "начала"
        } else {
            "начал"
        };
        let target = client_name(target);
        let claude = client_name(AccountClient::ClaudeCode);
        let text = match language {
            Language::English => format!(
                "{role} is not working: {target} did not begin work, and the {claude} session could not be brought back. Start the agent yourself."
            ),
            Language::Russian => format!(
                "{role} не работает: {target} не {began} работу, а сессию {claude} вернуть не удалось. Запустите агента сами."
            ),
        };
        service.trace("notifications.cut_turn_stopped");
        self.deliver(
            service,
            language,
            (format!("{project} · {role}"), text),
            service.remote.terminal_link(terminal, project_id),
        );
    }

    pub(crate) fn cut_turn_reset_failed(
        &self,
        service: &Arc<Service>,
        (project, role): (&str, &str),
        (terminal, project_id): (&str, &str),
    ) {
        let language = Language::chosen(service);
        let claude = client_name(AccountClient::ClaudeCode);
        let text = match language {
            Language::English => format!(
                "{role} could not continue after the {claude} limit reset. Start the agent yourself."
            ),
            Language::Russian => format!(
                "{role} не смог продолжить работу после сброса лимита {claude}. Запустите агента сами."
            ),
        };
        service.trace("notifications.cut_turn_reset_failed");
        self.deliver(
            service,
            language,
            (format!("{project} · {role}"), text),
            service.remote.terminal_link(terminal, project_id),
        );
    }
}

/// The questions to a silent client are over, and only the person brings the agent back.
pub(super) fn not_moved(client: AccountClient, language: Language) -> String {
    let program = client_name(client);
    match language {
        Language::English => format!(
            "The agent did not move to another account: {program} did not say who is signed in \
             there. Start the agent yourself."
        ),
        Language::Russian => format!(
            "Агент не перешёл на другой аккаунт: {program} не ответил, кто в него вошёл. \
             Запустите агента сами."
        ),
    }
}

/// Nobody knows the limits of the account that could take the agent, and only the person brings it
/// back. The agent's tab says the same.
pub(super) fn limits_unknown(account: Option<&str>, language: Language) -> String {
    match language {
        Language::English => format!(
            "adehq will not go on by itself: the limits of {} are unknown. Start the agent yourself.",
            account.map_or("another account".into(), |name| format!("“{name}”"))
        ),
        Language::Russian => format!(
            "adehq не продолжит сам: лимиты {} неизвестны. Запустите агента сами.",
            account.map_or("другого аккаунта".into(), |name| format!(
                "аккаунта «{name}»"
            ))
        ),
    }
}

impl NotMoved<'_> {
    pub(super) fn text(&self, language: Language) -> String {
        let (Self::Key(_, label) | Self::Version(_, label)) = self;
        let english = matches!(language, Language::English);
        let account = match label {
            Some(label) if english => format!("the account “{label}”"),
            Some(label) => format!("аккаунт «{label}»"),
            None if english => "another account".into(),
            None => "другой аккаунт".into(),
        };
        let why: String = match (self, language) {
            (Self::Key(client, _), Language::English) => format!(
                "{} runs on an API key there, and the key would pay. If that suits you, start the \
                 agent yourself.",
                client_name(*client)
            ),
            (Self::Key(client, _), Language::Russian) => format!(
                "{} там работает по ключу API, и платить будет ключ. Если это вам подходит, \
                 запустите агента сами.",
                client_name(*client)
            ),
            (Self::Version(ClientVersion::TooOld, _), Language::English) => {
                "the installed version of Claude Code does not tell how much of its limit is left. \
                 Update Claude Code to 2.1.318 or later, and adehq will check this account by itself."
                    .into()
            }
            (Self::Version(ClientVersion::TooOld, _), Language::Russian) => {
                "установленная версия Claude Code не сообщает, сколько лимита на нём осталось. \
                 Обновите Claude Code до 2.1.318 или новее, и adehq проверит этот аккаунт сам."
                    .into()
            }
            (Self::Version(ClientVersion::Blocked, _), Language::English) => {
                "with the installed version of Claude Code adehq cannot tell how much of its limit \
                 is left. If you need it now, start the agent yourself. Once the next version is \
                 installed, adehq will check this account by itself."
                    .into()
            }
            (Self::Version(ClientVersion::Blocked, _), Language::Russian) => {
                "с установленной версией Claude Code adehq не может узнать, сколько лимита на нём \
                 осталось. Если нужно, запустите агента сами. После установки следующей версии \
                 Claude Code adehq проверит этот аккаунт сам."
                    .into()
            }
        };
        if english {
            format!("The agent did not move to {account}: {why}")
        } else {
            format!("Агент не перешёл на {account}: {why}")
        }
    }
}

impl Stopped<'_> {
    /// `now` has the time zone that the person reads the time in.
    pub(crate) fn text<Tz: TimeZone>(
        &self,
        after: &AfterStop,
        now: &DateTime<Tz>,
        language: Language,
    ) -> String
    where
        Tz::Offset: Display,
    {
        let at = after
            .until
            .as_deref()
            .and_then(|until| clock(until, now, language));
        let silent = after.unanswered.map_or("", client_name);
        let (english, russian): (String, String) = match at {
            Some((at, today)) if after.goes_on && !silent.is_empty() => {
                let (on, v) = if today { ("at", "в ") } else { ("on", "") };
                (
                    format!(
                        "{silent} did not say who is signed in. adehq will ask again {on} {at}."
                    ),
                    format!(
                        "{silent} не ответил, кто вошёл в аккаунт. adehq спросит ещё раз {v}{at}."
                    ),
                )
            }
            // An overloaded model gives one more try, also after the account left the plan.
            Some((at, _)) if after.no_account && after.goes_on => (
                format!("adehq will try again after {at}."),
                format!("adehq попробует снова после {at}."),
            ),
            _ if matches!(self, Self::Removed(_) | Self::WithCommand(Self::Removed(_))) => (
                "It does not go on by itself: start it on another account.".into(),
                "Сам не продолжит: запустите его на другом аккаунте.".into(),
            ),
            Some((at, _)) if after.goes_on => (
                format!("adehq goes on by itself after {at}."),
                format!("adehq продолжит сам после {at}."),
            ),
            // The end of a hold is not a reset.
            Some((at, today)) if !after.no_account => {
                let (on, v) = if today { ("at", "в ") } else { ("on", "") };
                (
                    format!(
                        "It does not go on by itself: start it again after the reset {on} {at}."
                    ),
                    format!("Сам не продолжит: запустите его снова после сброса {v}{at}."),
                )
            }
            _ if after.goes_on => (
                "adehq goes on by itself when there is room.".into(),
                "adehq продолжит сам, когда появится место.".into(),
            ),
            _ => (
                "It does not go on by itself: start it again when there is room.".into(),
                "Сам не продолжит: запустите его снова, когда появится место.".into(),
            ),
        };
        match language {
            Language::English => format!("{}. {english}", self.english()),
            Language::Russian => format!("{}. {russian}", self.russian()),
        }
    }

    fn english(&self) -> String {
        use LimitGateKind as Gate;
        let why = match self {
            Self::NoSuccessor => {
                return "Stopped at the account limit: the project plan has no account to move to"
                    .into();
            }
            Self::WithCommand(why) => {
                let command = "Its background command had not finished and was ended";
                return format!("{}. {command}", why.english());
            }
            Self::WithCommandAtCost(why) => {
                let command = "Its background command had not finished and was ended: one more turn \
                               on this account could cost money";
                return format!("{}. {command}", why.english());
            }
            Self::WithCommandWithUnknownCost(why) => {
                let command = "Its background command had not finished and was ended: it could not be \
                               checked whether one more turn on this account would cost money";
                return format!("{}. {command}", why.english());
            }
            Self::Gate(Gate::Ceiling, limit, label) => {
                format!("{label} reached its {limit}% ceiling")
            }
            Self::Gate(Gate::ProjectShare | Gate::FiveHourShare, limit, label) => {
                format!("the project reached its {limit}% limit on {label}")
            }
            Self::Gate(Gate::OverflowMaximum, limit, label) => {
                format!("{label} exceeded the {limit}% overflow maximum")
            }
            Self::Gate(Gate::VendorLimit, _, label) => format!("{label} reached its vendor limit"),
            Self::Removed(Some(label)) => format!("{label} left the project account plan"),
            Self::Removed(None) => "this role's account was removed from adehq".into(),
        };
        format!("Stopped at the end of its turn: {why}")
    }

    fn russian(&self) -> String {
        use LimitGateKind as Gate;
        let why = match self {
            Self::NoSuccessor => {
                return "Остановлен на лимите аккаунта: в плане проекта нет аккаунта для переноса"
                    .into();
            }
            Self::WithCommand(why) => {
                let command = "Его фоновая команда не успела закончиться и прервана";
                return format!("{}. {command}", why.russian());
            }
            Self::WithCommandAtCost(why) => {
                let command = "Его фоновая команда не успела закончиться и прервана: ещё один ход \
                               на этом аккаунте может стоить денег";
                return format!("{}. {command}", why.russian());
            }
            Self::WithCommandWithUnknownCost(why) => {
                let command = "Его фоновая команда не успела закончиться и прервана: не удалось \
                               проверить, возможна ли доплата за ещё один ход на этом аккаунте";
                return format!("{}. {command}", why.russian());
            }
            Self::Gate(Gate::Ceiling, limit, label) => {
                format!("на аккаунте {label} достигнут потолок {limit}\u{a0}%")
            }
            Self::Gate(Gate::ProjectShare | Gate::FiveHourShare, limit, label) => {
                format!("проект исчерпал свой предел {limit}\u{a0}% на аккаунте {label}")
            }
            Self::Gate(Gate::OverflowMaximum, limit, label) => {
                format!("на резервном аккаунте {label} превышен порог {limit}\u{a0}%")
            }
            Self::Gate(Gate::VendorLimit, _, label) => {
                format!("лимит аккаунта {label} исчерпан")
            }
            Self::Removed(Some(label)) => format!("аккаунт {label} убран из плана проекта"),
            Self::Removed(None) => "аккаунт этой роли удалён из adehq".into(),
        };
        format!("Остановлен в конце хода: {why}")
    }
}

/// "04:30" today and "Dec 28, 04:30" on another day, as the window writes a time, and whether it is
/// today.
fn clock<Tz: TimeZone>(
    until: &str,
    now: &DateTime<Tz>,
    language: Language,
) -> Option<(String, bool)>
where
    Tz::Offset: Display,
{
    let at = DateTime::parse_from_rfc3339(until)
        .ok()?
        .with_timezone(&now.timezone());
    let today = at.date_naive() == now.date_naive();
    let text = match language {
        _ if today => at.format("%H:%M").to_string(),
        Language::English => at.format("%b %-d, %H:%M").to_string(),
        Language::Russian => russian_date(&at),
    };
    Some((text, today))
}

/// "28 дек., 04:30", as the window writes it.
pub(super) fn russian_date<Tz: TimeZone>(at: &DateTime<Tz>) -> String
where
    Tz::Offset: Display,
{
    const MONTHS: [&str; 12] = [
        "янв.",
        "февр.",
        "мар.",
        "апр.",
        "мая",
        "июн.",
        "июл.",
        "авг.",
        "сент.",
        "окт.",
        "нояб.",
        "дек.",
    ];
    let month = MONTHS[at.month0() as usize];
    format!("{} {month}, {}", at.day(), at.format("%H:%M"))
}
