//! Owner-confirmed, metadata-only import of two explicitly selected files.
mod input;
mod plan;

pub(crate) use input::parse_any;

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde_json::json;

use crate::{
    store::{StoreError, account_import},
    wire::{
        accounts::{
            AccountClient, ImportPreview, ImportPreviewArgs, ImportReceipt, ModelCatalogStatus,
            ResolveArgs,
        },
        common::{Error, ErrorCode},
        events::SubscriptionData,
    },
};

use super::{Service, internal, now, store_error};

type ImportResult<T> = Result<T, ImportError>;

enum ImportError {
    Source {
        file: &'static str,
        field: String,
        reason: &'static str,
    },
    Decision(&'static str),
    Store,
}

impl ImportError {
    fn source(file: &'static str, field: String, reason: &'static str) -> Self {
        Self::Source {
            file,
            field,
            reason,
        }
    }

    fn wire(self) -> Error<ErrorCode> {
        match self {
            Self::Store => internal(),
            Self::Source {
                file,
                field,
                reason,
            } => super::error(
                ErrorCode::InvalidArgument,
                "The import file could not be read",
                false,
                json!({"file": file, "field": field, "reason": reason}),
            ),
            Self::Decision(reason) => super::error(
                ErrorCode::InvalidArgument,
                "The import requires a new or completed preview",
                false,
                json!({"reason": reason}),
            ),
        }
    }
}

impl From<StoreError> for ImportError {
    fn from(_: StoreError) -> Self {
        Self::Store
    }
}

#[derive(Default)]
pub(super) struct Previews(Mutex<VecDeque<Prepared>>);

struct Prepared {
    at: Instant,
    args: ImportPreviewArgs,
    sources: [[u8; 32]; 2],
    destination: [u8; 32],
    ids: plan::Ids,
    /// The confirmation goes by the lists the owner saw the roles checked against.
    models: plan::ModelLists,
    view: ImportPreview,
    paths: Vec<ade_platform::FileId>,
    /// What a confirmation did when it left no receipt in the store.
    unrecorded: Option<ImportReceipt>,
}

// A session can start while the owner reviews quotas. Only the live ranking
// can drift without changing what the owner agreed to write.
fn clear_live_candidates(view: &mut ImportPreview) {
    for pin in &mut view.pins {
        if let Some(plan) = &mut pin.plan {
            plan.candidates.clear();
        }
    }
}

const LIFETIME: Duration = Duration::from_secs(15 * 60);
const MAX_PREVIEWS: usize = 8;

impl Service {
    pub(crate) fn import_preview(&self, args: &ImportPreviewArgs) -> super::Result<ImportPreview> {
        (|| -> ImportResult<_> {
            let inputs = input::read(&args.accounts_path, &args.compact_path);
            let previous = if let Some(id) = &args.previous_preview_id {
                let previews = self.accounts.imports.0.lock().expect("previews poisoned");
                let old = previews
                    .iter()
                    .find(|item| &item.view.preview_id == id && item.at.elapsed() < LIFETIME)
                    .ok_or(ImportError::Decision("preview_expired"))?;
                if old.args.accounts_path != args.accounts_path
                    || old.args.compact_path != args.compact_path
                    || !inputs
                        .as_ref()
                        .is_ok_and(|input| input.digest == old.sources)
                {
                    return Err(ImportError::Decision("source_changed"));
                }
                Some(old.destination)
            } else {
                None
            };
            let inputs = inputs?;
            let ids = plan::Ids::new(&inputs);
            let models = self.import_model_lists(&inputs)?;
            let handle = self.store_handle().ok_or(ImportError::Store)?;
            let store = handle.lock().expect("store poisoned");
            let destination = store.import_destination()?;
            if previous.is_some_and(|old| old != destination) {
                return Err(ImportError::Decision("destination_changed"));
            }
            let plan = plan::build(self, &store, &inputs, &ids, &args.choices, &models)?;
            let mut view = plan.view;
            let displayed = view.clone();
            clear_live_candidates(&mut view);
            let mut previews = self.accounts.imports.0.lock().expect("previews poisoned");
            previews.retain(|item| item.at.elapsed() < LIFETIME);
            if previews.len() >= MAX_PREVIEWS {
                previews.pop_front();
            }
            previews.push_back(Prepared {
                at: Instant::now(),
                args: args.clone(),
                sources: inputs.digest,
                destination,
                ids,
                models,
                view,
                paths: plan.paths,
                unrecorded: None,
            });
            Ok(displayed)
        })()
        .map_err(ImportError::wire)
    }

    /// The lists a role's model is checked against, of registered Codex accounts only. The list of
    /// a Claude Code API account takes its key and Qwen Code's settings can hold one, and the
    /// import reads no key. Reading a list locks the store, so it comes before the import does.
    fn import_model_lists(&self, inputs: &input::Inputs) -> ImportResult<plan::ModelLists> {
        if !input::rows(&inputs.compact, "sessions")
            .iter()
            .any(|row| row["model"].is_string())
        {
            return Ok(HashMap::new());
        }
        let handle = self.store_handle().ok_or(ImportError::Store)?;
        let accounts = handle.lock().expect("store poisoned").accounts()?;
        let mut lists = HashMap::new();
        for row in accounts {
            if row.account.client != AccountClient::Codex {
                continue;
            }
            let args = ResolveArgs {
                client: AccountClient::Codex,
                account_id: Some(row.account.id.clone()),
                role_id: None,
                project_id: None,
            };
            // An account whose list cannot be read stays unchecked.
            let Ok(list) = self.read_model_catalog_passive(&args) else {
                continue;
            };
            if list.models.is_empty() {
                continue;
            }
            let current = list
                .catalog
                .is_some_and(|catalog| catalog.status == ModelCatalogStatus::Ready);
            lists.insert(
                row.account.id,
                plan::ModelList {
                    models: list.models,
                    current,
                },
            );
        }
        Ok(lists)
    }

    pub(crate) fn import_cancel(&self, id: &str) {
        self.accounts
            .imports
            .0
            .lock()
            .expect("previews poisoned")
            .retain(|item| item.view.preview_id != id);
    }

    pub(crate) fn import_confirm(self: &Arc<Self>, id: &str) -> super::Result<ImportReceipt> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let store = handle.lock().expect("store poisoned");
        if let Some(receipt) = store.import_receipt(id).map_err(store_error)? {
            return Ok(receipt);
        }
        let plan = (|| -> ImportResult<_> {
            let mut previews = self.accounts.imports.0.lock().expect("previews poisoned");
            previews.retain(|item| item.at.elapsed() < LIFETIME);
            let preview = previews
                .iter_mut()
                .find(|item| item.view.preview_id == id)
                .ok_or(ImportError::Decision("preview_expired"))?;
            if let Some(receipt) = &preview.unrecorded {
                return Ok(Err(receipt.clone()));
            }
            if !preview.view.ready {
                return Err(ImportError::Decision("choices_required"));
            }
            let inputs = input::read(&preview.args.accounts_path, &preview.args.compact_path)
                .map_err(|_| ImportError::Decision("source_changed"))?;
            if inputs.digest != preview.sources {
                return Err(ImportError::Decision("source_changed"));
            }

            let tx = store.import_transaction()?;
            if store.import_destination()? != preview.destination {
                return Err(ImportError::Decision("destination_changed"));
            }
            let mut plan = plan::build(
                self,
                &store,
                &inputs,
                &preview.ids,
                &preview.args.choices,
                &preview.models,
            )?;
            clear_live_candidates(&mut plan.view);
            if plan.view != preview.view || plan.paths != preview.paths {
                return Err(ImportError::Decision("destination_changed"));
            }
            for role in &plan.roles {
                if !self
                    .history_session_allowed(&store, role.pending.client, &role.pending.session_id)
                    .map_err(|_| ImportError::Decision("destination_changed"))?
                {
                    return Err(ImportError::Decision("destination_changed"));
                }
            }
            let receipt = account_import::apply(
                &tx,
                id,
                &plan.accounts,
                &plan.pins,
                &plan.roles,
                &plan.languages,
                plan.at,
            )?;
            let settings = plan
                .pins
                .iter()
                .map(|pin| store.project_accounts(&pin.project_id))
                .collect::<Result<Vec<_>, _>>()?;
            tx.commit().map_err(StoreError::from)?;
            let recorded =
                !(plan.accounts.is_empty() && plan.pins.is_empty() && plan.roles.is_empty());
            preview.unrecorded = (!recorded).then(|| receipt.clone());
            Ok(Ok((receipt, plan, settings)))
        })()
        .map_err(ImportError::wire)?;
        let (receipt, plan, settings) = match plan {
            Ok(written) => written,
            Err(receipt) => return Ok(receipt),
        };
        let mut gates = Vec::new();
        for (row, added) in plan.accounts {
            if !added {
                gates.push(crate::pty::GateScope::Account(row.account.id.clone()));
            }
            let mut account = row.account;
            account.ceiling = super::gate::ceiling(
                account.limit_ceiling_percent,
                account.limits.as_ref(),
                now(),
            );
            self.publish_account_snapshot(account, added);
        }
        for settings in settings {
            gates.push(crate::pty::GateScope::Project(settings.project_id.clone()));
            self.hub
                .publish(SubscriptionData::AccountProjectUpdated { settings }, None);
        }
        for language in &receipt.languages {
            if plan
                .roles
                .iter()
                .any(|role| role.row.id == language.role_id)
            {
                continue;
            }
            if let Ok(Some(mut role)) = store.role(&language.role_id) {
                self.pty.live_role_view(&store, &mut role);
                self.hub
                    .publish(SubscriptionData::RoleUpdated { role }, None);
            }
        }
        for role in plan.roles {
            let event = if role.new {
                SubscriptionData::RoleAdded { role: role.row }
            } else {
                SubscriptionData::RoleUpdated { role: role.row }
            };
            self.hub.publish(event, None);
        }
        drop(store);
        for scope in gates {
            self.pty.check_gates(self, scope);
        }
        Ok(receipt)
    }
}
