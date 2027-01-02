use std::sync::Mutex;

use serde_json::{Value, json};

use crate::{
    ipc::{Caller, error, internal, not_found},
    store::{
        Millis, Store, StoreError,
        refused_starts::{HeldTask, Intent, Refusal, Target, new_id},
    },
    supervisor::{Service, now},
    wire::{
        JsonObject,
        accounts::parse_limit_timestamp,
        agents::{AdapterCwd, RefusedAction, RefusedAsker, RefusedReason, RelaunchArgs, StartArgs},
        common::{Error, ErrorCode, Principal},
    },
};

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

pub(super) struct Attempt {
    target: Target,
    asker: RefusedAsker,
    action: RefusedAction,
    intent: Option<(String, Intent, Option<String>, Option<HeldTask>)>,
    began: Millis,
}

impl Attempt {
    pub(super) fn start(
        store: &Store,
        principal: &Principal,
        caller: &Caller,
        args: &StartArgs,
    ) -> Option<Self> {
        let action = if super::grants::asks_lead_promotion(principal, args) {
            RefusedAction::Lead
        } else {
            RefusedAction::Start
        };
        let mut attempt = Self::capture(store, caller, &args.project_id, &args.role.key, action)?;
        if attempt.target.role.is_none() {
            let task = args.task.as_ref().and_then(|args| {
                HeldTask::capture(
                    store,
                    &attempt.target.project,
                    args,
                    &crate::tasks::caller_holder(caller)?,
                )
                .ok()
                .flatten()
            });
            // The refused account supplies the normalized client if it was selected by the plan.
            attempt.intent = Some((
                args.role
                    .title
                    .clone()
                    .unwrap_or_else(|| args.role.key.clone()),
                Intent {
                    client: args
                        .client
                        .unwrap_or(crate::wire::accounts::AccountClient::ClaudeCode),
                    cwd: args.cwd.clone().unwrap_or(AdapterCwd::Project),
                    model: args.model.clone(),
                    effort: args.effort.clone(),
                    size: args.size,
                    control: args.control.clone(),
                    sandbox: args.sandbox,
                    managed: args.managed,
                },
                args.prompt.clone(),
                task,
            ));
        }
        Some(attempt)
    }

    pub(super) fn relaunch(store: &Store, caller: &Caller, args: &RelaunchArgs) -> Option<Self> {
        let role = store.role(&args.role_id).ok().flatten()?;
        Self::capture(
            store,
            caller,
            &role.project_id,
            &role.key,
            RefusedAction::Relaunch,
        )
    }

    fn capture(
        store: &Store,
        caller: &Caller,
        project: &str,
        key: &str,
        action: RefusedAction,
    ) -> Option<Self> {
        let Caller::Role { role_id, .. } = caller else {
            return None;
        };
        let role = store
            .role(role_id)
            .ok()
            .flatten()
            .filter(|role| role.project_id == project)?;
        Some(Self {
            target: store.refused_target(project, key).ok()?,
            asker: RefusedAsker {
                role_id: role.id,
                title: role.title,
            },
            action,
            intent: None,
            began: now(),
        })
    }

    pub(super) fn finish(
        self,
        service: &Service,
        store: &Mutex<Store>,
        result: &Result<JsonObject>,
    ) {
        let Err(failure) = result else { return };
        if self.save(service, store, failure).is_err() {
            service.trace("agent.refused_start_store_failed");
        }
    }

    fn save(
        self,
        service: &Service,
        store: &Mutex<Store>,
        failure: &Error<ErrorCode>,
    ) -> std::result::Result<(), StoreError> {
        let reason = match failure.details.get("reason").and_then(Value::as_str) {
            Some("vendor_limit_reached") => RefusedReason::VendorLimitReached,
            Some("vendor_limit_unknown") => RefusedReason::VendorLimitUnknown,
            _ => return Ok(()),
        };
        let Some(account) = failure.details.get("account_id").and_then(Value::as_str) else {
            return Ok(());
        };
        let resets = failure
            .details
            .get("resets_at")
            .and_then(Value::as_str)
            .and_then(parse_limit_timestamp);
        let store = store.lock().expect("store poisoned");
        if let Some(role) = self.target.role.as_deref()
            && store
                .person_stop(role)?
                .is_some_and(|(_, stopped_at)| stopped_at >= self.began)
        {
            return Ok(());
        }
        let (mut title, mut intent, mut prompt, mut task) = (None, None, None, None);
        if let Some((name, mut spec, first_prompt, held)) = self.intent {
            let Some(row) = store.account(account)? else {
                return Ok(());
            };
            spec.client = row.account.client;
            title = Some(name);
            intent = Some(spec);
            prompt = first_prompt;
            task = held;
        }
        let anchor = self
            .target
            .role
            .clone()
            .unwrap_or_else(|| self.asker.role_id.clone());
        let former_anchor = store.refusal_anchor(&self.target.project, &self.target.key)?;
        if store.record_refusal(Refusal {
            id: new_id(),
            target: self.target,
            anchor: anchor.clone(),
            asker: self.asker,
            action: self.action,
            reason,
            account: account.into(),
            account_label: String::new(),
            reset_anchor: resets,
            resets,
            at: self.began,
            reading: None,
            relieved: None,
            dismissed: None,
            notified: None,
            title,
            intent,
            prompt,
            task,
        })? {
            if let Some(former) = former_anchor.filter(|former| former != &anchor) {
                service.pty.publish_refusal(service, &store, &former);
            }
            service.pty.publish_refusal(service, &store, &anchor);
            notify(service, &store, &anchor)?;
        }
        Ok(())
    }
}

pub(super) fn get(store: &Store, id: &str) -> Result<JsonObject> {
    let missing = || not_found("refused_start", id);
    let refusal = store
        .refused_start(id)
        .map_err(|_| internal())?
        .ok_or_else(missing)?;
    let start = refusal
        .start(store)
        .map_err(|_| internal())?
        .ok_or_else(missing)?;
    Ok(crate::ipc::object(json!({"start":start})))
}

pub(super) fn dismiss(service: &Service, store: &Store, id: &str) -> Result<JsonObject> {
    if let Some(row) = store.refused_start(id).map_err(|_| internal())?
        && store.dismiss_refusal(id, now()).map_err(|_| internal())?
    {
        service.pty.publish_refusal(service, store, &row.anchor);
    }
    Ok(JsonObject::new())
}

pub(super) fn prepared(store: &Store, args: &StartArgs) -> Result<StartArgs> {
    let Some(id) = &args.refusal_id else {
        return Ok(args.clone());
    };
    let missing = || not_found("refused_start", id);
    let row = store
        .refused_start(id)
        .map_err(|_| internal())?
        .ok_or_else(missing)?;
    let start = row
        .start(store)
        .map_err(|_| internal())?
        .ok_or_else(missing)?;
    let saved: StartArgs = serde_json::from_value(start).map_err(|_| internal())?;
    let mut submitted = args.clone();
    // These values belong to this ordinary, freshly confirmed launch.
    submitted.confirm_full_limit = None;
    submitted.confirm_unknown_limit = None;
    submitted.expect_account_id = None;
    let mut expected = saved.clone();
    if submitted.task.is_none() {
        expected.task = None;
    } else if expected.task.is_none() {
        let originally_requested = row.task.as_ref().map(|task| &task.args);
        if originally_requested == submitted.task.as_ref() {
            submitted.task = None;
        }
    }
    if expected != submitted {
        return Err(error(
            ErrorCode::Conflict,
            "The refused start changed",
            true,
            json!({"reason":"refused_start_changed"}),
        ));
    }
    let mut start = saved;
    start
        .confirm_full_limit
        .clone_from(&args.confirm_full_limit);
    start
        .confirm_unknown_limit
        .clone_from(&args.confirm_unknown_limit);
    start.expect_account_id.clone_from(&args.expect_account_id);
    Ok(start)
}

pub(crate) fn check_admission(store: &Store, id: &str, task: Option<&str>) -> Result<()> {
    let row = store
        .refused_start(id)
        .map_err(|_| internal())?
        .filter(|row| row.dismissed.is_none())
        .ok_or_else(|| not_found("refused_start", id))?;
    if !row
        .prospective_start_is_current(store)
        .map_err(|_| internal())?
    {
        return Err(not_found("refused_start", id));
    }
    let held = row.launch_task(store).map_err(|_| internal())?;
    if task != held.map(|task| task.task_id.as_str()) {
        return Err(error(
            ErrorCode::Conflict,
            "The task is no longer held",
            true,
            json!({"reason": "refused_start_task_changed"}),
        ));
    }
    Ok(())
}

fn notify(service: &Service, store: &Store, anchor: &str) -> std::result::Result<(), StoreError> {
    if !service.notifications.status().channels.desktop {
        return Ok(());
    }
    let at = now();
    let automatic = store
        .role(anchor)?
        .and_then(|role| role.terminal_id)
        .and_then(|id| store.terminal(&id).ok().flatten())
        .and_then(|row| service.pty.load_view(service, store, row).ok())
        .is_some_and(|tab| tab.limit_goes_on == Some(true));
    for row in store.refusals(Some(anchor))? {
        if row.notified.is_none()
            && row
                .view(store, at, automatic && row.target.role.is_some())?
                .is_some_and(|line| line.needs_person)
            && store.claim_refusal_notice(&row.id, at)?
        {
            service.notifications.refused_start(service);
        }
    }
    Ok(())
}

pub(crate) fn strip_result(result: &mut JsonObject) {
    fn strip_entry(value: &mut Value) {
        if let Some(value) = value.as_object_mut() {
            value.remove("refused_starts");
            if value
                .get("waits")
                .and_then(|wait| wait.get("reason"))
                .and_then(Value::as_str)
                == Some("start_refused")
            {
                value.remove("waits");
            }
        }
    }
    for key in ["role", "terminal"] {
        if let Some(value) = result.get_mut(key) {
            strip_entry(value);
        }
    }
    for key in ["roles", "terminals"] {
        if let Some(values) = result.get_mut(key).and_then(Value::as_array_mut) {
            values.iter_mut().for_each(strip_entry);
        }
    }
    if let Some(snapshot) = result.get_mut("snapshot").and_then(Value::as_object_mut) {
        strip_result(snapshot);
    }
    if let Some(nested) = result
        .get_mut("operation")
        .and_then(|operation| operation.get_mut("result"))
        .and_then(Value::as_object_mut)
    {
        strip_result(nested);
    }
}

pub(crate) fn refresh(service: &Service) {
    let Some(handle) = service.store_handle() else {
        return;
    };
    let store = handle.lock().expect("store poisoned");
    let refresh = || -> std::result::Result<(), StoreError> {
        let mut anchors = std::collections::BTreeSet::new();
        let at = now();
        for row in store.refusals(None)? {
            if row.dismissed.is_some() {
                if row.relieved(&store, at)? {
                    store.mark_refusal_relief(&row, at)?;
                }
                continue;
            }
            if row.relieved.is_none()
                && row.relieved(&store, at)?
                && store.mark_refusal_relief(&row, at)?
            {
                service.pty.publish_refusal(service, &store, &row.anchor);
            }
            if row.notified.is_none() {
                anchors.insert(row.anchor);
            }
        }
        for anchor in anchors {
            notify(service, &store, &anchor)?;
        }
        Ok(())
    };
    if refresh().is_err() {
        service.trace("agent.refused_start_refresh_failed");
    }
}

#[cfg(test)]
pub(crate) fn fixture_prospective_limit(
    service: &Service,
    store: &Mutex<Store>,
    asker: &Value,
    args: Value,
    reset: Millis,
) {
    use crate::wire::{
        common::{AuthScheme, PrincipalKind},
        control::ControlSet,
    };
    let args: StartArgs = serde_json::from_value(args).unwrap();
    let role = asker["agent"]["role_id"].as_str().unwrap().to_owned();
    let generation = asker["generation"].as_u64().unwrap();
    let principal = Principal {
        kind: PrincipalKind::Role,
        via: AuthScheme::RoleCapability,
        role_id: Some(role.clone()),
        project_id: Some(args.project_id.clone()),
        generation: Some(generation),
        device_id: None,
        set: Some(ControlSet::Pm),
        session: None,
    };
    let caller = Caller::Role {
        role_id: role,
        terminal_id: asker["id"].as_str().unwrap().to_owned(),
        generation,
        seat: ControlSet::Pm,
    };
    let attempt = Attempt::start(&store.lock().unwrap(), &principal, &caller, &args).unwrap();
    let failure = error(
        ErrorCode::NoAccount,
        "Account limit reached",
        false,
        json!({
            "reason":"vendor_limit_reached", "account_id":args.account_id,
            "resets_at": crate::supervisor::timestamp(reset),
        }),
    );
    attempt.finish(service, store, &Err(failure));
}
