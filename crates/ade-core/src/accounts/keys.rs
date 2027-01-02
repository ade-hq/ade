//! Lifecycle of an API key supplied in the Accounts window.

use std::{collections::HashMap, sync::Mutex, time::Duration};

use ade_platform::{Interaction, SecretValue};
use serde::{Deserialize, Serialize};
use serde_json::json;
use subtle::ConstantTimeEq;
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
            KeyVendor, PendingKeyAdd, PreviousKeyUse, REPLACE,
        },
        accounts::{
            AccountClient, AccountKind, AccountResult, HomeOrigin, ModelCatalogError, Payer,
            Projection,
        },
        common::{AuthScheme, Error, ErrorCode, Principal},
    },
};

const RETIRING_KEY: &str = "retiring_previous_key";
const RETIRING_KEY_LOCKED: &str = "retiring_previous_key_store_locked";
// In hosted run 52201280715 the first Claude request with the new key arrived at about 65 s.
const PREVIOUS_KEY_NOTICE_MS: i64 = 70_000;

pub(super) fn require_idle_key(store: &Store, id: &str) -> Result<()> {
    let terminals = store.account_live_terminals(id).map_err(store_error)?;
    let Some(terminal) = terminals.first() else {
        return Ok(());
    };
    let (is_role, names) = store.account_terminal_name(terminal).map_err(store_error)?;
    let holder = match (is_role, names.name, names.project) {
        (true, Some(name), Some(project)) => {
            json!({"kind": "role", "name": name, "project": project})
        }
        (false, Some(name), _) => json!({"kind": "terminal", "name": name}),
        _ => serde_json::Value::Null,
    };
    Err(error(
        ErrorCode::AccountUnusable,
        "A terminal still uses this key",
        false,
        json!({
            "account_id": id,
            "reason": "key_in_use",
            "holder": holder,
            "other_holders": terminals.len() - 1
        }),
    ))
}

#[derive(Deserialize, Serialize)]
struct KeyReplacement {
    previous_slot: Option<Uuid>,
    result: JsonObject,
}

#[derive(PartialEq, Eq)]
struct PendingCleanup {
    account: String,
    adding: bool,
    vendor: Option<KeyVendor>,
}

#[derive(Default)]
pub(super) struct KeyAccess {
    seen: HashMap<String, (Uuid, AccountKeyState)>,
    cleanup: HashMap<Uuid, PendingCleanup>,
    // All owner key mutations are serialized by key_mutation.
    removing: Option<String>,
}

pub(super) struct KeyRemoval<'a>(&'a Mutex<KeyAccess>);

impl Drop for KeyRemoval<'_> {
    fn drop(&mut self) {
        self.0.lock().expect("key access poisoned").removing = None;
    }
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
        if self.key_is_being_removed(&row.account.id) {
            return Some("key_removing");
        }
        let mut observed = row.clone();
        self.observe_owned_key(&mut observed);
        super::unusable_reason(&observed.account)
    }

    fn key_is_being_removed(&self, id: &str) -> bool {
        self.accounts
            .key_access
            .lock()
            .expect("key access poisoned")
            .removing
            .as_deref()
            == Some(id)
    }

    pub(super) fn observe_owned_key(&self, row: &mut AccountRecord) {
        let Some(key) = row.account.key.as_mut() else {
            return;
        };
        let access = self
            .accounts
            .key_access
            .lock()
            .expect("key access poisoned");
        if key.state != AccountKeyState::Missing
            && let Some((slot, state)) = access.seen.get(&row.account.id)
            && key.slot == Some(*slot)
            && (*state != AccountKeyState::Stored || key.state == AccountKeyState::Locked)
        {
            key.state = *state;
        }
        key.cleanup_op_id = access
            .cleanup
            .iter()
            .filter(|(_, pending)| !pending.adding && pending.account == row.account.id)
            .map(|(id, _)| *id)
            .min();
        key.cleanup_pending = key.cleanup_op_id.is_some();
        if key.state != AccountKeyState::Stored {
            row.account.payer_ref = None;
        }
    }

    pub(super) fn pending_key_adds(&self, client: Option<AccountClient>) -> Vec<PendingKeyAdd> {
        let access = self
            .accounts
            .key_access
            .lock()
            .expect("key access poisoned");
        let mut pending: Vec<_> = access
            .cleanup
            .iter()
            .filter(|(_, pending)| {
                pending.adding
                    && client.is_none_or(|client| {
                        pending.vendor.is_some() && key_vendor(client) == pending.vendor
                    })
            })
            .map(|(id, pending)| PendingKeyAdd {
                op_id: *id,
                vendor: pending.vendor,
            })
            .collect();
        pending.sort_unstable_by_key(|key| key.op_id);
        pending
    }

    pub(super) fn block_key_starts(&self, id: &str) -> KeyRemoval<'_> {
        self.accounts
            .key_access
            .lock()
            .expect("key access poisoned")
            .removing = Some(id.into());
        KeyRemoval(&self.accounts.key_access)
    }

    fn remember_key_access(&self, id: &str, slot: Uuid, state: AccountKeyState) {
        self.accounts
            .key_access
            .lock()
            .expect("key access poisoned")
            .seen
            .insert(id.into(), (slot, state));
    }

    pub(super) fn forget_key_access(&self, id: &str) {
        self.accounts
            .key_access
            .lock()
            .expect("key access poisoned")
            .seen
            .remove(id);
    }

    pub(crate) fn refresh_account_key(
        &self,
        store: &Mutex<Store>,
        id: &str,
    ) -> std::result::Result<(), StoreError> {
        let row = store.lock().expect("store poisoned").account(id)?;
        let Some(key) = row.and_then(|row| row.account.key) else {
            return Ok(());
        };
        let Some(slot) = key.slot else { return Ok(()) };
        if key.state == AccountKeyState::Missing {
            return Ok(());
        }
        let prior = {
            let access = self
                .accounts
                .key_access
                .lock()
                .expect("key access poisoned");
            if access.removing.as_deref() == Some(id) {
                return Ok(());
            }
            access.seen.get(id).copied()
        };
        let state = self.probe_key_access(id, slot);
        let store = store.lock().expect("store poisoned");
        if store.account(id)?.and_then(|row| row.account.key).as_ref() == Some(&key) {
            let mut access = self
                .accounts
                .key_access
                .lock()
                .expect("key access poisoned");
            if access.removing.as_deref() != Some(id) && access.seen.get(id).copied() == prior {
                access.seen.insert(id.into(), (slot, state));
            }
        }
        Ok(())
    }

    pub(crate) fn refresh_startup_keys(
        &self,
        store: &Mutex<Store>,
    ) -> std::result::Result<(), StoreError> {
        let accounts = store.lock().expect("store poisoned").accounts()?;
        let mut locked = false;
        for row in accounts {
            let Some(key) = row
                .account
                .key
                .filter(|key| key.state != AccountKeyState::Missing)
            else {
                continue;
            };
            let Some(slot) = key.slot else { continue };
            let state = if locked {
                AccountKeyState::Locked
            } else {
                self.probe_key_access(&row.account.id, slot)
            };
            locked |= state == AccountKeyState::Locked;
            self.remember_key_access(&row.account.id, slot, state);
        }
        Ok(())
    }

    fn probe_key_access(&self, id: &str, slot: Uuid) -> AccountKeyState {
        match self.read_owned_key(id, Some(slot), Interaction::NotAllowed) {
            Ok(Some(_)) => AccountKeyState::Stored,
            Ok(None) => AccountKeyState::Missing,
            Err(KeyStoreError::Rejected) => AccountKeyState::Rejected,
            Err(KeyStoreError::Locked | KeyStoreError::Unavailable) => AccountKeyState::Locked,
        }
    }

    pub(crate) fn key_for_launch(&self, row: &AccountRecord) -> Result<SecretValue> {
        let key = key_metadata(row)?;
        self.require_start_key(row)?;
        self.read_owned_key(&row.account.id, key.slot, Interaction::NotAllowed)
            .map_err(store_failure)?
            .ok_or_else(|| unusable(&row.account.id, "key_missing"))
    }

    pub(crate) fn key_for_unattended_check(
        &self,
        account: &str,
        slot: Uuid,
    ) -> Option<SecretValue> {
        self.read_owned_key(account, Some(slot), Interaction::NotAllowed)
            .ok()
            .flatten()
    }

    pub(super) fn delete_owned_key_entries(
        &self,
        store: &Mutex<Store>,
        row: &AccountRecord,
    ) -> Result<()> {
        if let Some(key) = &row.account.key {
            self.retry_account_cleanup(store, &row.account.id)?;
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
                self.remember_key_access(&row.account.id, slot, AccountKeyState::Missing);
            }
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
        let secret = args.key.value();
        let replay = receipt.check(&*handle.lock().expect("store poisoned"))?;
        if let Some(result) = replay {
            return self.replay_key_result(&handle, receipt, result, secret);
        }
        let label = args.label.clone().unwrap_or_else(|| match args.client {
            AccountClient::ClaudeCode => "Anthropic API".into(),
            _ => "OpenAI API".into(),
        });
        key_store::validate(secret).map_err(store_failure)?;
        if key_in_label(&label, secret) {
            return Err(invalid("/args/label", "key_in_label"));
        }
        let mut checked = self.check_submitted_models(args.client, secret)?;

        let id = Uuid::now_v7().to_string();
        let receipt = scoped(receipt, &id);
        let progress = progress();
        let replay = {
            let mut store = handle.lock().expect("store poisoned");
            let _pass = self
                .lan
                .fence
                .pass(principal)
                .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
            receipt.admit(&mut store, &progress, &[])?
        };
        if let Some(result) = replay {
            return self.replay_key_result(&handle, &receipt, result, secret);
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
        row.account.payer_ref = checked.payer_ref.take();
        let result = object(KeyAdded {
            account: row.account.clone(),
            payer: Payer::Key,
            models: checked.models.clone(),
            models_error: checked.models_error,
        });
        let completion = Completion::Succeeded(result.clone());
        let mut store = handle.lock().expect("store poisoned");
        if let Err(cause) = store.update_operation(
            receipt.request.op_id,
            &progress,
            Some(&completion),
            at,
            &[Change::PutAccount(&row)],
        ) {
            drop(store);
            self.discard_failed_key_write(&handle, &receipt);
            return Err(store_error(cause));
        }
        self.publish_account_receipt(&store, &receipt);
        self.remember_key_access(&row.account.id, slot_id, AccountKeyState::Stored);
        self.remember_key_models(&row, &checked);
        self.added(&row, None);
        Ok(result)
    }

    pub(crate) fn account_key_check(&self, principal: &Principal, id: &str) -> Result<KeyChecked> {
        self.check_account_key(principal, id, None)
    }

    pub(super) fn check_account_key(
        &self,
        principal: &Principal,
        id: &str,
        expected_slot: Option<Uuid>,
    ) -> Result<KeyChecked> {
        let requested_at = now();
        let handle = self.store_handle().ok_or_else(internal)?;
        let admitted_slot = {
            let store = handle.lock().expect("store poisoned");
            key_metadata(&get_key_account(&store, id)?)?.slot
        };
        let _mutation = self
            .accounts
            .key_mutation
            .lock()
            .expect("key mutation lock");
        let row = {
            let store = handle.lock().expect("store poisoned");
            get_key_account(&store, id)?
        };
        let slot = key_metadata(&row)?.slot;
        if slot != admitted_slot || expected_slot.is_some() && expected_slot != slot {
            return Err(unusable(id, "key_missing"));
        }
        let secret = self.read_owned_key(id, slot, Interaction::Allowed);
        let (checked, state) = match secret {
            Ok(Some(secret)) => match self.check_key_models(row.account.client, &secret) {
                Ok(models) => (Ok(models), AccountKeyState::Stored),
                Err(failure) if failure.why == ModelCatalogError::AuthRequired => {
                    (Err(vendor_failure(failure.why)), AccountKeyState::Rejected)
                }
                Err(failure) => {
                    let error = vendor_failure(failure.why);
                    let pass = self
                        .lan
                        .fence
                        .pass(principal)
                        .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
                    if let Some(slot) = slot {
                        self.remember_key_access(id, slot, AccountKeyState::Stored);
                    }
                    self.record_key_models(&row, Err(failure));
                    self.publish_account(row, false);
                    drop(pass);
                    let _ = self.retry_account_cleanup(&handle, id);
                    return Err(error);
                }
            },
            Ok(None) => (Err(unusable(id, "key_missing")), AccountKeyState::Missing),
            Err(failure @ KeyStoreError::Locked) => {
                let _pass = self
                    .lan
                    .fence
                    .pass(principal)
                    .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
                if let Some(slot) = key_metadata(&row)?.slot {
                    self.remember_key_access(id, slot, AccountKeyState::Locked);
                }
                self.publish_account(row, false);
                return Err(store_failure(failure));
            }
            Err(KeyStoreError::Rejected) => (
                Err(store_failure(KeyStoreError::Rejected)),
                AccountKeyState::Rejected,
            ),
            Err(failure) => return Err(store_failure(failure)),
        };

        let mut store = handle.lock().expect("store poisoned");
        let pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        let mut row = get_key_account(&store, id)?;
        let at = now();
        let mut key = key_metadata(&row)?.clone();
        if key.slot != slot {
            return Err(unusable(id, "key_missing"));
        }
        let proven = checked.is_ok();
        if proven
            && key
                .check_requested_at
                .is_none_or(|prior| requested_at > prior)
        {
            key.check_requested_at = Some(requested_at);
            key.check_accepted_at = Some(at);
        }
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
        if let Some(slot) = key.slot {
            self.remember_key_access(id, slot, state);
        }
        if let Ok(checked) = &checked {
            self.remember_key_models(&row, checked);
        } else {
            self.forget_key_models(id);
        }
        self.publish_account(row.clone(), false);
        if proven {
            self.pty.owned_key_repaired(self, &mut store, id);
        }
        drop(store);
        drop(pass);
        // The new key's check has its own result. A held retirement remains in its receipt.
        let _ = self.retry_account_cleanup(&handle, id);
        self.observe_owned_key(&mut row);
        checked.map(|checked| KeyChecked {
            payer: Payer::Key,
            models: checked.models,
            models_error: checked.models_error,
            key: row.account.key.expect("checked key account"),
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
        let secret = args.key.value();
        let row = {
            let store = handle.lock().expect("store poisoned");
            match receipt.check(&*store) {
                Ok(Some(result)) => {
                    drop(store);
                    return self.replay_key_result(&handle, &receipt, result, secret);
                }
                Ok(None) => {}
                Err(failure) if failure.code == ErrorCode::OpInProgress => {
                    let pending = store
                        .operation_row(receipt.request.op_id)
                        .map_err(store_error)?;
                    if let Some(pending) = pending.filter(is_key_retirement) {
                        drop(store);
                        self.verify_key_replay(&handle, &receipt, id, secret)?;
                        self.remember_key_access(
                            id,
                            receipt.request.op_id,
                            AccountKeyState::Stored,
                        );
                        let row = get_key_account(&handle.lock().expect("store poisoned"), id)?;
                        self.publish_account(row, false);
                        return self.finish_key_retirement(&handle, &pending, Interaction::Allowed);
                    }
                    return Err(failure);
                }
                Err(failure) => return Err(failure),
            }
            get_key_account(&store, id)?
        };
        self.retry_account_cleanup(&handle, id)?;
        let mut checked = self.check_submitted_models(row.account.client, secret)?;
        // The old entry stays selected until the account row and receipt commit together.
        let previous = key_metadata(&row)?.clone();
        let slot_id = receipt.request.op_id;
        let slot = self.account_key_slot(id, slot_id);
        let progress = progress();
        let replay = {
            let mut store = handle.lock().expect("store poisoned");
            let _pass = self
                .lan
                .fence
                .pass(principal)
                .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
            receipt.admit(&mut store, &progress, &[])?
        };
        if let Some(result) = replay {
            return self.replay_key_result(&handle, &receipt, result, secret);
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
        let mut key = stored_key(at, slot_id, Some(previous.added_at));
        key.replaced_at = Some(at);
        let terminals = self.pty.terminals_on_owned_key(&row);
        if !terminals.is_empty() {
            key.previous_key_use = Some(PreviousKeyUse {
                until: timestamp(at + PREVIOUS_KEY_NOTICE_MS),
                terminals,
            });
        }
        row.account.key = Some(key);
        row.account.payer_ref = checked.payer_ref.take();
        row.touch(at);
        let spending = super::spending::suspend_after_key_change(&mut row.account, true);
        let result = object(KeyAdded {
            account: row.account.clone(),
            payer: Payer::Key,
            models: checked.models.clone(),
            models_error: checked.models_error,
        });
        let mut retiring = progress.clone();
        retiring.phase = Some(RETIRING_KEY.into());
        retiring.plan = Some(object(KeyReplacement {
            previous_slot: previous.slot,
            result,
        }));
        let mut changes = vec![Change::PutAccount(&row)];
        if let Some(terms) = &spending {
            changes.push(Change::PutAccountSpending {
                account_id: id,
                terms,
                key_slot: Some(slot_id),
                consent: None,
            });
        }
        if let Err(cause) =
            store.update_operation(receipt.request.op_id, &retiring, None, at, &changes)
        {
            drop(store);
            self.discard_failed_key_write(&handle, &receipt);
            return Err(store_error(cause));
        }
        self.remember_key_access(id, slot_id, AccountKeyState::Stored);
        self.remember_key_models(&row, &checked);
        self.publish_account(row, false);
        self.pty.owned_key_repaired(self, &mut store, id);
        let pending = store
            .operation_row(receipt.request.op_id)
            .map_err(store_error)?
            .ok_or_else(internal)?;
        drop(store);
        let result = self.finish_key_retirement(&handle, &pending, Interaction::Allowed);
        if result.is_err() {
            self.retry_key_cleanup(receipt.request.op_id);
        }
        result
    }

    fn replay_key_result(
        &self,
        handle: &Mutex<Store>,
        receipt: &Receipt,
        result: JsonObject,
        submitted: &SecretValue,
    ) -> Result<JsonObject> {
        let id = result
            .get("account")
            .and_then(|account| account.get("id"))
            .and_then(serde_json::Value::as_str)
            .ok_or_else(internal)?;
        self.verify_key_replay(handle, receipt, id, submitted)?;
        Ok(result)
    }

    fn verify_key_replay(
        &self,
        handle: &Mutex<Store>,
        receipt: &Receipt,
        id: &str,
        submitted: &SecretValue,
    ) -> Result<()> {
        let conflict = || {
            error(
                ErrorCode::OpIdConflict,
                "The submitted key does not match the key saved by this operation",
                false,
                json!({"op": receipt.request.op, "reason": "key_replay_changed"}),
            )
        };
        let row = handle
            .lock()
            .expect("store poisoned")
            .account(id)
            .map_err(store_error)?;
        let slot = receipt.request.op_id;
        if row.and_then(|row| row.account.key).and_then(|key| key.slot) != Some(slot) {
            return Err(conflict());
        }
        let saved = self
            .account_key_slot(id, slot)
            .read(Interaction::Allowed)
            .map_err(store_failure)?;
        let _pass = self
            .lan
            .fence
            .pass(&receipt.request.principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        if !saved.is_some_and(|saved| bool::from(saved.expose().ct_eq(submitted.expose()))) {
            return Err(conflict());
        }
        Ok(())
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
        let (row, _removal) = {
            let mut store = handle.lock().expect("store poisoned");
            let _pass = self
                .lan
                .fence
                .pass(principal)
                .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
            if let Some(replayed) = receipt.check(&*store)? {
                return Ok(replayed);
            }
            let row = get_key_account(&store, id)?;
            require_idle_key(&store, id)?;
            if let Some(replayed) = receipt.admit(&mut store, &progress, &[])? {
                return Ok(replayed);
            }
            (row, self.block_key_starts(id))
        };
        let deleted = self.delete_owned_key_entries(&handle, &row);
        let mut store = handle.lock().expect("store poisoned");
        let mut row = match deleted.and_then(|()| {
            require_idle_key(&store, id)?;
            get_key_account(&store, id)
        }) {
            Ok(row) => row,
            Err(failure) => {
                return Err(self.fail_account_write(&mut store, &receipt, &progress, failure));
            }
        };
        let at = now();
        let mut key = key_metadata(&row)?.clone();
        key.checked_at = timestamp(at);
        key.state = AccountKeyState::Missing;
        key.slot = None;
        key.previous_key_use = None;
        row.account.key = Some(key);
        row.account.payer_ref = None;
        row.touch(at);
        let spending = super::spending::suspend_after_key_change(&mut row.account, false);
        let result = object(AccountResult {
            account: row.account.clone(),
        });
        let mut changes = vec![Change::PutAccount(&row)];
        if let Some(terms) = &spending {
            changes.push(Change::PutAccountSpending {
                account_id: id,
                terms,
                key_slot: None,
                consent: None,
            });
        }
        self.finish_account_write(&mut store, &receipt, &progress, &result, &changes)?;
        self.forget_key_access(id);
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
            AccountClient::ClaudeCode | AccountClient::Codex => self
                .check_key_models(client, key)
                .map_err(|failure| vendor_failure(failure.why)),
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
        store: &Mutex<Store>,
        operation: &OperationRecord,
        interaction: Interaction,
    ) -> Result<JsonObject> {
        let target = operation.request.target.as_ref().ok_or_else(internal)?;
        let plan = operation.progress.plan.as_ref().ok_or_else(internal)?;
        let replacement: KeyReplacement =
            serde_json::from_value(serde_json::Value::Object(plan.clone()))
                .map_err(|_| internal())?;
        let receipt = Receipt {
            request: operation.request.clone(),
        };
        let account = store
            .lock()
            .expect("store poisoned")
            .account(&target.id)
            .map_err(store_error)?;
        let selected = account
            .as_ref()
            .and_then(|row| row.account.key.as_ref()?.slot);
        if let Some(previous) = replacement.previous_slot
            && selected != Some(previous)
            && let Err(failure) = self
                .account_key_slot(&target.id, previous)
                .delete(interaction)
        {
            let locked = matches!(failure, KeyStoreError::Locked);
            if locked && operation.progress.phase.as_deref() != Some(RETIRING_KEY_LOCKED) {
                let mut store = store.lock().expect("store poisoned");
                let mut progress = operation.progress.clone();
                progress.phase = Some(RETIRING_KEY_LOCKED.into());
                if store
                    .update_operation(receipt.request.op_id, &progress, None, now(), &[])
                    .is_ok()
                {
                    self.publish_account_receipt(&store, &receipt);
                }
            }
            self.mark_cleanup_pending(store, operation, false);
            return Err(key_retirement_pending(locked));
        }
        let mut store = store.lock().expect("store poisoned");
        let pending = store
            .operation_row(receipt.request.op_id)
            .map_err(store_error)?;
        if !pending.as_ref().is_some_and(is_key_retirement) {
            return receipt.check(&*store)?.ok_or_else(internal);
        }
        let completion = Completion::Succeeded(replacement.result.clone());
        store
            .update_operation(
                receipt.request.op_id,
                &progress(),
                Some(&completion),
                now(),
                &[],
            )
            .map_err(|_| key_retirement_pending(false))?;
        self.publish_account_receipt(&store, &receipt);
        self.clear_cleanup(&store, operation);
        Ok(replacement.result)
    }

    fn retry_account_cleanup(&self, store: &Mutex<Store>, id: &str) -> Result<()> {
        let pending: Vec<_> = self
            .accounts
            .key_access
            .lock()
            .expect("key access poisoned")
            .cleanup
            .iter()
            .filter(|(_, cleanup)| cleanup.account == id)
            .map(|(id, _)| *id)
            .collect();
        for id in pending {
            let operation = store.lock().expect("store poisoned").operation_row(id);
            if let Some(operation) = operation.map_err(store_error)? {
                self.clean_pending_key(store, &operation, Interaction::Allowed)
                    .map_err(cleanup_error)?;
            }
        }
        Ok(())
    }

    fn retry_key_cleanup(&self, id: Uuid) {
        let Some(service) = self.self_weak.get().cloned() else {
            return;
        };
        let delays = [1, 5, 30, 600].map(Duration::from_secs);
        #[cfg(feature = "test-loopback")]
        let delays = self
            .accounts
            .key_cleanup_delays
            .get()
            .copied()
            .unwrap_or(delays);
        let _ = std::thread::Builder::new()
            .name("account-key-cleanup".into())
            .spawn(move || {
                for delay in delays.into_iter().chain(std::iter::repeat(delays[3])) {
                    std::thread::sleep(delay);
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
                    let pending = store.lock().expect("store poisoned").operation_row(id);
                    match pending {
                        Ok(Some(row)) if row.finished.is_none() => {
                            if service
                                .clean_pending_key(&store, &row, Interaction::NotAllowed)
                                .is_ok()
                            {
                                return;
                            }
                        }
                        Ok(_) => return,
                        Err(_) => continue,
                    }
                }
            });
    }

    pub(crate) fn recover_key_cleanup(
        &self,
        store: &Mutex<Store>,
        operation: &OperationRecord,
    ) -> bool {
        if !is_key_write(operation) {
            return false;
        }
        if self
            .clean_pending_key(store, operation, Interaction::NotAllowed)
            .is_err()
        {
            self.retry_key_cleanup(operation.request.op_id);
        }
        true
    }

    pub(crate) fn account_key_cleanup(
        &self,
        principal: &Principal,
        id: Uuid,
    ) -> Result<JsonObject> {
        secure_channel(principal)?;
        let _mutation = self
            .accounts
            .key_mutation
            .lock()
            .expect("key mutation lock");
        let handle = self.store_handle().ok_or_else(internal)?;
        let operation = {
            let store = handle.lock().expect("store poisoned");
            let _pass = self
                .lan
                .fence
                .pass(principal)
                .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
            store
                .operation_row(id)
                .map_err(store_error)?
                .filter(is_key_write)
                .ok_or_else(|| crate::ipc::not_found("operation", id))?
        };
        self.clean_pending_key(&handle, &operation, Interaction::Allowed)
            .map_err(cleanup_error)?;
        Ok(JsonObject::new())
    }

    fn discard_failed_key_write(&self, store: &Mutex<Store>, receipt: &Receipt) {
        let operation = store
            .lock()
            .expect("store poisoned")
            .operation_row(receipt.request.op_id);
        if let Ok(Some(operation)) = operation {
            self.recover_key_cleanup(store, &operation);
        }
    }

    fn clean_pending_key(
        &self,
        store: &Mutex<Store>,
        operation: &OperationRecord,
        interaction: Interaction,
    ) -> Result<()> {
        if operation.finished.is_some() {
            let store = store.lock().expect("store poisoned");
            self.clear_cleanup(&store, operation);
            return Ok(());
        }
        if is_key_retirement(operation) {
            return self
                .finish_key_retirement(store, operation, interaction)
                .map(|_| ());
        }
        self.recover_pending_key(store, operation, interaction)
    }

    fn recover_pending_key(
        &self,
        store: &Mutex<Store>,
        operation: &OperationRecord,
        interaction: Interaction,
    ) -> Result<()> {
        let adding = operation.request.op == ADD;
        let target = operation.request.target.as_ref().ok_or_else(internal)?;
        let account = store
            .lock()
            .expect("store poisoned")
            .account(&target.id)
            .map_err(store_error)?;
        let selected = account
            .as_ref()
            .and_then(|row| row.account.key.as_ref()?.slot);
        let slot = operation.request.op_id;
        if selected != Some(slot)
            && let Err(failure) = self.account_key_slot(&target.id, slot).delete(interaction)
        {
            self.mark_cleanup_pending(store, operation, adding);
            return Err(store_failure(failure));
        }
        if adding && account.is_none() {
            for client in [AccountClient::ClaudeCode, AccountClient::Codex] {
                let path = self
                    .accounts_dir()
                    .join(client.storage_name())
                    .join(&target.id);
                let _ = std::fs::remove_dir_all(path);
            }
        }
        let receipt = Receipt {
            request: operation.request.clone(),
        };
        let mut store = store.lock().expect("store poisoned");
        let progress = &operation.progress;
        let outcome =
            crate::supervisor::interrupted(progress.phase.as_deref().unwrap_or("admitted"));
        store
            .update_operation(slot, progress, Some(&outcome), now(), &[])
            .map_err(store_error)?;
        self.publish_account_receipt(&store, &receipt);
        self.clear_cleanup(&store, operation);
        Ok(())
    }

    fn mark_cleanup_pending(
        &self,
        store: &Mutex<Store>,
        operation: &OperationRecord,
        adding: bool,
    ) {
        let Some(target) = &operation.request.target else {
            return;
        };
        let mut candidates = [AccountClient::ClaudeCode, AccountClient::Codex]
            .into_iter()
            .filter(|client| {
                adding
                    && self
                        .accounts_dir()
                        .join(client.storage_name())
                        .join(&target.id)
                        .is_dir()
            });
        let vendor = candidates
            .next()
            .filter(|_| candidates.next().is_none())
            .and_then(key_vendor);
        let pending = PendingCleanup {
            account: target.id.clone(),
            adding,
            vendor,
        };
        let id = operation.request.op_id;
        let changed = {
            let mut access = self
                .accounts
                .key_access
                .lock()
                .expect("key access poisoned");
            access.cleanup.get(&id) != Some(&pending) && {
                access.cleanup.insert(id, pending);
                true
            }
        };
        if changed {
            self.trace("account.key_cleanup_pending");
            let store = store.lock().expect("store poisoned");
            if let Ok(Some(row)) = store.account(&target.id) {
                self.publish_account(row, false);
            }
            self.publish_account_receipt(
                &store,
                &Receipt {
                    request: operation.request.clone(),
                },
            );
        }
    }

    fn clear_cleanup(&self, store: &Store, operation: &OperationRecord) {
        let removed = self
            .accounts
            .key_access
            .lock()
            .expect("key access poisoned")
            .cleanup
            .remove(&operation.request.op_id);
        if let Some(pending) = removed
            && let Ok(Some(row)) = store.account(&pending.account)
        {
            self.publish_account(row, false);
        }
    }

    /// Clean up stages whose writes this database can identify. An older backup can
    /// share account IDs with a newer database that has since rotated its key.
    pub(crate) fn clean_account_key_entries(
        &self,
        store: &Mutex<Store>,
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
                let stale = {
                    let store = store.lock().expect("store poisoned");
                    let known = store.operation_row(slot)?.is_some_and(|operation| {
                        operation.finished.is_some()
                            && matches!(operation.request.op.as_str(), ADD | REPLACE)
                            && operation
                                .request
                                .target
                                .is_some_and(|target| target.kind == "account" && target.id == id)
                    });
                    known && store.account(id)?.and_then(|row| row.account.key?.slot) != Some(slot)
                };
                if stale && secrets.delete(&entry, Interaction::NotAllowed).is_err() {
                    self.trace("account.key_cleanup_pending");
                }
            }
        }
        Ok(())
    }
}

fn key_vendor(client: AccountClient) -> Option<KeyVendor> {
    match client {
        AccountClient::ClaudeCode => Some(KeyVendor::Anthropic),
        AccountClient::Codex => Some(KeyVendor::OpenAi),
        _ => None,
    }
}

fn cleanup_error(failure: Error<ErrorCode>) -> Error<ErrorCode> {
    if failure.code != ErrorCode::OpInProgress {
        return failure;
    }
    let cause = match failure
        .details
        .get("reason")
        .and_then(serde_json::Value::as_str)
    {
        Some("store_locked") => KeyStoreError::Locked,
        _ => KeyStoreError::Unavailable,
    };
    store_failure(cause)
}

fn is_key_write(operation: &OperationRecord) -> bool {
    matches!(operation.request.op.as_str(), ADD | REPLACE)
        && operation
            .request
            .target
            .as_ref()
            .is_some_and(|target| target.kind == "account" && Uuid::parse_str(&target.id).is_ok())
}

fn is_key_retirement(operation: &OperationRecord) -> bool {
    operation.finished.is_none()
        && operation.request.op == REPLACE
        && matches!(
            operation.progress.phase.as_deref(),
            Some(RETIRING_KEY | RETIRING_KEY_LOCKED)
        )
}

fn key_retirement_pending(locked: bool) -> Error<ErrorCode> {
    error(
        ErrorCode::OpInProgress,
        "The previous key still needs to be removed",
        true,
        if locked {
            json!({"reason": "store_locked"})
        } else {
            json!({})
        },
    )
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

fn key_in_label(label: &str, secret: &SecretValue) -> bool {
    let label = label.as_bytes();
    let key = secret.expose();
    let prefix = 8.min(key.len());
    label.windows(prefix).any(|part| key.starts_with(part))
        || label
            .get(..8)
            .is_some_and(|start| key.windows(8).any(|part| part == start))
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
        cleanup_pending: false,
        cleanup_op_id: None,
        previous_key_use: None,
        slot: Some(slot),
        replaced_at: None,
        check_requested_at: None,
        check_accepted_at: None,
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
