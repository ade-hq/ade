//! Owner notifications follow recorded state for a live agent generation.

mod agent;
/// The writer of a Claude tab's hooks, for the reference test of its Linux and macOS output.
#[cfg(test)]
pub(crate) use agent::claude_hooks;
mod telegram;
#[cfg(test)]
mod tests;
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

pub(crate) use agent::Agent;
pub(crate) use waiting::Asks;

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
    /// A subscription ceiling or project share stopped the agent (accounts.md 4.4).
    Stopped,
    Restored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel {
    Desktop,
    Telegram,
}

impl Channels {
    fn deliver(self, reason: Reason, mut send: impl FnMut(Channel, Reason)) {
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
    #[cfg(feature = "test-loopback")]
    link_capture: Option<PathBuf>,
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
        use crate::wire::control::ControlRequester;
        let project = card
            .project_id
            .as_ref()
            .and_then(|id| store.project(id).ok().flatten());
        let project = project.map_or_else(|| "ADE".into(), |project| project.name);
        let agent = match &card.requester {
            ControlRequester::Role { title, .. } => title.clone(),
            ControlRequester::Cli { .. } => "CLI".into(),
        };
        let message = Message {
            project,
            agent,
            link: None,
        };
        self.deliver_labelled(
            service,
            Reason::Approval,
            message.render(Reason::Approval),
            None,
            "Open the request",
            Some(&card.id),
        );
    }

    /// Unattended recovery gave up on a role (recovery.md): the owner's
    /// enabled channels get the outcome and a link to the role's tab.
    pub(crate) fn recovery_failed(
        &self,
        service: &Arc<Service>,
        title: &str,
        text: &str,
        link: Option<String>,
    ) {
        service.trace("notifications.recovery_failed");
        self.deliver(service, Reason::Stopped, (title.into(), text.into()), link);
    }

    pub(crate) fn window_restored(
        &self,
        service: &Arc<Service>,
        entries: &[crate::wire::session::RestoreEntry],
    ) {
        use crate::wire::session::RestoreOutcome;
        let mut first_link = None;
        let mut counts = [0; 5];
        let text = entries
            .iter()
            .map(|entry| {
                let (index, state) = match &entry.outcome {
                    RestoreOutcome::Continued => (0, "session resumed".into()),
                    RestoreOutcome::Interrupted => {
                        (1, "interrupted mid-turn; continue when ready".into())
                    }
                    RestoreOutcome::WaitingLimit { resets_at } => {
                        let mut line = "waiting for the account limit to reset".to_owned();
                        if let Some(account) = &entry.account_label {
                            line.push_str(&format!(" ({account})"));
                        }
                        if let Some(reset) = resets_at
                            .as_deref()
                            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                        {
                            let reset = reset.with_timezone(&chrono::Local).format("%d %b %H:%M");
                            line.push_str(&format!(" at {reset}"));
                        }
                        (2, line)
                    }
                    RestoreOutcome::StartedNew => (
                        3,
                        format!(
                            "started a new session: ADE cannot resume sessions with this version of {}",
                            match entry.client {
                                crate::wire::agents::AccountClient::ClaudeCode => "Claude Code",
                                crate::wire::agents::AccountClient::Codex => "Codex",
                                crate::wire::agents::AccountClient::QwenCode => "Qwen Code",
                                crate::wire::agents::AccountClient::Antigravity =>
                                    "Antigravity CLI",
                                crate::wire::agents::AccountClient::OpenCode2 => "OpenCode 2",
                            }
                        ),
                    ),
                    RestoreOutcome::Removed => (4, "role or project removed".into()),
                    RestoreOutcome::Unavailable => (4, "could not restore".into()),
                };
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
        let restored = entries.len() - counts[4];
        let agent = if restored == 1 { "agent" } else { "agents" };
        let total = format!("Restored {restored} {agent}");
        let parts = counts
            .into_iter()
            .zip([
                "resumed",
                "interrupted",
                "waiting for a limit reset",
                "started anew",
                "skipped",
            ])
            .filter(|(count, _)| *count > 0)
            .map(|(count, state)| format!("{count} {state}"))
            .collect::<Vec<_>>()
            .join(", ");
        let title = if parts.is_empty() {
            total
        } else {
            format!("{total}: {parts}")
        };
        self.deliver(service, Reason::Restored, (title, text), first_link);
    }

    fn dispatch(&self, service: &Arc<Service>, reason: Reason, message: Message) {
        let (title, text) = message.render(reason);
        self.deliver(service, reason, (title, text), message.link);
    }

    fn deliver(
        &self,
        service: &Arc<Service>,
        reason: Reason,
        rendered: (String, String),
        link: Option<String>,
    ) {
        self.deliver_labelled(service, reason, rendered, link, "Open terminal", None);
    }

    /// `row` is the row of the list of what waits that a press on the desktop's notice opens.
    fn deliver_labelled(
        &self,
        service: &Arc<Service>,
        reason: Reason,
        rendered: (String, String),
        link: Option<String>,
        label: &'static str,
        row: Option<&str>,
    ) {
        let address = row.map(crate::remote::waiting_address);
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
        channels.deliver(reason, |channel, _| {
            if channel == Channel::Telegram && binding.is_none() {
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
    fn render(&self, reason: Reason) -> (String, String) {
        let text = match reason {
            Reason::Input => "Waiting for your input",
            Reason::Approval => "Waiting for your approval",
            Reason::NoOutput => {
                "No terminal output for 5 minutes. Check whether the agent needs input."
            }
            Reason::Limit => "The agent reached its usage or rate limit",
            Reason::Stopped => "Stopped at a usage limit you set",
            Reason::Restored => "ADE restored sessions",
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
            if api
                .send(
                    &token,
                    message.chat.id,
                    "adehq notifications are connected to this chat.",
                )
                .await
                .is_err()
            {
                report_telegram_failure(&service.platform.trace);
            }
            return Ok(());
        }
        tokio::time::sleep(PAIR_POLL).await;
    }
}
