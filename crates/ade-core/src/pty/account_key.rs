use std::path::{Path, PathBuf};

use ade_platform::{Environment, PtyOutput, SecretValue};

use crate::{
    accounts::billing_route::require_owned_key_route,
    notifications::Language,
    store::AccountRecord,
    supervisor::Service,
    wire::{JsonObject, accounts::AccountClient},
};

use super::{Failure, Result, Session, output::Sink};

/// The settings inputs checked at launch, held only for this generation.
pub(super) struct Route {
    client: AccountClient,
    account: String,
    home: PathBuf,
    cwd: PathBuf,
    env: Environment,
}

impl Route {
    pub(super) fn checked(
        service: &Service,
        client: AccountClient,
        account: &str,
        home: &Path,
        cwd: &Path,
        env: &Environment,
    ) -> Result<Self> {
        require_owned_key_route(service, client, account, home, cwd, env)?;
        Ok(Self {
            client,
            account: account.into(),
            home: home.into(),
            cwd: cwd.into(),
            env: env.clone(),
        })
    }

    pub(super) fn is_for(&self, row: &AccountRecord) -> bool {
        row.account.id == self.account && row.account.client == self.client
    }

    pub(super) fn hand_out(
        &self,
        service: &Service,
        read: impl FnOnce() -> Option<SecretValue>,
    ) -> Result<Option<SecretValue>> {
        let check = || {
            require_owned_key_route(
                service,
                self.client,
                &self.account,
                &self.home,
                &self.cwd,
                &self.env,
            )
        };
        check()?;
        let key = read();
        // The store may take time to answer. Discard a key if the files changed in that interval.
        if key.is_some() {
            check()?;
        }
        Ok(key)
    }
}

pub(super) fn show_refusal(service: &Service, session: &Session, refusal: &Failure) {
    let notice = refusal_text(Language::chosen(service), &refusal.details);
    Sink(session.ring.clone()).bytes(format!("\r\n{notice}\r\n").as_bytes());
}

fn refusal_text(language: Language, details: &JsonObject) -> String {
    let field = |name: &str| {
        details
            .get(name)
            .and_then(serde_json::Value::as_str)
            .map(|value| {
                value
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .collect::<String>()
            })
    };
    let path = field("path").unwrap_or_default();
    let vendor = field("vendor").unwrap_or_default();
    match (language, field("host")) {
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

#[cfg(test)]
mod tests;
