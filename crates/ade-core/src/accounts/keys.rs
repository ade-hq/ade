//! Lifecycle of an API key supplied in the Accounts window.

use ade_platform::{Interaction, SecretValue};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::{
    Result, Service, get, internal, invalid,
    key_store::{self, AccountKeySlot, KeyStoreError},
    model_catalog::CheckedModels,
    new_account, now, progress, require_launch_available, store_error, timestamp, unusable,
};
use crate::{
    ipc::{error, object, receipts::Receipt},
    store::{
        AccountRecord, Change, Completion, OperationRecord, OperationTarget, Store, StoreError,
    },
    wire::{
        JsonObject,
        account_keys::{
            ADD, AccountKey, AccountKeyState, KeyAddArgs, KeyAdded, KeyChecked, KeyReplaceArgs,
            REPLACE,
        },
        accounts::{
            AccountClient, AccountKind, AccountResult, HomeOrigin, ModelCatalogError, Payer,
            Projection,
        },
        common::{AuthScheme, Error, ErrorCode, Principal},
    },
};

const RETIRING_KEY: &str = "retiring_previous_key";

#[derive(Deserialize, Serialize)]
struct KeyReplacement {
    previous_slot: Option<Uuid>,
    result: JsonObject,
}

impl Service {
    /// A start on an account of 1.9 needs a limit in force, even after a backup is restored.
    pub(crate) fn require_start_key(&self, row: &AccountRecord) -> Result<()> {
        if let Some(reason) = self.key_start_issue(row) {
            return Err(unusable(&row.account.id, reason));
        }
        Ok(())
    }

    pub(crate) fn key_start_issue(&self, row: &AccountRecord) -> Option<&'static str> {
        row.account.key.as_ref()?;
        let mut observed = row.clone();
        self.observe_owned_key(&mut observed);
        super::unusable_reason(&observed.account)
    }

    pub(super) fn observe_owned_key(&self, row: &mut AccountRecord) {
        let Some(key) = row.account.key.as_mut() else {
            return;
        };
        key.state = if key.state == AccountKeyState::Missing {
            key.state
        } else {
            match self.read_owned_key(&row.account.id, key.slot, Interaction::NotAllowed) {
                Ok(Some(_)) => key.state,
                Ok(None) => AccountKeyState::Missing,
                Err(KeyStoreError::Rejected) => AccountKeyState::Rejected,
                Err(KeyStoreError::Locked | KeyStoreError::Unavailable) => AccountKeyState::Locked,
            }
        };
        if key.state != AccountKeyState::Stored {
            row.account.payer_ref = None;
        }
    }

    pub(crate) fn key_for_launch(&self, row: &AccountRecord) -> Result<SecretValue> {
        let key = key_metadata(row)?;
        self.require_start_key(row)?;
        self.read_owned_key(&row.account.id, key.slot, Interaction::NotAllowed)
            .map_err(store_failure)?
            .ok_or_else(|| unusable(&row.account.id, "key_missing"))
    }

    pub(super) fn delete_owned_key(&self, row: &mut AccountRecord) -> Result<()> {
        if let Some(key) = &mut row.account.key {
            let secrets = self.platform.secrets.as_ref();
            let entries = secrets
                .list(Interaction::Allowed)
                .map_err(|cause| store_failure(cause.into()))?;
            if entries.partial {
                return Err(store_failure(KeyStoreError::Locked));
            }
            let prefix = format!("account-key:{}:", row.account.id);
            for entry in entries.keys {
                if let Some(slot) = entry.account.strip_prefix(&prefix)
                    && let Ok(slot) = Uuid::parse_str(slot)
                    && Some(slot) != key.slot
                {
                    self.account_key_slot(&row.account.id, slot)
                        .delete(Interaction::Allowed)
                        .map_err(store_failure)?;
                }
            }
            if let Some(slot) = key.slot {
                self.account_key_slot(&row.account.id, slot)
                    .delete(Interaction::Allowed)
                    .map_err(store_failure)?;
                key.slot = None;
            }
            key.state = AccountKeyState::Missing;
            row.account.payer_ref = None;
        }
        Ok(())
    }

    pub(crate) fn account_key_add(
        &self,
        receipt: &Receipt,
        principal: &Principal,
        args: &KeyAddArgs,
    ) -> Result<JsonObject> {
        secure_channel(principal)?;
        require_launch_available(args.client, ADD)?;
        let _mutation = self
            .accounts
            .key_mutation
            .lock()
            .expect("key mutation lock");
        let handle = self.store_handle().ok_or_else(internal)?;
        if let Some(replayed) = receipt.check(&*handle.lock().expect("store poisoned"))? {
            return Ok(replayed);
        }
        let secret = args.key.value();
        let label = args.label.clone().unwrap_or_else(|| match args.client {
            AccountClient::ClaudeCode => "Anthropic API".into(),
            _ => "OpenAI API".into(),
        });
        key_store::validate(secret).map_err(store_failure)?;
        if label
            .as_bytes()
            .windows(secret.len())
            .any(|part| part == secret.expose())
        {
            return Err(invalid("/args/label", "key_in_label"));
        }
        let CheckedModels { payer_ref, models } =
            self.check_submitted_models(args.client, secret)?;

        let id = Uuid::now_v7().to_string();
        let receipt = scoped(receipt, &id);
        let progress = progress();
        {
            let mut store = handle.lock().expect("store poisoned");
            let _pass = self
                .lan
                .fence
                .pass(principal)
                .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
            if let Some(replayed) = receipt.admit(&mut store, &progress, &[])? {
                return Ok(replayed);
            }
        }

        let dir = self
            .accounts_dir()
            .join(args.client.storage_name())
            .join(&id);
        let slot_id = receipt.request.op_id;
        let slot = self.account_key_slot(&id, slot_id);
        let created = self
            .created_account_home(args.client, &id, ADD)
            .and_then(|home| {
                slot.write(&label, secret, Interaction::Allowed)
                    .map_err(store_failure)?;
                Ok(home)
            });
        let home = match created {
            Ok(home) => home,
            Err(failure) => {
                let _ = std::fs::remove_dir_all(dir);
                let mut store = handle.lock().expect("store poisoned");
                return Err(self.fail_account_write(&mut store, &receipt, &progress, failure));
            }
        };

        let at = now();
        let mut row = new_account(args.client, label, AccountKind::ApiKey, home, at);
        row.account.id = id;
        row.account.home.origin = HomeOrigin::Created;
        row.account.projection = Projection::Ade;
        row.account.key = Some(stored_key(at, slot_id, None));
        row.account.payer_ref = payer_ref;
        let mut store = handle.lock().expect("store poisoned");
        let saved = (|| {
            row.account.is_default = !store
                .registered_accounts()
                .map_err(|cause| {
                    self.fail_account_write(&mut store, &receipt, &progress, store_error(cause))
                })?
                .iter()
                .any(|other| other.account.client == args.client);
            let result = object(KeyAdded {
                account: row.account.clone(),
                payer: Payer::Key,
                models: models.clone(),
            });
            self.finish_account_write(
                &mut store,
                &receipt,
                &progress,
                &result,
                &[Change::PutAccount(&row)],
            )?;
            Ok(result)
        })();
        let result = match saved {
            Ok(result) => result,
            Err(failure) => {
                drop(store);
                let removed = slot.delete(Interaction::NotAllowed);
                let _ = std::fs::remove_dir_all(dir);
                return Err(removed.map_or_else(store_failure, |()| failure));
            }
        };
        self.remember_key_models(&row, models);
        self.added(&row, None);
        Ok(result)
    }

    pub(crate) fn account_key_check(&self, principal: &Principal, id: &str) -> Result<KeyChecked> {
        let _mutation = self
            .accounts
            .key_mutation
            .lock()
            .expect("key mutation lock");
        let handle = self.store_handle().ok_or_else(internal)?;
        let row = {
            let store = handle.lock().expect("store poisoned");
            get_key_account(&store, id)?
        };
        let secret = self.read_owned_key(id, key_metadata(&row)?.slot, Interaction::Allowed);
        let (checked, state) = match secret {
            Ok(Some(secret)) => match self.check_key_models(row.account.client, &secret) {
                Ok(models) => (Ok(models), AccountKeyState::Stored),
                Err(failure @ ModelCatalogError::AuthRequired) => {
                    (Err(vendor_failure(failure)), AccountKeyState::Rejected)
                }
                Err(failure) => return Err(vendor_failure(failure)),
            },
            Ok(None) => (Err(unusable(id, "key_missing")), AccountKeyState::Missing),
            Err(KeyStoreError::Locked) => (
                Err(store_failure(KeyStoreError::Locked)),
                AccountKeyState::Locked,
            ),
            Err(KeyStoreError::Rejected) => (
                Err(store_failure(KeyStoreError::Rejected)),
                AccountKeyState::Rejected,
            ),
            Err(failure) => return Err(store_failure(failure)),
        };

        let mut store = handle.lock().expect("store poisoned");
        let _pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        let mut row = get_key_account(&store, id)?;
        let at = now();
        let mut key = key_metadata(&row)?.clone();
        key.checked_at = timestamp(at);
        key.state = state;
        row.account.key = Some(key.clone());
        row.account.payer_ref = checked
            .as_ref()
            .ok()
            .and_then(|answer| answer.payer_ref.clone());
        row.touch(at);
        store
            .change_accounts(&[Change::PutAccount(&row)])
            .map_err(store_error)?;
        // Checking may have unlocked the collection since a retirement was deferred.
        if let Ok(pending) = store.operations_for_recovery() {
            for operation in pending {
                if is_key_retirement(&operation)
                    && operation
                        .request
                        .target
                        .as_ref()
                        .is_some_and(|target| target.id == id)
                {
                    let _ = self.finish_key_retirement(&mut store, &operation);
                }
            }
        }
        if let Ok(checked) = &checked {
            self.remember_key_models(&row, checked.models.clone());
        } else {
            self.forget_key_models(id);
        }
        self.publish_account(row, false);
        checked.map(|checked| KeyChecked {
            payer: Payer::Key,
            models: checked.models,
            key,
        })
    }

    pub(crate) fn account_key_replace(
        &self,
        receipt: &Receipt,
        principal: &Principal,
        args: &KeyReplaceArgs,
    ) -> Result<JsonObject> {
        secure_channel(principal)?;
        let _mutation = self
            .accounts
            .key_mutation
            .lock()
            .expect("key mutation lock");
        let handle = self.store_handle().ok_or_else(internal)?;
        let id = &args.account_id;
        let receipt = scoped(receipt, id);
        let row = {
            let mut store = handle.lock().expect("store poisoned");
            match receipt.check(&*store) {
                Ok(Some(replayed)) => return Ok(replayed),
                Ok(None) => {}
                Err(failure) if failure.code == ErrorCode::OpInProgress => {
                    let pending = store
                        .operation_row(receipt.request.op_id)
                        .map_err(store_error)?;
                    if let Some(pending) = pending.filter(is_key_retirement) {
                        return self.finish_key_retirement(&mut store, &pending);
                    }
                    return Err(failure);
                }
                Err(failure) => return Err(failure),
            }
            get_key_account(&store, id)?
        };
        let secret = args.key.value();
        let CheckedModels { payer_ref, models } =
            self.check_submitted_models(row.account.client, secret)?;
        // The old entry stays selected until the account row and receipt commit together.
        let previous = key_metadata(&row)?.clone();
        let slot_id = receipt.request.op_id;
        let slot = self.account_key_slot(id, slot_id);
        let progress = progress();
        {
            let mut store = handle.lock().expect("store poisoned");
            let _pass = self
                .lan
                .fence
                .pass(principal)
                .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
            if let Some(replayed) = receipt.admit(&mut store, &progress, &[])? {
                return Ok(replayed);
            }
        }
        if let Err(failure) = slot.write(&row.account.label, secret, Interaction::Allowed) {
            let mut store = handle.lock().expect("store poisoned");
            return Err(self.fail_account_write(
                &mut store,
                &receipt,
                &progress,
                store_failure(failure),
            ));
        }

        let mut store = handle.lock().expect("store poisoned");
        let mut row = get_key_account(&store, id)?;
        let at = now();
        row.account.key = Some(stored_key(at, slot_id, Some(previous.added_at)));
        row.account.payer_ref = payer_ref;
        row.touch(at);
        let result = object(KeyAdded {
            account: row.account.clone(),
            payer: Payer::Key,
            models: models.clone(),
        });
        let mut retiring = progress.clone();
        retiring.phase = Some(RETIRING_KEY.into());
        retiring.plan = Some(object(KeyReplacement {
            previous_slot: previous.slot,
            result,
        }));
        if let Err(cause) = store.update_operation(
            receipt.request.op_id,
            &retiring,
            None,
            at,
            &[Change::PutAccount(&row)],
        ) {
            let _ = slot.delete(Interaction::NotAllowed);
            return Err(self.fail_account_write(
                &mut store,
                &receipt,
                &progress,
                store_error(cause),
            ));
        }
        self.remember_key_models(&row, models);
        self.publish_account(row, false);
        let pending = store
            .operation_row(receipt.request.op_id)
            .map_err(store_error)?
            .ok_or_else(internal)?;
        let result = self.finish_key_retirement(&mut store, &pending);
        if result.is_err() {
            self.retry_key_retirement(receipt.request.op_id);
        }
        result
    }

    pub(crate) fn account_key_remove(
        &self,
        receipt: &Receipt,
        principal: &Principal,
        id: &str,
    ) -> Result<JsonObject> {
        let _mutation = self
            .accounts
            .key_mutation
            .lock()
            .expect("key mutation lock");
        let handle = self.store_handle().ok_or_else(internal)?;
        let receipt = scoped(receipt, id);
        let progress = progress();
        {
            let mut store = handle.lock().expect("store poisoned");
            let _pass = self
                .lan
                .fence
                .pass(principal)
                .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
            if let Some(replayed) = receipt.check(&*store)? {
                return Ok(replayed);
            }
            get_key_account(&store, id)?;
            if !store
                .account_live_terminals(id)
                .map_err(store_error)?
                .is_empty()
            {
                return Err(unusable(id, "key_in_use"));
            }
            if let Some(replayed) = receipt.admit(&mut store, &progress, &[])? {
                return Ok(replayed);
            }
        }
        let mut store = handle.lock().expect("store poisoned");
        let mut row = get_key_account(&store, id)?;
        if let Err(failure) = self.delete_owned_key(&mut row) {
            return Err(self.fail_account_write(&mut store, &receipt, &progress, failure));
        }
        let at = now();
        let mut key = key_metadata(&row)?.clone();
        key.checked_at = timestamp(at);
        key.state = AccountKeyState::Missing;
        row.account.key = Some(key);
        row.account.payer_ref = None;
        row.touch(at);
        let result = object(AccountResult {
            account: row.account.clone(),
        });
        self.finish_account_write(
            &mut store,
            &receipt,
            &progress,
            &result,
            &[Change::PutAccount(&row)],
        )?;
        self.forget_key_models(id);
        self.publish_account(row, false);
        Ok(result)
    }

    fn check_submitted_models(
        &self,
        client: AccountClient,
        key: &SecretValue,
    ) -> Result<CheckedModels> {
        key_store::validate(key).map_err(store_failure)?;
        match client {
            AccountClient::ClaudeCode | AccountClient::Codex => {
                self.check_key_models(client, key).map_err(vendor_failure)
            }
            _ => Err(invalid("/args/client", "not_a_key_account")),
        }
    }

    fn account_key_slot(&self, id: &str, slot: Uuid) -> AccountKeySlot<'_> {
        AccountKeySlot::new(self.platform.secrets.as_ref(), id, slot)
    }

    fn read_owned_key(
        &self,
        id: &str,
        slot: Option<Uuid>,
        interaction: Interaction,
    ) -> std::result::Result<Option<SecretValue>, KeyStoreError> {
        match slot {
            Some(slot) => self.account_key_slot(id, slot).read(interaction),
            None => Ok(None),
        }
    }

    fn finish_key_retirement(
        &self,
        store: &mut Store,
        operation: &OperationRecord,
    ) -> Result<JsonObject> {
        let target = operation.request.target.as_ref().ok_or_else(internal)?;
        let plan = operation.progress.plan.as_ref().ok_or_else(internal)?;
        let replacement: KeyReplacement =
            serde_json::from_value(serde_json::Value::Object(plan.clone()))
                .map_err(|_| internal())?;
        if let Some(previous) = replacement.previous_slot
            && self
                .account_key_slot(&target.id, previous)
                .delete(Interaction::NotAllowed)
                .is_err()
        {
            self.trace("account.key_cleanup_pending");
            return Err(key_retirement_pending());
        }
        let receipt = Receipt {
            request: operation.request.clone(),
        };
        let completion = Completion::Succeeded(replacement.result.clone());
        store
            .update_operation(
                receipt.request.op_id,
                &progress(),
                Some(&completion),
                now(),
                &[],
            )
            .map_err(|_| key_retirement_pending())?;
        self.publish_account_receipt(store, &receipt);
        Ok(replacement.result)
    }

    fn retry_key_retirement(&self, id: Uuid) {
        let Some(service) = self.self_weak.get().cloned() else {
            return;
        };
        let _ = std::thread::Builder::new()
            .name("account-key-retirement".into())
            .spawn(move || {
                for delay in [1, 5, 30] {
                    std::thread::sleep(std::time::Duration::from_secs(delay));
                    let Some(service) = service.upgrade() else {
                        return;
                    };
                    let _mutation = service
                        .accounts
                        .key_mutation
                        .lock()
                        .expect("key mutation lock");
                    let Some(store) = service.store_handle() else {
                        return;
                    };
                    let mut store = store.lock().expect("store poisoned");
                    match store.operation_row(id) {
                        Ok(Some(row)) if is_key_retirement(&row) => {
                            if service.finish_key_retirement(&mut store, &row).is_ok() {
                                return;
                            }
                        }
                        Ok(_) => return,
                        Err(_) => continue,
                    }
                }
            });
    }

    pub(crate) fn recover_key_retirement(
        &self,
        store: &mut Store,
        operation: &OperationRecord,
    ) -> bool {
        if !is_key_retirement(operation) {
            return false;
        }
        if self.finish_key_retirement(store, operation).is_err() {
            self.retry_key_retirement(operation.request.op_id);
        }
        true
    }

    pub(crate) fn recover_pending_key(
        &self,
        store: &Store,
        operation: &OperationRecord,
    ) -> std::result::Result<bool, StoreError> {
        let adding = operation.request.op == ADD;
        if !adding && operation.request.op != REPLACE {
            return Ok(true);
        }
        let Some(target) = &operation.request.target else {
            return Ok(true);
        };
        if Uuid::parse_str(&target.id).is_err() {
            return Ok(true);
        }
        let selected = store
            .account(&target.id)?
            .and_then(|row| row.account.key?.slot);
        let slot = operation.request.op_id;
        if selected != Some(slot)
            && self
                .account_key_slot(&target.id, slot)
                .delete(Interaction::NotAllowed)
                .is_err()
        {
            self.trace("account.key_cleanup_pending");
            return Ok(false);
        }
        if adding && selected.is_none() {
            for client in [AccountClient::ClaudeCode, AccountClient::Codex] {
                let path = self
                    .accounts_dir()
                    .join(client.storage_name())
                    .join(&target.id);
                let _ = std::fs::remove_dir_all(path);
            }
        }
        Ok(true)
    }

    /// Clean up stages whose writes this database can identify. An older backup can
    /// share account IDs with a newer database that has since rotated its key.
    pub(crate) fn clean_account_key_entries(
        &self,
        store: &Store,
    ) -> std::result::Result<(), StoreError> {
        let secrets = self.platform.secrets.as_ref();
        if let Ok(list) = secrets.list(Interaction::NotAllowed) {
            for entry in list.keys {
                let Some((id, slot)) = entry
                    .account
                    .strip_prefix("account-key:")
                    .and_then(|name| name.split_once(':'))
                else {
                    continue;
                };
                let Ok(slot) = Uuid::parse_str(slot) else {
                    continue;
                };
                let known = store.operation_row(slot)?.is_some_and(|operation| {
                    matches!(operation.request.op.as_str(), ADD | REPLACE)
                        && operation
                            .request
                            .target
                            .is_some_and(|target| target.kind == "account" && target.id == id)
                });
                if !known {
                    continue;
                }
                let selected = store.account(id)?.and_then(|row| row.account.key?.slot);
                if selected != Some(slot)
                    && secrets.delete(&entry, Interaction::NotAllowed).is_err()
                {
                    self.trace("account.key_cleanup_pending");
                }
            }
        }
        Ok(())
    }
}

fn is_key_retirement(operation: &OperationRecord) -> bool {
    operation.finished.is_none()
        && operation.request.op == REPLACE
        && operation.progress.phase.as_deref() == Some(RETIRING_KEY)
}

fn key_retirement_pending() -> Error<ErrorCode> {
    let mut failure = error(
        ErrorCode::OpInProgress,
        "The previous key still needs to be removed",
        true,
        json!({}),
    );
    failure.admitted = true;
    failure
}

fn get_key_account(store: &crate::store::Store, id: &str) -> Result<AccountRecord> {
    let row = get(store, id)?;
    key_metadata(&row)?;
    Ok(row)
}

fn key_metadata(row: &AccountRecord) -> Result<&AccountKey> {
    row.account
        .key
        .as_ref()
        .ok_or_else(|| invalid("/args/account_id", "not_a_key_account"))
}

fn secure_channel(principal: &Principal) -> Result<()> {
    match principal.via {
        AuthScheme::Peer | AuthScheme::RemoteSession | AuthScheme::LoopbackToken => Ok(()),
        _ => Err(key_unusable("insecure_channel")),
    }
}

fn scoped(receipt: &Receipt, id: &str) -> Receipt {
    let mut request = receipt.request.clone();
    request.target = Some(OperationTarget {
        kind: "account".into(),
        id: id.into(),
    });
    Receipt { request }
}

fn stored_key(at: i64, slot: Uuid, added_at: Option<String>) -> AccountKey {
    let at = timestamp(at);
    AccountKey {
        state: AccountKeyState::Stored,
        added_at: added_at.unwrap_or_else(|| at.clone()),
        checked_at: at,
        slot: Some(slot),
    }
}

fn store_failure(failure: KeyStoreError) -> Error<ErrorCode> {
    key_unusable(match failure {
        KeyStoreError::Rejected => "rejected",
        KeyStoreError::Locked => "store_locked",
        KeyStoreError::Unavailable => "store_unavailable",
    })
}

fn vendor_failure(failure: ModelCatalogError) -> Error<ErrorCode> {
    key_unusable(match failure {
        ModelCatalogError::AuthRequired => "rejected",
        ModelCatalogError::AccessDenied => "no_permission",
        _ => "vendor_silent",
    })
}

fn key_unusable(reason: &'static str) -> Error<ErrorCode> {
    error(
        ErrorCode::KeyUnusable,
        "The API key cannot be used",
        false,
        json!({"reason": reason}),
    )
}
