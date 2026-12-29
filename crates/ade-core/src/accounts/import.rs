//! Owner-confirmed, metadata-only import of two explicitly selected files.
mod input;
mod plan;
mod reread;
mod rules;

pub(crate) use input::parse_any;

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde_json::json;

use crate::{
    pick::{self, PublishError, Revision, StagedPolicy},
    store::{Store, StoreError, account_import},
    wire::{
        accounts::{
            AccountClient, ImportPreview, ImportPreviewArgs, ImportReceipt, ImportedRulesState,
            ModelCatalogStatus, ResolveArgs,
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
    /// The policy file with the rules taken could not be made; nothing was saved.
    Rules,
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
            Self::Rules => super::error(
                ErrorCode::OsError,
                "Could not write the pick policy file",
                true,
                json!({"reason": "rules_not_written"}),
            ),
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
    /// The pick policy the rules were compared with.
    policy: Option<Revision>,
    view: ImportPreview,
    paths: Vec<ade_platform::FileId>,
    /// The rules of a committed confirmation, kept for another try at the policy file.
    rules: Option<rules::Taken>,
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

// A new role takes the setting at the commit (import.md). The preview showed the value it read.
fn take_setting(shown: &mut ImportPreview, now: &ImportPreview) {
    for (shown, now) in shown.roles.iter_mut().zip(&now.roles) {
        if shown.disposition == "new" && now.disposition == "new" {
            shown.permission = now.permission;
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
                Some((old.destination, old.policy.clone()))
            } else {
                None
            };
            let inputs = inputs?;
            let ids = plan::Ids::new(&inputs);
            let models = self.import_model_lists(&inputs)?;
            let handle = self.store_handle().ok_or(ImportError::Store)?;
            let store = handle.lock().expect("store poisoned");
            let destination = store.import_destination()?;
            let policy = rules::Current::read(self, &store);
            if previous.is_some_and(|old| old != (destination, policy.revision.clone())) {
                return Err(ImportError::Decision("destination_changed"));
            }
            let choices = &args.choices;
            let plan = plan::build(self, &store, &inputs, &ids, choices, &models, &policy)?;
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
                policy: policy.revision,
                view,
                paths: plan.paths,
                rules: None,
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
            return Ok(self.import_rules(&store, id, receipt, None));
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
            let policy = rules::Current::read(self, &store);
            let mut plan = plan::build(
                self,
                &store,
                &inputs,
                &preview.ids,
                &preview.args.choices,
                &preview.models,
                &policy,
            )?;
            clear_live_candidates(&mut plan.view);
            take_setting(&mut preview.view, &plan.view);
            if plan.view != preview.view
                || plan.paths != preview.paths
                || plan.rules.is_some() && policy.revision != preview.policy
            {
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
            let writes = account_import::Writes {
                accounts: &plan.accounts,
                pins: &plan.pins,
                roles: &plan.roles,
                languages: &plan.languages,
                seats: &plan.seats,
                project_rereads: &plan.project_rereads,
                rules: plan.rules.as_ref().map_or(0, |rules| rules.count),
                at: plan.at,
            };
            let receipt = account_import::apply(&tx, id, &writes)?;
            // A language alone leaves no receipt.
            let recorded = !writes.is_empty();
            let settings = plan
                .pins
                .iter()
                .map(|pin| store.project_accounts(&pin.project_id))
                .collect::<Result<Vec<_>, _>>()?;
            // The policy names the accounts written above, so the store commits first. The new
            // file is written before that: a full disk then stops the whole import.
            let staged = plan
                .rules
                .as_ref()
                .map(|rules| {
                    // An account or project the policy names went away meanwhile.
                    rules
                        .policy
                        .resolve(&store)
                        .map_err(|_| ImportError::Decision("destination_changed"))?;
                    pick::stage(self.platform.paths.as_ref(), &rules.policy)
                        .map_err(|_| ImportError::Rules)
                })
                .transpose()?;
            tx.commit().map_err(StoreError::from)?;
            preview.unrecorded = (!recorded).then(|| receipt.clone());
            preview.rules = plan.rules.take();
            Ok(Ok((receipt, plan, settings, staged)))
        })()
        .map_err(ImportError::wire)?;
        let (receipt, plan, settings, staged) = match plan {
            Ok(written) => written,
            Err(receipt) => return Ok(receipt),
        };
        let receipt = self.import_rules(&store, id, receipt, staged);
        let mut gates = Vec::new();
        for (row, added) in plan.accounts {
            let follows_limit = added && crate::supervisor::duty::limit_successor_eligible(&row);
            if !added {
                gates.push(crate::pty::GateScope::Account(row.account.id.clone()));
            }
            let mut account = row.account;
            account.ceiling = super::gate::ceiling(
                account.limit_ceiling_percent,
                account.limits.as_ref(),
                now(),
            );
            let account = self.publish_account_snapshot(account, added);
            if follows_limit {
                self.pty.follow_limit_account(self, &store, &account.id);
            }
        }
        for settings in settings {
            gates.push(crate::pty::GateScope::Project(settings.project_id.clone()));
            self.hub
                .publish(SubscriptionData::AccountProjectUpdated { settings }, None);
        }
        let languages = receipt.languages.iter().map(|language| &language.role_id);
        let rereads = plan.seats.iter().map(|write| &write.role_id);
        let mut updated: Vec<_> = languages.chain(rereads).collect();
        updated.sort_unstable();
        updated.dedup();
        for id in updated {
            if plan.roles.iter().any(|role| role.row.id == *id) {
                continue;
            }
            if let Ok(Some(mut role)) = store.role(id) {
                self.pty.live_role_view(&store, &mut role);
                self.hub
                    .publish(SubscriptionData::RoleUpdated { role }, None);
            }
        }
        for planned in plan.roles {
            if let Ok(Some(mut role)) = store.role(&planned.row.id) {
                self.pty.live_role_view(&store, &mut role);
                let event = if planned.new {
                    SubscriptionData::RoleAdded { role }
                } else {
                    SubscriptionData::RoleUpdated { role }
                };
                self.hub.publish(event, None);
            }
        }
        drop(store);
        for scope in gates {
            self.pty.check_gates(self, scope);
        }
        Ok(receipt)
    }

    /// The second write of a confirmation, after the store has its part: put the rules the owner
    /// took in force. When it fails, the receipt says so and the same confirmation tries again.
    fn import_rules(
        &self,
        store: &Store,
        id: &str,
        mut receipt: ImportReceipt,
        staged: Option<StagedPolicy>,
    ) -> ImportReceipt {
        let Some(result) = &mut receipt.rules else {
            return receipt;
        };
        if result.state == ImportedRulesState::Saved {
            return receipt;
        }
        let previews = self.accounts.imports.0.lock().expect("previews poisoned");
        let Some(rules) = previews
            .iter()
            .find(|item| item.view.preview_id == id && item.at.elapsed() < LIFETIME)
            .and_then(|item| item.rules.as_ref())
        else {
            result.state = ImportedRulesState::Expired;
            return receipt;
        };
        let paths = self.platform.paths.as_ref();
        // The file may be in place already when only the note about it was lost.
        let in_force = rules::Current::read(self, store).in_force(rules.policy.revision());
        let paused = self.paused_projects();
        let published = if in_force {
            Ok(())
        } else {
            staged
                .map_or_else(|| pick::stage(paths, &rules.policy), Ok)
                .and_then(|staged| staged.publish(paths, store, &rules.expected))
        };
        self.publish_pauses(store, &paused);
        result.state = match published {
            Ok(()) => ImportedRulesState::Saved,
            Err(PublishError::Io) => ImportedRulesState::NotSaved,
            Err(PublishError::Changed(_)) => ImportedRulesState::Changed,
        };
        if result.state == ImportedRulesState::Saved {
            let _ = store.update_import_receipt(id, &receipt);
        }
        receipt
    }
}
