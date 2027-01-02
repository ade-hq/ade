use super::*;

fn admit(
    caller: &Caller,
    principal: &Principal,
    features: Features,
    op: &str,
) -> Result<(), Error<ErrorCode>> {
    if !matches!(caller, Caller::Owner)
        || principal.kind != PrincipalKind::Owner
        || !super::super::granted(principal, op)
    {
        return Err(grants::denied(
            caller.seat().or(principal.set),
            op,
            "owner_only",
        ));
    }
    if !features.local_model_try {
        return Err(unsupported(op));
    }
    Ok(())
}

impl Service {
    pub(super) fn execute_model_try(
        self: &Arc<Self>,
        connection: ConnectionId,
        caller: &Caller,
        principal: &Principal,
        features: Features,
        op: &str,
        request: &Request,
    ) -> Result<Execution, Error<ErrorCode>> {
        admit(caller, principal, features, op)?;
        if self.window_close_pending() {
            return Err(Fault::ShuttingDown.into_error());
        }
        let tries = &self.local_models.tries;
        let reply = match request {
            Request::LocalModelsTryTargets(_) => {
                let models = self.local_models.live_try_models();
                let ready = tokio::runtime::Handle::current().block_on(async {
                    let mut ready = Vec::with_capacity(models.len());
                    for model in models {
                        if model.ready().await {
                            ready.push(model);
                        }
                    }
                    ready
                });
                serde_json::to_value(crate::wire::local_models::TryTargetsResult {
                    targets: tries.targets(connection, ready),
                })
                .expect("try_targets result serializes")
            }
            Request::LocalModelsTryStart(call) => tries.start(self, connection, &call.args)?,
            Request::LocalModelsTryRead(call) => tries.read(connection, &call.args)?,
            Request::LocalModelsTryCancel(call) => tries.cancel(connection, call.args.try_id)?,
            _ => unreachable!("expected a local model Try operation"),
        };
        Ok(Execution::Reply(object(reply)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        pty::Manager,
        wire::{
            common::AuthScheme,
            local_models::{TRY_FEATURE, TRY_OPS},
        },
    };
    use ade_platform::fake::{FakeConfig, platform};
    use std::time::Duration;

    fn test_service() -> (tempfile::TempDir, Service) {
        let scratch = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(scratch.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let root = platform.paths.canonicalize(scratch.path()).unwrap();
        let service = Service::new(
            platform,
            guard,
            root,
            crate::ipc::default_limits(),
            Manager::new(2_097_152, 1000, Duration::from_secs(3)),
        )
        .unwrap();
        (scratch, service)
    }

    fn assert_denied(kind: PrincipalKind, via: AuthScheme, caller: Caller) {
        let (_scratch, service) = test_service();
        let principal = Principal {
            kind,
            via,
            role_id: None,
            project_id: None,
            generation: None,
            device_id: None,
            set: None,
            session: None,
        };
        let requested = Features {
            local_model_try: true,
            ..Features::default()
        };
        let welcome = crate::ipc::welcome_with(&service, &principal, requested);
        assert!(
            !welcome
                .features
                .iter()
                .any(|feature| feature == TRY_FEATURE),
            "{kind:?}/{via:?} must not negotiate {TRY_FEATURE}"
        );
        for op in TRY_OPS {
            let err = admit(&caller, &principal, requested, op).unwrap_err();
            assert_eq!(err.code, ErrorCode::PermissionDenied);
            assert_eq!(err.details["reason"], "owner_only");
            assert!(
                !crate::ipc::grants(&principal, requested)
                    .iter()
                    .any(|grant| grant
                        .ops
                        .iter()
                        .any(|granted| granted == *op || granted == "*"))
            );
        }
    }

    #[test]
    fn ade_789_paired_phone_has_no_try_grant() {
        assert_denied(
            PrincipalKind::Phone,
            AuthScheme::PhoneSession,
            Caller::Owner,
        );
        assert_denied(
            PrincipalKind::Phone,
            AuthScheme::RemoteSession,
            Caller::Owner,
        );
    }

    #[test]
    fn ade_789_pairing_has_no_try_grant() {
        assert_denied(
            PrincipalKind::Pairing,
            AuthScheme::PhonePairing,
            Caller::Owner,
        );
        assert_denied(
            PrincipalKind::Pairing,
            AuthScheme::RemotePairing,
            Caller::Owner,
        );
    }

    #[test]
    fn ade_789_role_has_no_try_grant() {
        assert_denied(
            PrincipalKind::Role,
            AuthScheme::RoleCapability,
            Caller::Role {
                role_id: "role-1".into(),
                terminal_id: "term-1".into(),
                generation: 1,
                seat: crate::wire::control::ControlSet::Worker,
            },
        );
        assert_denied(PrincipalKind::Role, AuthScheme::Peer, Caller::Owner);
    }

    #[test]
    fn ade_789_duty_has_no_try_grant() {
        assert_denied(
            PrincipalKind::Duty,
            AuthScheme::RoleCapability,
            Caller::Role {
                role_id: "duty-1".into(),
                terminal_id: "term-1".into(),
                generation: 1,
                seat: crate::wire::control::ControlSet::Duty,
            },
        );
    }

    #[test]
    fn ade_789_cli_has_no_try_grant() {
        assert_denied(
            PrincipalKind::Cli,
            AuthScheme::CliApproval,
            Caller::Cli {
                project_id: None,
                seat: None,
                session: None,
            },
        );
    }
}
