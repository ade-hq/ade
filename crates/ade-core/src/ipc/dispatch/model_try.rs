use super::*;

fn admit(principal: &Principal, features: Features, op: &str) -> Result<(), Error<ErrorCode>> {
    if principal.kind != PrincipalKind::Owner || !super::super::granted(principal, op) {
        return Err(grants::denied(principal.set, op, "owner_only"));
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
        principal: &Principal,
        features: Features,
        op: &str,
        request: &Request,
    ) -> Result<Execution, Error<ErrorCode>> {
        admit(principal, features, op)?;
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
                json!({"targets": tries.targets(connection, ready)})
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
    use crate::wire::{common::AuthScheme, local_models::TRY_OPS};

    fn assert_denied(kind: PrincipalKind, via: AuthScheme) {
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
        let features = Features {
            local_model_try: true,
            ..Features::default()
        };
        for op in TRY_OPS {
            assert_eq!(
                admit(&principal, features, op).unwrap_err().code,
                ErrorCode::PermissionDenied
            );
            assert!(
                !crate::ipc::grants(&principal, features)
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
        assert_denied(PrincipalKind::Phone, AuthScheme::PhoneSession);
        assert_denied(PrincipalKind::Phone, AuthScheme::RemoteSession);
    }

    #[test]
    fn ade_789_pairing_has_no_try_grant() {
        assert_denied(PrincipalKind::Pairing, AuthScheme::PhonePairing);
        assert_denied(PrincipalKind::Pairing, AuthScheme::RemotePairing);
    }

    #[test]
    fn ade_789_role_has_no_try_grant() {
        assert_denied(PrincipalKind::Role, AuthScheme::RoleCapability);
    }

    #[test]
    fn ade_789_duty_has_no_try_grant() {
        assert_denied(PrincipalKind::Duty, AuthScheme::RoleCapability);
    }

    #[test]
    fn ade_789_cli_has_no_try_grant() {
        assert_denied(PrincipalKind::Cli, AuthScheme::CliApproval);
    }
}
