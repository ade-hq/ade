//! What now waits for the owner, and the answer to their own message (core IPC §4.9,
//! docs/contracts/waiting.md): each is announced once, in the language of the interface.

use std::sync::Arc;

use super::{Notifications, client_name};
use crate::{
    remote,
    supervisor::Service,
    wire::{
        accounts::AccountClient,
        terminals::{KeyBalanceKind, KeySpendingScope, RestartObstacle, WaitReason, Waits},
    },
};

#[derive(Clone, Copy)]
pub(crate) enum Asks {
    Question,
    Proposal,
    Permission,
    HooksQuestion,
    Limit,
    MoveBlocked,
    StartUnconfirmed,
    ResumedIdle,
    LimitReset,
    /// Room ended the limit with no reset over, and the agent stands.
    LimitRoom,
    LimitRefused,
    /// The one try after a reset failed. Only a tab that does not run waits with it, so no notice is
    /// raised: the list of what waits has the same words.
    TryFailed,
    /// A role or a session does not read what happened to its tasks (tasks.md 3.6).
    Unread,
    /// An idle agent has a letter that nothing wakes it for (waiting.md 2, `unread`).
    IdleUnread,
    /// Another payer came during the agent's work (accounts.md 1.7).
    PayerChanged,
    KeySignIn,
    KeyBalance,
    /// Asks nothing: the turn the person's message started is over.
    TurnEnded,
}

impl From<WaitReason> for Asks {
    fn from(reason: WaitReason) -> Self {
        match reason {
            WaitReason::Permission => Self::Permission,
            WaitReason::Question => Self::Question,
            WaitReason::HooksQuestion => Self::HooksQuestion,
            WaitReason::Limit => Self::Limit,
            WaitReason::MoveBlocked => Self::MoveBlocked,
            WaitReason::StartUnconfirmed => Self::StartUnconfirmed,
            WaitReason::ResumedIdle => Self::ResumedIdle,
            WaitReason::LimitReset => Self::LimitReset,
            WaitReason::Unread => Self::IdleUnread,
            WaitReason::TryFailed => Self::TryFailed,
            WaitReason::PayerChanged => Self::PayerChanged,
            WaitReason::KeySignIn => Self::KeySignIn,
            WaitReason::KeyBalance => Self::KeyBalance,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    Russian,
}

impl Language {
    /// The window's own rule (`ui/src/strings.ts`): the language chosen in Settings, else the
    /// system's, and English for one the interface does not have.
    pub(super) fn of(chosen: Option<&str>, system: Option<&str>) -> Self {
        let tag = chosen.or(system).unwrap_or_default();
        match tag.split('-').next() {
            Some(base) if base.eq_ignore_ascii_case("ru") => Self::Russian,
            _ => Self::English,
        }
    }

    pub(crate) fn chosen(service: &Service) -> Self {
        Self::of(
            service.chosen_language().as_deref(),
            ade_platform::interface_locale().as_deref(),
        )
    }
}

impl Asks {
    /// What a wait asks. After room nothing was reset, so it has words of its own.
    pub(super) fn of(wait: &Waits) -> Self {
        match wait.reason {
            WaitReason::LimitReset if wait.obstacle == Some(RestartObstacle::LimitRefusedAgain) => {
                Self::LimitRefused
            }
            WaitReason::LimitReset if wait.by_room => Self::LimitRoom,
            reason => reason.into(),
        }
    }

    /// What the notice says, and the words of its link.
    pub(super) fn words(self, language: Language) -> (&'static str, &'static str) {
        match (self, language) {
            (Self::Question, Language::English) => ("Asks you a question", "Open the question"),
            (Self::Question, Language::Russian) => ("Задаёт вам вопрос", "Открыть вопрос"),
            (Self::Proposal, Language::English) => {
                ("Waits for your decision on a proposal", "Open the proposal")
            }
            (Self::Proposal, Language::Russian) => {
                ("Ждёт вашего решения по предложению", "Открыть предложение")
            }
            (Self::Permission, Language::English) => ("Needs your permission", "Open the request"),
            (Self::Permission, Language::Russian) => ("Нужно ваше разрешение", "Открыть запрос"),
            (Self::HooksQuestion, Language::English) => {
                ("Codex asks about adehq's hooks", "Open the request")
            }
            (Self::HooksQuestion, Language::Russian) => {
                ("Codex спрашивает о хуках adehq", "Открыть запрос")
            }
            (Self::Limit, Language::English) => (
                "Usage limit reached: the agent waits for you",
                "Open in Overview",
            ),
            (Self::Limit, Language::Russian) => {
                ("Лимит исчерпан, агент ждёт вас", "Открыть в «Обзоре»")
            }
            (Self::MoveBlocked, Language::English) => (
                "Usage limit reached: no account to move to",
                "Open in Overview",
            ),
            (Self::MoveBlocked, Language::Russian) => (
                "Лимит исчерпан: нет аккаунта для переноса",
                "Открыть в «Обзоре»",
            ),
            (Self::StartUnconfirmed, Language::English) => (
                "Start not confirmed: look in the terminal",
                "Open in Overview",
            ),
            (Self::StartUnconfirmed, Language::Russian) => (
                "Запуск не подтверждён: посмотрите в терминале",
                "Открыть в «Обзоре»",
            ),
            (Self::ResumedIdle, Language::English) => (
                "Session resumed, but the agent did not go on: write to it",
                "Open in Overview",
            ),
            (Self::ResumedIdle, Language::Russian) => (
                "Сессия возобновлена, но агент не продолжил: напишите ему",
                "Открыть в «Обзоре»",
            ),
            (Self::LimitReset, Language::English) => (
                "The limit has reset, but the agent did not go on: write to it",
                "Open in Overview",
            ),
            (Self::LimitReset, Language::Russian) => (
                "Лимит сброшен, но агент не продолжил: напишите ему",
                "Открыть в «Обзоре»",
            ),
            (Self::LimitRoom, Language::English) => (
                "The limit has room again, but the agent did not go on: write to it",
                "Open in Overview",
            ),
            (Self::LimitRoom, Language::Russian) => (
                "Лимит снова свободен, но агент не продолжил: напишите ему",
                "Открыть в «Обзоре»",
            ),
            (Self::LimitRefused, Language::English) => (
                "The limit refused again, write to the agent",
                "Open in Overview",
            ),
            (Self::LimitRefused, Language::Russian) => {
                ("Лимит отказал снова, напишите агенту", "Открыть в «Обзоре»")
            }
            (Self::TryFailed, Language::English) => {
                ("The try failed, start the agent", "Open in Overview")
            }
            (Self::TryFailed, Language::Russian) => {
                ("Попытка не удалась, запустите агента", "Открыть в «Обзоре»")
            }
            (Self::Unread, Language::English) => (
                "Does not read messages about its tasks: see what holds it",
                "Open in Overview",
            ),
            (Self::Unread, Language::Russian) => (
                "Не читает сообщения о задачах: посмотрите, что с этой ролью",
                "Открыть в «Обзоре»",
            ),
            (Self::IdleUnread, Language::English) => (
                "The agent is idle and has not read a message: write to it",
                "Open in Overview",
            ),
            (Self::IdleUnread, Language::Russian) => (
                "Агент свободен и не прочитал письмо: напишите ему",
                "Открыть в «Обзоре»",
            ),
            (Self::PayerChanged, Language::English) => (
                "Work may not be on the subscription: decide whether the agent goes on",
                "Open terminal",
            ),
            (Self::PayerChanged, Language::Russian) => (
                "Работа может идти не по подписке: решите, продолжать ли агенту",
                "Открыть терминал",
            ),
            (Self::KeySignIn, Language::English) => (
                "Check or replace the key in the account settings.",
                "Open account settings",
            ),
            (Self::KeySignIn, Language::Russian) => (
                "Проверьте или замените ключ в настройках аккаунта.",
                "Открыть настройки аккаунта",
            ),
            (Self::KeyBalance, Language::English) => (
                "Check billing at the vendor, then continue the agent yourself.",
                "Open account settings",
            ),
            (Self::KeyBalance, Language::Russian) => (
                "Проверьте счёт у поставщика, потом продолжите агента сами.",
                "Открыть настройки аккаунта",
            ),
            (Self::TurnEnded, Language::English) => {
                ("Turn finished: look at the answer", "Open terminal")
            }
            (Self::TurnEnded, Language::Russian) => {
                ("Ход закончен: посмотрите ответ", "Открыть терминал")
            }
        }
    }

    fn stage(self) -> &'static str {
        match self {
            Self::Question => "notifications.owner_question",
            Self::Proposal => "notifications.owner_proposal",
            Self::Permission => "notifications.owner_permission",
            Self::HooksQuestion => "notifications.owner_hooks_question",
            Self::Limit => "notifications.owner_limit",
            Self::MoveBlocked => "notifications.owner_move_blocked",
            Self::StartUnconfirmed => "notifications.owner_start_unconfirmed",
            Self::ResumedIdle => "notifications.owner_resumed_idle",
            Self::LimitReset => "notifications.owner_limit_reset",
            // The same one notice of a limit that ended, whichever ended it.
            Self::LimitRoom => "notifications.owner_limit_reset",
            Self::LimitRefused => "notifications.owner_limit_reset",
            Self::TryFailed => "notifications.owner_try_failed",
            Self::Unread => "notifications.owner_unread",
            Self::IdleUnread => "notifications.owner_idle_unread",
            Self::PayerChanged => "notifications.owner_payer_changed",
            Self::KeySignIn => "notifications.owner_key_sign_in",
            Self::KeyBalance => "notifications.owner_key_balance",
            Self::TurnEnded => "notifications.turn_ended",
        }
    }
}

impl Notifications {
    /// What is asked stays in the core: a channel gets who asks and
    /// a link to its row in the list of what waits, and a press on the desktop's notice opens
    /// that row in ADE's window.
    pub(crate) fn owner_asked(
        &self,
        service: &Arc<Service>,
        asks: Asks,
        who: (&str, &str),
        row: &str,
    ) {
        let link = service.remote.waiting_link(row);
        self.tell(service, asks, who, link, remote::waiting_address(row));
    }

    /// A wait of the agent in `terminal`. Its row marks itself only while it shows this wait.
    pub(super) fn wait_began(
        &self,
        service: &Arc<Service>,
        wait: &Waits,
        who: (&str, &str),
        terminal: &str,
    ) {
        let link = service.remote.wait_link(terminal, &wait.id);
        let address = remote::wait_address(terminal, &wait.id);
        self.tell(service, Asks::of(wait), who, link, address);
    }

    pub(super) fn key_sign_in(
        &self,
        service: &Arc<Service>,
        terminal: &str,
        generation: u64,
        wait: &str,
    ) {
        let Some(shared) = service.store_handle() else {
            return;
        };
        let account = {
            let store = shared.lock().expect("store poisoned");
            crate::pty::key_sign_in::claim_notice(&store, terminal, generation, wait)
        };
        let account = match account {
            Ok(Some(account)) => account,
            Ok(None) => return,
            Err(_) => {
                service.trace("notifications.owner_key_sign_in_claim_failed");
                return;
            }
        };
        let name = account.label;
        let program = client_name(account.client);
        let language = Language::chosen(service);
        let (repair, label) = Asks::KeySignIn.words(language);
        let (title, text) = match language {
            Language::English => (
                format!("API key rejected for “{name}”"),
                format!("{program} could not sign in with the API key. {repair}"),
            ),
            Language::Russian => (
                format!("Ключ API аккаунта «{name}» отклонён"),
                format!("{program} не смог войти по ключу API. {repair}"),
            ),
        };
        service.trace(Asks::KeySignIn.stage());
        self.deliver_labelled(
            service,
            (title, text),
            service.remote.account_key_link(&account.id),
            label,
            Some(remote::account_key_address(&account.id)),
        );
    }

    pub(super) fn key_balance(
        &self,
        service: &Arc<Service>,
        terminal: &str,
        generation: u64,
        wait: &str,
    ) {
        let Some(shared) = service.store_handle() else {
            return;
        };
        let claimed = {
            let store = shared.lock().expect("store poisoned");
            crate::pty::key_balance::claim_notice(&store, terminal, generation, wait)
        };
        let (account, kind) = match claimed {
            Ok(Some(claimed)) => claimed,
            Ok(None) => return,
            Err(_) => {
                service.trace("notifications.owner_key_balance_claim_failed");
                return;
            }
        };
        let name = &account.label;
        let vendor = if account.client == AccountClient::ClaudeCode {
            "Anthropic"
        } else {
            "OpenAI"
        };
        let language = Language::chosen(service);
        let (title, text) = match (kind, language) {
            (KeyBalanceKind::Balance, Language::English) => (
                format!("Key balance used up for “{name}”"),
                format!(
                    "{vendor} refused the request: the key's balance is used up. Add funds at {vendor}, then continue the agent yourself."
                ),
            ),
            (KeyBalanceKind::Balance, Language::Russian) => (
                format!("На ключе аккаунта «{name}» кончились деньги"),
                format!(
                    "{vendor} отклонил запрос: на счёте ключа кончились деньги. Пополните счёт у {vendor}, потом продолжите агента сами."
                ),
            ),
            (KeyBalanceKind::SpendLimit { scope }, Language::English) => {
                let scope = match scope {
                    KeySpendingScope::Key => "key",
                    KeySpendingScope::Project => "project",
                    KeySpendingScope::Organization => "organization",
                };
                (
                    format!("Spending limit reached for “{name}”"),
                    format!(
                        "OpenAI refused the request: the spending limit of the {scope} is reached. Raise the limit at OpenAI, then continue the agent yourself."
                    ),
                )
            }
            (KeyBalanceKind::SpendLimit { scope }, Language::Russian) => {
                let scope = match scope {
                    KeySpendingScope::Key => "ключа",
                    KeySpendingScope::Project => "проекта",
                    KeySpendingScope::Organization => "организации",
                };
                (
                    format!("Достигнут предел расходов на аккаунте «{name}»"),
                    format!(
                        "OpenAI отклонил запрос: достигнут предел расходов {scope}. Поднимите предел у OpenAI, потом продолжите агента сами."
                    ),
                )
            }
        };
        service.trace(Asks::KeyBalance.stage());
        self.deliver_labelled(
            service,
            (title, text),
            service.remote.account_key_link(&account.id),
            Asks::KeyBalance.words(language).1,
            Some(remote::account_key_address(&account.id)),
        );
    }

    /// The answer to the person's own message is there; nothing waits, so it opens the tab.
    pub(super) fn turn_ended(&self, service: &Arc<Service>, who: (&str, &str), tab: (&str, &str)) {
        self.opens_the_tab(service, Asks::TurnEnded, who, tab);
    }

    /// Another payer came during the agent's work. The person decides in its tab.
    pub(super) fn payer_changed(
        &self,
        service: &Arc<Service>,
        who: (&str, &str),
        tab: (&str, &str),
    ) {
        self.opens_the_tab(service, Asks::PayerChanged, who, tab);
    }

    fn opens_the_tab(
        &self,
        service: &Arc<Service>,
        asks: Asks,
        who: (&str, &str),
        (terminal, project): (&str, &str),
    ) {
        let link = service.remote.terminal_link(terminal, project);
        let address = remote::terminal_address(terminal, project);
        self.tell(service, asks, who, link, address);
    }

    fn tell(
        &self,
        service: &Arc<Service>,
        asks: Asks,
        (project, agent): (&str, &str),
        link: Option<String>,
        address: String,
    ) {
        service.trace(asks.stage());
        let (text, label) = asks.words(Language::chosen(service));
        let title = match asks {
            Asks::PayerChanged => format!("{agent}, {project}"),
            _ => format!("{project} · {agent}"),
        };
        self.deliver_labelled(service, (title, text.into()), link, label, Some(address));
    }
}
