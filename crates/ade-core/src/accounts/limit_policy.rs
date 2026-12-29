//! Owner and paired-phone access to the subscription threshold setting.

use serde::Deserialize;

use crate::{
    pty::GateScope,
    store::limit_policy::{LimitPolicy, LimitPolicyView},
};

use super::*;

pub(crate) const FEATURE: &str = "account_limit_policy";
pub(crate) const GET: &str = "account.limit_policy.get";
pub(crate) const SET: &str = "account.limit_policy.set";

#[derive(Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct GetArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct SetArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub expected_revision: i64,
    pub(crate) policy: Option<LimitPolicy>,
}

pub(super) fn legacy_switch(pointer: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::InvalidArgument,
        "Change switching in the subscription limit settings.",
        false,
        json!({"pointer": pointer, "reason": "project_threshold_settings"}),
    )
}

impl Service {
    pub(crate) fn limit_policy_get(&self, store: &Store, args: &GetArgs) -> Result<JsonObject> {
        if let Some(project) = &args.project_id {
            validate_project(store, project)?;
        }
        let result = store
            .limit_policy(args.project_id.as_deref())
            .map_err(store_error)?;
        Ok(object(result))
    }

    pub(crate) fn limit_policy_set(
        self: &Arc<Self>,
        shared: &Arc<Mutex<Store>>,
        principal: &Principal,
        args: &SetArgs,
    ) -> Result<JsonObject> {
        let mut store = shared.lock().expect("store poisoned");
        let _pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| Fault::CapabilityRevoked.into_error())?;
        if let Some(project) = &args.project_id {
            validate_project(&store, project)?;
        }
        let result = store
            .set_limit_policy(
                args.project_id.as_deref(),
                args.expected_revision,
                args.policy,
            )
            .map_err(policy_error)?;
        if result.revision == args.expected_revision {
            return Ok(object(result));
        }
        let projects = match &args.project_id {
            Some(project) => vec![project.clone()],
            None => store
                .projects(false)
                .map(|projects| {
                    projects
                        .into_iter()
                        .filter_map(|project| match store.limit_policy(Some(&project.id)) {
                            Ok(view) if view.own.is_none() => Some(project.id),
                            Ok(_) => None,
                            Err(_) => {
                                self.trace("account.limit_policy_project_read_failed");
                                None
                            }
                        })
                        .collect()
                })
                .unwrap_or_else(|_| {
                    self.trace("account.limit_policy_project_list_failed");
                    Vec::new()
                }),
        };
        self.limit_policy_changed(&mut store, args.project_id.as_deref(), &result, &projects);
        drop(store);
        for project in projects {
            self.pty.check_gates(self, GateScope::Project(project));
        }
        Ok(object(result))
    }

    pub(super) fn limit_policy_changed(
        &self,
        store: &mut Store,
        project: Option<&str>,
        view: &LimitPolicyView,
        projects: &[impl AsRef<str>],
    ) {
        if crate::supervisor::duty::look_again_waiting(store, |_, episode| {
            projects
                .iter()
                .any(|project| project.as_ref() == episode.project_id.as_str())
        })
        .is_err()
        {
            self.trace("account.limit_policy_wake_failed");
        }
        self.hub.publish(
            SubscriptionData::AccountLimitPolicyUpdated {
                project_id: project.map(str::to_owned),
                revision: view.revision,
            },
            None,
        );
    }
}

fn policy_error(cause: StoreError) -> Error<ErrorCode> {
    match cause {
        StoreError::AccountPlanConflict { revision } => error(
            ErrorCode::Conflict,
            "The subscription limit setting changed. Reload it before saving.",
            true,
            json!({"reason": "account_limit_policy_changed", "revision": revision}),
        ),
        StoreError::InvalidData(reason) => invalid("/args/policy", reason),
        other => store_error(other),
    }
}
