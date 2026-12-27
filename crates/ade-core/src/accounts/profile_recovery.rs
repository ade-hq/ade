//! Replace an untrusted binding with a separate, future-only registration.

use std::time::{Duration, Instant};

use super::*;
use crate::{
    store::account_plan::{DefaultAccountPlan, ProjectAccountPlan},
    wire::common::{AuthScheme, PrincipalKind},
};

const REVIEW_LIFETIME: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub(super) struct Reviews(Mutex<Option<Review>>);

struct Review {
    id: String,
    started: Instant,
    before: AccountRecord,
    replacement: Home,
    choices: Choices,
}

#[derive(PartialEq, Eq)]
struct Choices {
    projects: Vec<(String, String, ProjectAccountPlan)>,
    roles: Vec<ProfileRoleChoice>,
    template: Option<DefaultAccountPlan>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct ProfileRoleChoice {
    pub id: String,
    pub name: String,
    pub project_id: String,
    pub client: AccountClient,
    pub preference: Option<String>,
    pub imported: Option<String>,
    pub imported_session: Option<String>,
    pub generation_account: Option<String>,
}

fn mentions(plan: &crate::store::account_plan::AccountPlan, id: &str) -> bool {
    plan.allowed
        .iter()
        .any(|entry| entry.account.account_id == id)
        || plan.overflow.iter().any(|entry| entry.account_id == id)
}

impl Choices {
    fn read(store: &Store, row: &AccountRecord) -> std::result::Result<Self, StoreError> {
        let id = row.account.id.as_str();
        let client = row.account.client;
        let mut projects = Vec::new();
        let mut implicit_projects = std::collections::HashSet::new();
        for project in store.projects(false)? {
            let plan = store.project_account_plan_in_snapshot(&project.id)?;
            let preferred = store.preferred_project_account(&project.id, client)?;
            let selected = preferred
                .as_deref()
                .map_or(row.account.is_default, |account| account == id);
            if selected {
                implicit_projects.insert(project.id.clone());
            }
            if selected || mentions(&plan.plan, id) {
                projects.push((project.id, project.name, plan));
            }
        }
        let mut roles = Vec::new();
        for role in store.profile_role_choices(client)? {
            let implicit = role.client == client
                && role.preference.is_none()
                && implicit_projects.contains(&role.project_id);
            if implicit
                || role.preference.as_deref() == Some(id)
                || role.imported.as_deref() == Some(id)
                || role.generation_account.as_deref() == Some(id)
            {
                roles.push(role);
            }
        }
        projects.sort_by(|a, b| a.0.cmp(&b.0));
        let template = store.default_account_plan()?;
        let template = template
            .plan
            .as_ref()
            .is_some_and(|plan| mentions(plan, id))
            .then_some(template);
        Ok(Self {
            projects,
            roles,
            template,
        })
    }
}

fn stale() -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "Review the changed profile again",
        false,
        json!({"state": "profile_review_stale"}),
    )
}

impl Service {
    pub(crate) fn profile_review(&self, account_id: &str) -> Result<JsonObject> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let store = handle.lock().expect("store poisoned");
        let before = get(&store, account_id)?;
        let replacement = self.profile_replacement(&store, &before)?;
        let choices = Choices::read(&store, &before).map_err(store_error)?;
        let id = Uuid::now_v7().to_string();
        let result = object(json!({
            "review_id": id,
            "account_id": account_id,
            "expires_at": timestamp(now() + REVIEW_LIFETIME.as_millis() as i64),
            "was_default": before.account.is_default,
            "projects": choices.projects.iter().map(|(id, name, _)| json!({"id": id, "name": name})).collect::<Vec<_>>(),
            "roles": choices.roles.iter().map(|role| json!({"id": role.id, "name": role.name})).collect::<Vec<_>>(),
        }));
        *self
            .accounts
            .profile_reviews
            .0
            .lock()
            .expect("profile review poisoned") = Some(Review {
            id,
            started: Instant::now(),
            before,
            replacement,
            choices,
        });
        Ok(result)
    }

    pub(crate) fn profile_cancel(&self, review_id: &str) -> Result<JsonObject> {
        let mut current = self
            .accounts
            .profile_reviews
            .0
            .lock()
            .expect("profile review poisoned");
        let cancelled = current.as_ref().is_some_and(|review| {
            review.id == review_id && review.started.elapsed() < REVIEW_LIFETIME
        });
        if cancelled
            || current
                .as_ref()
                .is_some_and(|review| review.started.elapsed() >= REVIEW_LIFETIME)
        {
            current.take();
        }
        Ok(object(json!({"cancelled": cancelled})))
    }

    pub(crate) fn profile_confirm(
        &self,
        receipt: &Receipt,
        review_id: &str,
        accept_new_registration: bool,
    ) -> Result<JsonObject> {
        if receipt.request.principal.kind != PrincipalKind::Owner
            || receipt.request.principal.via != AuthScheme::Peer
        {
            return Err(error(
                ErrorCode::PermissionDenied,
                "Only the local owner can confirm a profile",
                false,
                json!({"reason": "owner_only"}),
            ));
        }
        if !accept_new_registration {
            return Err(invalid(
                "/args/accept_new_registration",
                "confirmation_required",
            ));
        }
        let args = object(json!({"review_id": review_id, "accept_new_registration": true}));
        if receipt.request.op != "account.profile.confirm"
            || crate::store::hash_arguments(&args).map_err(store_error)?
                != receipt.request.args_hash
        {
            return Err(stale());
        }

        let handle = self.store_handle().ok_or_else(internal)?;
        let account_id = {
            let store = handle.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            self.accounts
                .profile_reviews
                .0
                .lock()
                .expect("profile review poisoned")
                .as_ref()
                .filter(|review| review.id == review_id)
                .map(|review| review.before.account.id.clone())
                .ok_or_else(stale)?
        };
        // Sign-in, projection and role spawn also take the account lock before
        // taking the store lock. Never wait on it while holding either registry lock.
        let account_lock = self.account_lock(&account_id);
        let _account = account_lock.lock().expect("account lock poisoned");
        let mut store = handle.lock().expect("store poisoned");
        if let Some(result) = receipt.check(&*store)? {
            return Ok(result);
        }

        let mut slot = self
            .accounts
            .profile_reviews
            .0
            .lock()
            .expect("profile review poisoned");
        if slot.as_ref().is_none_or(|review| review.id != review_id) {
            return Err(stale());
        }
        let review = slot.take().expect("matching review");
        drop(slot);
        if review.started.elapsed() >= REVIEW_LIFETIME {
            return Err(stale());
        }
        let id = &review.before.account.id;
        let mut historical = store.account(id).map_err(store_error)?.ok_or_else(stale)?;
        if historical.profile_retired
            || historical.updated_at != review.before.updated_at
            || historical.account != review.before.account
            || historical.canonical != review.before.canonical
            || historical.file_id != review.before.file_id
            || Choices::read(&store, &historical).map_err(store_error)? != review.choices
        {
            return Err(stale());
        }
        // A starting generation may have admitted the old environment and
        // still be waiting to spawn. Running generations are left alone.
        for terminal in store.account_live_terminals(id).map_err(store_error)? {
            if store
                .terminal(&terminal)
                .map_err(store_error)?
                .is_some_and(|row| row.state == crate::wire::terminals::State::Starting)
            {
                return Err(stale());
            }
        }

        let count = store
            .account_count(AccountClient::Codex)
            .map_err(store_error)?;
        let home = self.profile_replacement(&store, &historical)?;
        if home.canonical != review.replacement.canonical
            || home.file_id != review.replacement.file_id
            || review.started.elapsed() >= REVIEW_LIFETIME
        {
            return Err(stale());
        }
        let at = now();
        let fresh = new_account(
            AccountClient::Codex,
            format!("Codex {}", count + 1),
            AccountKind::Subscription,
            home,
            at,
        );
        let limit_tabs = self
            .pty
            .limit_tabs_for_account(&store, id)
            .map_err(store_error)?;
        historical.profile_retired = true;
        historical.touch(at);
        let result = object(json!({
            "account_id": id,
            "new_account_id": fresh.account.id,
            "label": fresh.account.label,
        }));
        let mut receipt = Receipt {
            request: receipt.request.clone(),
        };
        receipt.request.target = Some(OperationTarget {
            kind: "account".into(),
            id: id.clone(),
        });
        if let Some(replay) = receipt.admit_completed(
            &mut store,
            &progress(),
            &[Change::PutAccount(&historical), Change::PutAccount(&fresh)],
            &Completion::Succeeded(result.clone()),
        )? {
            return Ok(replay);
        }
        self.accounts.model_catalogs.unbind_home(&historical);
        historical.account.home.state = HomeState::Missing;
        self.publish_account_snapshot(historical.account, false);
        self.publish_account_snapshot(fresh.account, true);
        self.pty.refresh_limit_tabs(self, &store, &limit_tabs);
        self.publish_account_receipt(&store, &receipt);
        Ok(result)
    }

    fn profile_replacement(&self, store: &Store, row: &AccountRecord) -> Result<Home> {
        if row.profile_retired || row.account.client != AccountClient::Codex {
            return Err(stale());
        }
        let path = &row.account.home.path;
        let paths = self.platform.paths.as_ref();
        let (canonical, file_id) =
            home_binding::inspect(paths, Path::new(path)).map_err(|_| stale())?;
        if file_id.same_object(&row.file_id)
            || store
                .retired_profile_identity(&file_id)
                .map_err(store_error)?
            || store.accounts().map_err(store_error)?.iter().any(|other| {
                other.account.id != row.account.id
                    && (other.canonical == canonical || other.file_id == file_id)
            })
        {
            return Err(stale());
        }
        let home = self
            .inspect_home_metadata(path, row.account.client, "account.profile.review", false)
            .map_err(|_| stale())?;
        if home.canonical != canonical
            || home.file_id != file_id
            || home_binding::inspect(paths, Path::new(path)).ok().as_ref()
                != Some(&(canonical, file_id))
        {
            return Err(stale());
        }
        Ok(home)
    }
}

#[cfg(test)]
mod tests;
