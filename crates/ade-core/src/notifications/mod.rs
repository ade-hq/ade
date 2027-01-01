//! Owner notifications follow recorded state for a live agent generation.

mod agent;
/// The writer of a Claude tab's hooks, for the reference test of its Linux and macOS output.
#[cfg(test)]
pub(crate) use agent::claude_hooks;
mod not_recovered;
mod restored;
pub(crate) mod stopped;
mod telegram;
#[cfg(test)]
mod tests;
mod turns;
mod waiting;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use ade_platform::{Interaction, Platform, SecretKey, SecretValue};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::{
    ipc::{error, internal},
    lan::records,
    supervisor::Service,
    wire::{
        common::{Error, ErrorCode},
        session::{
            NotificationChannels as Channels, NotificationStatus as Status,
            TelegramPairing as Pairing,
        },
    },
};

pub(crate) use agent::{Agent, client_name};
pub(crate) use not_recovered::{
    successor_charge_words, unreadable_conversation, words as recovery_words,
};
pub(crate) use stopped::Stopped;
pub(crate) use turns::Typed;
pub(crate) use waiting::Asks;
pub use waiting::Language;

const TOKEN_ACCOUNT: &str = "notifications:telegram";
const PAIR_LIFETIME: Duration = Duration::from_secs(300);
const PAIR_POLL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy)]
enum Signal {
    Active,
    Ready,
    Approval,
    Quiet,
    Output,
    Limit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    Input,
    Approval,
    NoOutput,
    Limit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel {
    Desktop,
    Telegram,
}

impl Channels {
    fn deliver<R: Copy>(self, reason: R, mut send: impl FnMut(Channel, R)) {
        if self.desktop {
            send(Channel::Desktop, reason);
        }
        if self.telegram {
            send(Channel::Telegram, reason);
        }
    }
}

#[derive(Default)]
struct Episode {
    state: Option<Reason>,
}

impl Episode {
    fn record(&mut self, signal: Signal) -> Option<Reason> {
        let previous = self.state;
        let next = match signal {
            Signal::Active => None,
            Signal::Output if previous == Some(Reason::NoOutput) => None,
            Signal::Limit => Some(Reason::Limit),
            Signal::Ready if previous.is_none() => Some(Reason::Input),
            Signal::Approval if previous.is_none() => Some(Reason::Approval),
            Signal::Quiet if previous.is_none() => Some(Reason::NoOutput),
            _ => previous,
        };
        self.state = next;
        if next == previous { None } else { next }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Binding {
    chat: i64,
    bot: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    channels: Channels,
    binding: Option<Binding>,
}

struct Inner {
    settings: Settings,
    pairing: Pairing,
    attempt: u64,
}

pub(crate) struct Notifications {
    path: PathBuf,
    inner: Mutex<Inner>,
    desktop_deliveries: Arc<Semaphore>,
    telegram_deliveries: Arc<Semaphore>,
    #[cfg(test)]
    telegram_origin: Option<String>,
    /// A case reads the desktop's notices here, and none reaches the desktop it runs on.
    #[cfg(test)]
    desktop_capture: Option<Mutex<Vec<Shown>>>,
    /// The same for a core that already runs when the case gets it.
    #[cfg(test)]
    running_capture: std::sync::OnceLock<Mutex<Vec<CapturedDesktopNotice>>>,
    #[cfg(feature = "test-loopback")]
    link_capture: Option<PathBuf>,
}

/// A notice's title, text and the words of its link.
#[cfg(test)]
type Shown = (String, String, Option<&'static str>);

#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct CapturedDesktopNotice {
    pub(crate) title: String,
    pub(crate) text: String,
    pub(crate) address: Option<String>,
}

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

impl Notifications {
    pub(crate) fn open(directory: &Path) -> Self {
        let path = directory.join("notifications.json");
        let settings = records::read(&path).ok().flatten().unwrap_or_default();
        Self {
            path,
            inner: Mutex::new(Inner {
                settings,
                pairing: Pairing::Idle,
                attempt: 0,
            }),
            desktop_deliveries: Arc::new(Semaphore::new(16)),
            telegram_deliveries: Arc::new(Semaphore::new(16)),
            #[cfg(test)]
            telegram_origin: None,
            #[cfg(test)]
            desktop_capture: None,
            #[cfg(test)]
            running_capture: Default::default(),
            #[cfg(feature = "test-loopback")]
            link_capture: None,
        }
    }

    #[cfg(feature = "test-loopback")]
    // A private fixture output from the normal dispatch path, outside the IPC contract.
    pub(crate) fn capture_links(&mut self, path: PathBuf) {
        self.link_capture = Some(path);
    }

    fn telegram_api(&self) -> std::result::Result<telegram::Api, telegram::Failure> {
        #[cfg(test)]
        if let Some(origin) = &self.telegram_origin {
            return telegram::Api::at(origin.clone());
        }
        telegram::Api::new()
    }

    pub(crate) fn status(&self) -> Status {
        self.inner.lock().expect("notifications poisoned").status()
    }

    pub(crate) fn configure(&self, service: &Service, channels: Channels) -> Result<Status> {
        self.update_channels(service, |_| channels)
    }

    pub(crate) fn update_channels(
        &self,
        service: &Service,
        change: impl FnOnce(Channels) -> Channels,
    ) -> Result<Status> {
        let mut inner = self.inner.lock().expect("notifications poisoned");
        let mut settings = inner.settings.clone();
        let channels = change(settings.channels);
        settings.channels = channels;
        self.save(&service.platform, &settings)?;
        inner.settings = settings;
        if !channels.telegram {
            inner.cancel_pairing();
        }
        Ok(inner.status())
    }

    pub(crate) fn disconnect(&self, service: &Service) -> Result<Status> {
        let mut inner = self.inner.lock().expect("notifications poisoned");
        let mut settings = inner.settings.clone();
        settings.binding = None;
        self.save(&service.platform, &settings)?;
        inner.settings = settings;
        inner.cancel_pairing();
        Ok(inner.status())
    }

    pub(crate) fn connect(&self, service: &Arc<Service>) -> Result<Status> {
        let mut inner = self.inner.lock().expect("notifications poisoned");
        if !inner.settings.channels.telegram {
            return Err(error(
                ErrorCode::Conflict,
                "Telegram notifications are off",
                false,
                serde_json::json!({}),
            ));
        }
        if !matches!(inner.pairing, Pairing::Connecting | Pairing::Waiting { .. }) {
            inner.attempt += 1;
            let attempt = inner.attempt;
            inner.pairing = Pairing::Connecting;
            let service = service.clone();
            tokio::spawn(async move {
                if let Err(reason) = pair(&service, attempt).await {
                    service.notifications.pair_failed(attempt, reason);
                }
            });
        }
        Ok(inner.status())
    }

    fn save(&self, platform: &Platform, settings: &Settings) -> Result<()> {
        records::save_json(platform.paths.as_ref(), &self.path, settings).map_err(|_| internal())
    }

    fn pair_failed(&self, attempt: u64, reason: telegram::Failure) {
        let mut inner = self.inner.lock().expect("notifications poisoned");
        if inner.attempt == attempt {
            inner.pairing = Pairing::Failed { reason };
        }
    }

    pub(crate) fn control_approval(
        &self,
        service: &Arc<Service>,
        store: &crate::store::Store,
        card: &crate::wire::control::ControlApproval,
    ) {
        use crate::wire::control::{ControlApprovalReason, ControlRequester};
        let project = card
            .project_id
            .as_ref()
            .and_then(|id| store.project(id).ok().flatten());
        let project = project.map_or_else(|| "adehq".into(), |project| project.name);
        let agent = match &card.requester {
            ControlRequester::Role { title, .. } => title,
            ControlRequester::Cli { .. } => "CLI",
        };
        let language = Language::chosen(service);
        let (text, label) = Asks::Permission.words(language);
        let text = if card
            .reasons
            .contains(&ControlApprovalReason::OverageAccount)
        {
            match language {
                Language::English => {
                    "Paid work after the limit. When the subscription limit runs out, the agent can keep working for an extra charge if the account has enabled it."
                }
                Language::Russian => {
                    "Платная работа после лимита. Когда лимит подписки кончается, агент может продолжить за отдельные деньги, если в аккаунте включена такая оплата."
                }
            }
        } else {
            text
        };
        self.deliver_labelled(
            service,
            (format!("{project} · {agent}"), text.into()),
            None,
            label,
            Some(crate::remote::waiting_address(&card.id)),
        );
    }

    fn dispatch(&self, service: &Arc<Service>, reason: Reason, message: Message) {
        let language = Language::chosen(service);
        let rendered = message.render(reason, language);
        self.deliver(service, language, rendered, message.link);
    }

    pub(crate) fn key_route_refused(
        &self,
        service: &Arc<Service>,
        refusal: &crate::wire::terminals::KeyRouteRefusal,
        (project, tab): (Option<&str>, &str),
        (terminal, project_id): (&str, Option<&str>),
    ) {
        let language = Language::chosen(service);
        let (_, label) = Asks::TurnEnded.words(language);
        self.deliver_labelled(
            service,
            (
                format!("{} · {tab}", project.unwrap_or("adehq")),
                key_route_text(language, refusal),
            ),
            project_id.and_then(|id| service.remote.terminal_link(terminal, id)),
            label,
            project_id.map(|id| crate::remote::terminal_address(terminal, id)),
        );
    }

    /// The notice of an agent's tab, in `language` like its text.
    fn deliver(
        &self,
        service: &Arc<Service>,
        language: Language,
        rendered: (String, String),
        link: Option<String>,
    ) {
        let (_, label) = Asks::TurnEnded.words(language);
        self.deliver_labelled(service, rendered, link, label, None);
    }

    /// A sandboxed Claude Code left settings that were not all merged back. They concern this
    /// machine, so only its desktop tells it. The caller may have no runtime to send on.
    pub(crate) fn settings_unmerged(&self, text: String) {
        self.desktop_notice(text);
    }

    pub(crate) fn extra_usage_enabled(&self, service: &Service, account: &str, label: &str) {
        let text = match Language::chosen(service) {
            Language::English => "Extra charges are on: usage after the limit costs money",
            Language::Russian => "Доплата включена: после лимита тратятся деньги",
        };
        service.platform.trace.emit(
            account,
            None,
            ade_platform::Stage::Core("notifications.extra_usage_enabled"),
        );
        self.desktop_notice(format!("{label}: {text}"));
    }

    pub(crate) fn refused_start(&self, service: &Service) {
        let (text, _) = Asks::StartRefused.words(Language::chosen(service));
        self.desktop_notice(text.into());
    }

    fn desktop_notice(&self, text: String) {
        const TITLE: &str = "adehq";
        if !self.status().channels.desktop {
            return;
        }
        #[cfg(test)]
        if self.captured(TITLE, &text, None, None) {
            return;
        }
        std::thread::spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                runtime.block_on(ade_platform::desktop_notification(TITLE, &text, None));
            }
        });
    }

    #[cfg(test)]
    fn captured(
        &self,
        title: &str,
        text: &str,
        label: Option<&'static str>,
        address: Option<&str>,
    ) -> bool {
        if let Some(shown) = &self.desktop_capture {
            let notice = (title.to_owned(), text.to_owned(), label);
            shown.lock().expect("shown notices poisoned").push(notice);
            return true;
        }
        let Some(shown) = self.running_capture.get() else {
            return false;
        };
        let notice = CapturedDesktopNotice {
            title: title.to_owned(),
            text: text.to_owned(),
            address: address.map(str::to_owned),
        };
        shown.lock().expect("shown notices poisoned").push(notice);
        true
    }

    /// Switches the desktop's notices on and keeps them for `test_shown`.
    #[cfg(test)]
    pub(crate) fn test_capture(&self, service: &Service) {
        let set = self.running_capture.set(Mutex::default());
        set.expect("one capture for each core");
        let channels = Channels {
            desktop: true,
            telegram: false,
        };
        self.configure(service, channels)
            .expect("the desktop's notices are on");
    }

    /// The texts that the desktop was given since `test_capture`.
    #[cfg(test)]
    pub(crate) fn test_shown(&self) -> Vec<String> {
        let shown = self.running_capture.get().expect("a capture");
        let shown = shown.lock().expect("shown notices poisoned");
        shown.iter().map(|notice| notice.text.clone()).collect()
    }

    #[cfg(test)]
    pub(crate) fn test_desktop_notices(&self) -> Vec<CapturedDesktopNotice> {
        self.running_capture
            .get()
            .expect("a capture")
            .lock()
            .expect("shown notices poisoned")
            .clone()
    }

    /// `address` is what a press on the desktop's notice opens in ADE's window.
    fn deliver_labelled(
        &self,
        service: &Arc<Service>,
        rendered: (String, String),
        link: Option<String>,
        label: &'static str,
        address: Option<String>,
    ) {
        let (channels, binding) = {
            let inner = self.inner.lock().expect("notifications poisoned");
            (inner.settings.channels, inner.settings.binding.clone())
        };
        #[cfg(feature = "test-loopback")]
        if channels.desktop
            && let (Some(path), Some(link)) = (&self.link_capture, &link)
            && records::save_json(service.platform.paths.as_ref(), path, link).is_err()
        {
            service.trace("notifications.link_capture_failed");
        }
        channels.deliver((), |channel, ()| {
            if channel == Channel::Telegram && binding.is_none() {
                return;
            }
            #[cfg(test)]
            if channel == Channel::Desktop
                && self.captured(&rendered.0, &rendered.1, Some(label), address.as_deref())
            {
                return;
            }
            let deliveries = match channel {
                Channel::Desktop => &self.desktop_deliveries,
                Channel::Telegram => &self.telegram_deliveries,
            };
            let Ok(permit) = deliveries.clone().try_acquire_owned() else {
                service.trace("notifications.delivery_queue_full");
                return;
            };
            let service = service.clone();
            let (title, text) = rendered.clone();
            let link = link.clone();
            let address = address.clone();
            let binding = binding.clone();
            tokio::spawn(async move {
                let _permit = permit;
                match channel {
                    Channel::Desktop => {
                        let link = link.as_deref();
                        let shown = match &address {
                            Some(address) => {
                                let desktop = &service.platform.desktop;
                                desktop.notify(&title, &text, link, label, address).await
                            }
                            None => {
                                let link = link.map(|link| (link, label));
                                ade_platform::desktop_notification(&title, &text, link).await
                            }
                        };
                        if !shown {
                            service.trace("notifications.desktop_failed");
                        }
                    }
                    Channel::Telegram => {
                        if let Some(binding) = binding
                            && deliver_telegram(&service, binding, &title, &text, link.as_deref())
                                .await
                                .is_err()
                        {
                            report_telegram_failure(&service.platform.trace);
                        }
                    }
                }
            });
        });
    }
}

fn report_telegram_failure(trace: &ade_platform::Trace) {
    trace.emit(
        "ade-core",
        None,
        ade_platform::Stage::Core("notifications.telegram_failed"),
    );
}

impl Inner {
    fn status(&self) -> Status {
        Status {
            channels: self.settings.channels,
            telegram_connected: self.settings.binding.is_some(),
            telegram_chat_label: self
                .settings
                .binding
                .as_ref()
                .and_then(|binding| binding.label.clone()),
            pairing: self.pairing.clone(),
        }
    }

    fn cancel_pairing(&mut self) {
        self.attempt += 1;
        self.pairing = Pairing::Idle;
    }
}

#[derive(Clone)]
struct Message {
    project: String,
    agent: String,
    link: Option<String>,
}

impl Message {
    fn render(&self, reason: Reason, language: Language) -> (String, String) {
        let text = match (reason, language) {
            (Reason::Input, Language::English) => "Waiting for your input",
            (Reason::Input, Language::Russian) => "Ждёт вашего сообщения",
            (Reason::Approval, _) => Asks::Permission.words(language).0,
            (Reason::NoOutput, Language::English) => {
                "No terminal output for 5 minutes. Check whether the agent needs input."
            }
            (Reason::NoOutput, Language::Russian) => {
                "В терминале 5 минут нет вывода. Проверьте, не ждёт ли агент ответа."
            }
            (Reason::Limit, Language::English) => "The agent reached its usage or rate limit",
            (Reason::Limit, Language::Russian) => {
                "Агент исчерпал лимит или превысил частоту запросов"
            }
        };
        (format!("{} · {}", self.project, self.agent), text.into())
    }
}

async fn token(platform: &Arc<Platform>) -> std::result::Result<SecretValue, telegram::Failure> {
    let platform = platform.clone();
    tokio::task::spawn_blocking(move || {
        platform.secrets.get(
            &SecretKey {
                account: TOKEN_ACCOUNT.into(),
            },
            Interaction::NotAllowed,
        )
    })
    .await
    .ok()
    .and_then(std::result::Result::ok)
    .flatten()
    .ok_or(telegram::Failure::Unavailable)
}

async fn deliver_telegram(
    service: &Service,
    binding: Binding,
    title: &str,
    text: &str,
    link: Option<&str>,
) -> std::result::Result<(), telegram::Failure> {
    let token = token(&service.platform).await?;
    let api = service.notifications.telegram_api()?;
    if api.identity(&token).await?.id != binding.bot {
        return Err(telegram::Failure::Unavailable);
    }
    let body = match link {
        Some(link) => format!("{title}\n{text}\n{link}"),
        None => format!("{title}\n{text}"),
    };
    api.send(&token, binding.chat, &body).await
}

async fn pair(service: &Service, attempt: u64) -> std::result::Result<(), telegram::Failure> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use subtle::ConstantTimeEq;

    let token = token(&service.platform).await?;
    let api = service.notifications.telegram_api()?;
    let bot = api.identity(&token).await?;
    let mut code = [0_u8; 24];
    getrandom::fill(&mut code).map_err(|_| telegram::Failure::Unavailable)?;
    let code = URL_SAFE_NO_PAD.encode(code);
    let command = format!("/start {code}");
    let deadline = Instant::now() + PAIR_LIFETIME;
    {
        let mut inner = service
            .notifications
            .inner
            .lock()
            .expect("notifications poisoned");
        if inner.attempt != attempt {
            return Ok(());
        }
        inner.pairing = Pairing::Waiting {
            link: format!("https://t.me/{}?start={code}", bot.username),
        };
    }
    let mut offset = None;
    loop {
        {
            let inner = service
                .notifications
                .inner
                .lock()
                .expect("notifications poisoned");
            if inner.attempt != attempt {
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            return Err(telegram::Failure::Expired);
        }
        for update in api.updates(&token, offset).await? {
            offset = Some(offset.unwrap_or(0).max(update.update_id.saturating_add(1)));
            let Some(message) = update.message else {
                continue;
            };
            if message.chat.kind != "private"
                || !message
                    .text
                    .as_ref()
                    .is_some_and(|text| bool::from(text.as_bytes().ct_eq(command.as_bytes())))
            {
                continue;
            }
            {
                let mut inner = service
                    .notifications
                    .inner
                    .lock()
                    .expect("notifications poisoned");
                if inner.attempt != attempt {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(telegram::Failure::Expired);
                }
                let mut settings = inner.settings.clone();
                settings.binding = Some(Binding {
                    chat: message.chat.id,
                    bot: bot.id,
                    label: message.chat.label(),
                });
                service
                    .notifications
                    .save(&service.platform, &settings)
                    .map_err(|_| telegram::Failure::Unavailable)?;
                inner.settings = settings;
                inner.cancel_pairing();
            }
            let greeting = match Language::chosen(service) {
                Language::English => "adehq notifications are connected to this chat.",
                Language::Russian => "Уведомления adehq подключены к этому чату.",
            };
            if api.send(&token, message.chat.id, greeting).await.is_err() {
                report_telegram_failure(&service.platform.trace);
            }
            return Ok(());
        }
        tokio::time::sleep(PAIR_POLL).await;
    }
}

pub(crate) fn key_route_text(
    language: Language,
    refusal: &crate::wire::terminals::KeyRouteRefusal,
) -> String {
    let crate::wire::terminals::KeyRouteRefusal { path, vendor, host } = refusal;
    match (language, host) {
        (Language::Russian, Some(host)) => format!(
            "В {path} указан другой адрес сервиса: {host}. Ключ не передан. Уберите этот адрес или выберите другой аккаунт."
        ),
        (Language::English, Some(host)) => format!(
            "{path} sets another service address: {host}. The key was withheld. Remove that address or choose another account."
        ),
        (Language::Russian, None) => format!(
            "Из-за настроек в {path} ключ может уйти не в {vendor}. Ключ не передан. Проверьте настройки или выберите другой аккаунт."
        ),
        (Language::English, None) => format!(
            "Because of the settings in {path}, the key could go somewhere other than {vendor}. The key was withheld. Check the settings or choose another account."
        ),
    }
}
