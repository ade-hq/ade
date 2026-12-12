use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};

use super::{
    approvals::{Request, Terms},
    consent::require_project,
};
use crate::{
    ipc::{Fault, internal, not_found},
    supervisor::{Service, now, timestamp},
    wire::{
        common::{Error, ErrorCode, Principal},
        control::{
            ControlApprovalReason, ControlApprovalSubject, ControlReplaces, ControlSession,
            ControlSessionSet, ControlSet, ControlTerms, SessionEndArgs, SessionListResult,
            SessionOpenArgs, SessionOpenResult, SessionResult, SessionUpdated,
        },
        events::SubscriptionData,
    },
};

pub(crate) const DEFAULT_SESSION_MS: i64 = 604_800_000;
type Result<T> = std::result::Result<T, Error<ErrorCode>>;

pub(crate) fn open(
    service: &Arc<Service>,
    principal: &Principal,
    request: &Request,
    args: &SessionOpenArgs,
) -> Result<SessionOpenResult> {
    let store = service.store_handle().ok_or_else(internal)?;
    let store = store.lock().expect("store poisoned");
    require_project(&store, &args.project_id)?;
    let _pass = service
        .lan
        .fence
        .pass(principal)
        .map_err(|_| Fault::CapabilityRevoked.into_error())?;
    let at = now();
    let expires = at.saturating_add(service.cli_session_ms);
    let old = store.control_session(&args.name).map_err(|_| internal())?;
    let replaces = old
        .as_ref()
        .map(|old| {
            Ok::<_, Error<ErrorCode>>(ControlReplaces {
                created_at: old.created_at.clone(),
                open_tasks: if old.project_id == args.project_id {
                    store
                        .open_session_tasks(&args.project_id, &args.name)
                        .map_err(|_| internal())?
                } else {
                    0
                },
            })
        })
        .transpose()?;
    let checked = service.approvals.check(
        service,
        &store,
        request,
        Terms {
            project: args.project_id.clone(),
            subject: ControlApprovalSubject {
                terms: ControlTerms {
                    session_name: Some(args.name.clone()),
                    set: Some(match args.set {
                        ControlSessionSet::Pm => ControlSet::Pm,
                        ControlSessionSet::Lead => ControlSet::Lead,
                        ControlSessionSet::Duty => ControlSet::Duty,
                    }),
                    ..Default::default()
                },
                session_expires_at: Some(timestamp(expires)),
                replaces,
                ..Default::default()
            },
            reasons: {
                let mut reasons = request.cli_write();
                reasons.push(ControlApprovalReason::CliSession);
                reasons
            },
        },
    )?;
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| internal())?;
    let proof = STANDARD.encode(bytes);
    let digest = Sha256::digest(proof.as_bytes()).into();
    store
        .put_control_session(args, &digest, at, expires)
        .map_err(|_| internal())?;
    service.approvals.consume(service, &checked);
    let session = ControlSession {
        name: args.name.clone(),
        project_id: args.project_id.clone(),
        set: args.set,
        created_at: timestamp(at),
        expires_at: timestamp(expires),
    };
    if let Some(old) = old {
        publish(service, old, true);
    }
    publish(service, session.clone(), false);
    Ok(SessionOpenResult { session, proof })
}

pub(crate) fn list(service: &Service) -> Result<SessionListResult> {
    let store = service.store_handle().ok_or_else(internal)?;
    let store = store.lock().expect("store poisoned");
    let sessions = store.control_sessions(now()).map_err(|_| internal())?;
    Ok(SessionListResult { sessions })
}

pub(crate) fn end(
    service: &Service,
    principal: &Principal,
    args: &SessionEndArgs,
) -> Result<SessionResult> {
    let store = service.store_handle().ok_or_else(internal)?;
    let store = store.lock().expect("store poisoned");
    let _pass = service
        .lan
        .fence
        .pass(principal)
        .map_err(|_| Fault::CapabilityRevoked.into_error())?;
    let session = store
        .control_session(&args.name)
        .map_err(|_| internal())?
        .ok_or_else(|| not_found("session", &args.name))?;
    store
        .end_control_session(&args.name)
        .map_err(|_| internal())?;
    publish(service, session.clone(), true);
    Ok(SessionResult { session })
}

fn publish(service: &Service, session: ControlSession, ended: bool) {
    let project = session.project_id.clone();
    service.hub.publish(
        SubscriptionData::ControlSessionUpdated(SessionUpdated { session, ended }),
        Some(project),
    );
}
