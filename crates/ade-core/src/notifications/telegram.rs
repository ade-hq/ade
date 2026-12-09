//! Bot API failures carry a fixed category. The request URL includes the
//! credential, so the HTTP error and response body never cross this boundary.

use std::time::Duration;

use ade_platform::SecretValue;
use serde::{Deserialize, de::DeserializeOwned};

pub(super) use crate::wire::session::TelegramPairFailure as Failure;

type Result<T> = std::result::Result<T, Failure>;

pub(super) struct Api {
    http: reqwest::Client,
    origin: String,
}

#[derive(Deserialize)]
pub(super) struct Bot {
    pub id: i64,
    pub username: String,
}

#[derive(Deserialize)]
pub(super) struct Update {
    pub update_id: i64,
    pub message: Option<Incoming>,
}

#[derive(Deserialize)]
pub(super) struct Incoming {
    pub chat: Chat,
    pub text: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Chat {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    username: Option<String>,
    first_name: Option<String>,
    last_name: Option<String>,
}

impl Chat {
    pub fn label(&self) -> Option<String> {
        if let Some(username) = self.username.as_ref().filter(|username| {
            !username.is_empty()
                && username.len() <= 32
                && username
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        }) {
            return Some(format!("@{username}"));
        }
        let name = [self.first_name.as_deref(), self.last_name.as_deref()]
            .into_iter()
            .flatten()
            .flat_map(str::split_whitespace)
            .collect::<Vec<_>>()
            .join(" ");
        (!name.is_empty()).then(|| name.chars().take(128).collect())
    }
}

#[derive(Deserialize)]
struct Reply<T> {
    ok: bool,
    result: Option<T>,
}

impl Api {
    pub fn new() -> Result<Self> {
        Self::at("https://api.telegram.org".into())
    }

    pub(super) fn at(origin: String) -> Result<Self> {
        // iroh also uses ring. Select it explicitly here because reqwest's
        // rustls-no-provider feature leaves the choice to the application.
        #[expect(
            deprecated,
            reason = "use the ring provider already in ADE's cross-platform build"
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .http1_only()
            .no_proxy()
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(reqwest::Error::without_url)
            .map_err(|_| Failure::Unavailable)?;
        Ok(Self { http, origin })
    }

    async fn call<T: DeserializeOwned>(
        &self,
        token: &SecretValue,
        method: &str,
        args: serde_json::Value,
    ) -> Result<T> {
        let token = std::str::from_utf8(token.expose()).map_err(|_| Failure::Unavailable)?;
        let Some((id, key)) = token.split_once(':') else {
            return Err(Failure::Unavailable);
        };
        if id.is_empty()
            || !id.bytes().all(|byte| byte.is_ascii_digit())
            || key.is_empty()
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(Failure::Unavailable);
        }
        let response = self
            .http
            .post(format!("{}/bot{token}/{method}", self.origin))
            .json(&args)
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .map_err(|_| Failure::Unavailable)?;
        if !response.status().is_success() {
            return Err(Failure::Rejected);
        }
        let reply: Reply<T> = response
            .json()
            .await
            .map_err(reqwest::Error::without_url)
            .map_err(|_| Failure::Rejected)?;
        if !reply.ok {
            return Err(Failure::Rejected);
        }
        reply.result.ok_or(Failure::Rejected)
    }

    pub async fn identity(&self, token: &SecretValue) -> Result<Bot> {
        let bot: Bot = self.call(token, "getMe", serde_json::json!({})).await?;
        if !(5..=32).contains(&bot.username.len())
            || !bot
                .username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(Failure::Rejected);
        }
        Ok(bot)
    }

    pub async fn updates(&self, token: &SecretValue, offset: Option<i64>) -> Result<Vec<Update>> {
        let mut args = serde_json::json!({ "timeout": 0, "allowed_updates": ["message"] });
        if let Some(offset) = offset {
            args["offset"] = offset.into();
        }
        self.call(token, "getUpdates", args).await
    }

    pub async fn send(&self, token: &SecretValue, chat: i64, text: &str) -> Result<()> {
        self.call::<serde_json::Value>(
            token,
            "sendMessage",
            serde_json::json!({
                "chat_id": chat,
                "text": text,
                "link_preview_options": { "is_disabled": true },
            }),
        )
        .await?;
        Ok(())
    }
}
