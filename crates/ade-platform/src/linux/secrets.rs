//! Linux Secret Service via oo7 (contract 6). Keep control of the D-Bus prompt
//! objects: the high-level oo7 methods start them automatically.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use oo7::dbus::api::{Collection, DBusSecret, Item, Prompt, Properties, Service, Session};
use oo7::dbus::{Error as StoreError, ServiceError};
use oo7::{Key, Secret};
use tokio::time::{Instant, timeout_at};
use zbus::wire::{OwnedObjectPath, OwnedVariant};

use crate::portable::names::SECRET_SERVICE;
use crate::{
    Interaction, NativeContext, PlatformError, SecretKey, SecretList, SecretStore,
    SecretStoreState, SecretValue,
};

const WHAT: &str = "Secret Service";
const BACKGROUND_BOUND: Duration = Duration::from_secs(2);
const INTERACTION_BOUND: Duration = Duration::from_secs(120);
const DISMISS_BOUND: Duration = Duration::from_millis(300);

pub(super) fn secret_store(
    _ctx: &Arc<NativeContext>,
) -> Result<Arc<dyn SecretStore>, PlatformError> {
    Ok(Arc::new(LinuxSecrets))
}

struct LinuxSecrets;

fn unavailable(reason: &'static str) -> PlatformError {
    PlatformError::SecretStore {
        state: SecretStoreState::Unavailable {
            reason: reason.into(),
        },
    }
}

fn locked() -> PlatformError {
    PlatformError::SecretStore {
        state: SecretStoreState::Locked,
    }
}

fn map_bus(error: zbus::Error) -> PlatformError {
    // Service and provider error bodies are untrusted and can echo item attributes or values.
    match &error {
        zbus::Error::MethodError(name, ..)
            if name.as_str() == "org.freedesktop.Secret.Error.IsLocked" =>
        {
            locked()
        }
        _ => unavailable("the session bus or Secret Service rejected the operation"),
    }
}

fn map_store(error: StoreError) -> PlatformError {
    match error {
        StoreError::Dismissed => PlatformError::UserDenied { what: WHAT },
        StoreError::Service(ServiceError::IsLocked(_)) => locked(),
        StoreError::ZBus(e) | StoreError::Service(ServiceError::ZBus(e)) => map_bus(e),
        _ => unavailable("the Secret Service provider could not complete the operation"),
    }
}

fn operation<T, F>(
    interaction: Interaction,
    work: impl FnOnce(Instant) -> F,
) -> Result<T, PlatformError>
where
    F: Future<Output = Result<T, PlatformError>>,
{
    let bound = match interaction {
        Interaction::Allowed => INTERACTION_BOUND,
        Interaction::NotAllowed => BACKGROUND_BOUND,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| unavailable("could not start the Secret Service client runtime"))?;
    runtime.block_on(async {
        let deadline = Instant::now() + bound;
        timeout_at(deadline, work(deadline))
            .await
            .map_err(|_| PlatformError::Timeout {
                what: WHAT,
                after: bound,
            })?
    })
}

async fn service() -> Result<Service, PlatformError> {
    let cn = zbus::Connection::session().await.map_err(map_bus)?;
    Service::new(&cn).await.map_err(map_store)
}

async fn default_collection(service: &Service) -> Result<Collection, PlatformError> {
    service
        .read_alias("default")
        .await
        .map_err(map_store)?
        .ok_or_else(|| unavailable("the Secret Service provider has no default collection"))
}

async fn session(service: &Service) -> Result<(Arc<Session>, Arc<Key>), PlatformError> {
    let crypto_error = |_| unavailable("could not negotiate Secret Service session encryption");
    let private = Key::generate_private_key().map_err(crypto_error)?;
    let public = Key::generate_public_key(&private).map_err(crypto_error)?;
    let (server, session) = service
        .open_session(Some(public))
        .await
        .map_err(map_store)?;
    let server =
        server.ok_or_else(|| unavailable("the provider did not negotiate session encryption"))?;
    let key = Key::generate_aes_key(&private, &server).map_err(crypto_error)?;
    Ok((Arc::new(session), Arc::new(key)))
}

async fn complete_prompt(
    service: &Service,
    path: OwnedObjectPath,
    interaction: Interaction,
    deadline: Instant,
) -> Result<Option<OwnedVariant>, PlatformError> {
    if path.as_str() == "/" {
        return Ok(None);
    }
    if interaction == Interaction::NotAllowed {
        return Err(locked());
    }
    let prompt = Prompt::new(service.inner().connection(), path)
        .await
        .map_err(map_store)?
        .ok_or_else(|| unavailable("the provider did not return a prompt object"))?;
    // Reserve time for Dismiss inside the caller's overall 120 s limit.
    let prompt_deadline = deadline - DISMISS_BOUND;
    match timeout_at(prompt_deadline, prompt.receive_completed(None)).await {
        Ok(result) => result.map(Some).map_err(map_store),
        Err(_) => {
            let _ = timeout_at(deadline, prompt.dismiss()).await;
            Err(PlatformError::Timeout {
                what: WHAT,
                after: INTERACTION_BOUND,
            })
        }
    }
}

async fn unlock(
    service: &Service,
    paths: &[&zbus::wire::ObjectPath<'_>],
    interaction: Interaction,
    deadline: Instant,
) -> Result<(), PlatformError> {
    if interaction == Interaction::NotAllowed {
        return Err(locked());
    }
    let (_, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) = service
        .inner()
        .call("Unlock", &(paths,))
        .await
        .map_err(map_bus)?;
    complete_prompt(service, prompt, interaction, deadline).await?;
    Ok(())
}

async fn unlock_collection(
    service: &Service,
    collection: &Collection,
    interaction: Interaction,
    deadline: Instant,
) -> Result<(), PlatformError> {
    if collection.is_locked().await.map_err(map_store)? {
        unlock(service, &[collection.inner().path()], interaction, deadline).await?;
        if collection.is_locked().await.map_err(map_store)? {
            return Err(locked());
        }
    }
    Ok(())
}

async fn unlock_item(
    service: &Service,
    item: &Item,
    interaction: Interaction,
    deadline: Instant,
) -> Result<(), PlatformError> {
    if item.is_locked().await.map_err(map_store)? {
        unlock(service, &[item.inner().path()], interaction, deadline).await?;
        if item.is_locked().await.map_err(map_store)? {
            return Err(locked());
        }
    }
    Ok(())
}

fn item_attributes(key: &SecretKey) -> Result<[(&str, &str); 2], PlatformError> {
    if key.account.is_empty() || key.account.as_bytes().contains(&0) {
        return Err(PlatformError::InvalidInput {
            what: "secret account",
            reason: "expected a nonempty account without NUL bytes".into(),
        });
    }
    Ok([
        ("service", SECRET_SERVICE),
        ("account", key.account.as_str()),
    ])
}

impl SecretStore for LinuxSecrets {
    fn status(&self) -> SecretStoreState {
        operation(Interaction::NotAllowed, |_| async {
            let collection = default_collection(&service().await?).await?;
            if collection.is_locked().await.map_err(map_store)? {
                Ok(SecretStoreState::Locked)
            } else {
                Ok(SecretStoreState::Available)
            }
        })
        .unwrap_or_else(|error| match error {
            PlatformError::SecretStore { state } => state,
            _ => SecretStoreState::Unavailable {
                reason: "Secret Service did not respond".into(),
            },
        })
    }

    fn get(
        &self,
        key: &SecretKey,
        interaction: Interaction,
    ) -> Result<Option<SecretValue>, PlatformError> {
        let attributes = item_attributes(key)?;
        operation(interaction, |deadline| async move {
            let service = service().await?;
            let collection = default_collection(&service).await?;
            unlock_collection(&service, &collection, interaction, deadline).await?;
            let Some(item) = collection
                .search_items(&attributes)
                .await
                .map_err(map_store)?
                .into_iter()
                .next()
            else {
                return Ok(None);
            };
            unlock_item(&service, &item, interaction, deadline).await?;
            let (session, key) = session(&service).await?;
            let secret = item
                .secret(&session)
                .await
                .map_err(map_store)?
                .decrypt(Some(&key))
                .map_err(map_store)?;
            SecretValue::new(secret.as_bytes().into()).map(Some)
        })
    }

    fn set(
        &self,
        key: &SecretKey,
        label: &str,
        value: &SecretValue,
        interaction: Interaction,
    ) -> Result<(), PlatformError> {
        let attributes = item_attributes(key)?;
        if label.as_bytes().contains(&0) {
            return Err(PlatformError::InvalidInput {
                what: "secret label",
                reason: "NUL bytes are not supported".into(),
            });
        }
        operation(interaction, |deadline| async move {
            let service = service().await?;
            let collection = default_collection(&service).await?;
            unlock_collection(&service, &collection, interaction, deadline).await?;
            for item in collection
                .search_items(&attributes)
                .await
                .map_err(map_store)?
            {
                unlock_item(&service, &item, interaction, deadline).await?;
            }
            let (session, key) = session(&service).await?;
            let secret = DBusSecret::new_encrypted(session, Secret::blob(value.expose()), &key)
                .map_err(map_store)?;
            let properties = Properties::for_item(label, &attributes);
            let (path, prompt): (OwnedObjectPath, OwnedObjectPath) = collection
                .inner()
                .call("CreateItem", &(properties, &secret, true))
                .await
                .map_err(map_bus)?;
            let path = match complete_prompt(&service, prompt, interaction, deadline).await? {
                Some(result) => OwnedObjectPath::try_from(result)
                    .map_err(|_| unavailable("the provider did not return a secret item"))?,
                None => path,
            };
            if path.as_str() == "/" {
                return Err(unavailable("the provider did not create a secret item"));
            }
            Ok(())
        })
    }

    fn delete(&self, key: &SecretKey, interaction: Interaction) -> Result<bool, PlatformError> {
        let attributes = item_attributes(key)?;
        operation(interaction, |deadline| async move {
            let service = service().await?;
            let collection = default_collection(&service).await?;
            unlock_collection(&service, &collection, interaction, deadline).await?;
            let items = collection
                .search_items(&attributes)
                .await
                .map_err(map_store)?;
            let found = !items.is_empty();
            for item in items {
                unlock_item(&service, &item, interaction, deadline).await?;
                let prompt = item.inner().call("Delete", &()).await.map_err(map_bus)?;
                complete_prompt(&service, prompt, interaction, deadline).await?;
            }
            Ok(found)
        })
    }

    fn list(&self, interaction: Interaction) -> Result<SecretList, PlatformError> {
        operation(interaction, |deadline| async move {
            let service = service().await?;
            let attributes = std::collections::HashMap::from([("service", SECRET_SERVICE)]);
            let (mut available, locked_items): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
                service
                    .inner()
                    .call("SearchItems", &(attributes,))
                    .await
                    .map_err(map_bus)?;
            let mut partial = false;
            if !locked_items.is_empty() {
                if interaction == Interaction::Allowed {
                    let paths = locked_items.iter().map(|path| &**path).collect::<Vec<_>>();
                    unlock(&service, &paths, interaction, deadline).await?;
                    available.extend(locked_items);
                } else {
                    partial = true;
                }
            }
            let mut keys = Vec::new();
            for path in available {
                let item = Item::new(service.inner().connection(), path)
                    .await
                    .map_err(map_store)?;
                match unlock_item(&service, &item, interaction, deadline).await {
                    Ok(()) => {}
                    Err(PlatformError::SecretStore {
                        state: SecretStoreState::Locked,
                    }) if interaction == Interaction::NotAllowed => {
                        partial = true;
                        continue;
                    }
                    Err(e) => return Err(e),
                }
                let mut attrs = item.attributes().await.map_err(map_store)?;
                if attrs
                    .get("service")
                    .is_some_and(|service| service == SECRET_SERVICE)
                    && let Some(account) = attrs.remove("account")
                {
                    keys.push(SecretKey { account });
                }
            }
            keys.sort_unstable_by(|a, b| a.account.cmp(&b.account));
            keys.dedup();
            Ok(SecretList { keys, partial })
        })
    }
}
