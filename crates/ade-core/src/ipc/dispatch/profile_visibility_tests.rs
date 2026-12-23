use std::time::Duration;

use ade_platform::fake::{FakeConfig, platform};
use serde_json::json;
use uuid::Uuid;

use crate::{
    ipc::{self, Features},
    pty::Manager,
    supervisor::Service,
    wire::{
        DecodeError,
        accounts::PROFILE_RECOVERY_OPS,
        common::{AuthScheme, Principal, PrincipalKind},
    },
};

#[test]
fn paired_and_remote_sessions_can_explain_a_profile_change_but_cannot_recover_it() {
    let scratch = tempfile::tempdir().unwrap();
    let (platform, _) = platform(FakeConfig::new(scratch.path())).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let root = platform.paths.canonicalize(scratch.path()).unwrap();
    let service = Service::new(
        platform,
        guard,
        root,
        ipc::default_limits(),
        Manager::new(2_097_152, 1000, Duration::from_secs(3)),
    )
    .unwrap();
    let requested = Features {
        accounts: true,
        account_model_catalog: true,
        account_profile_status: true,
        account_profile_recovery: true,
        ..Features::default()
    };
    for via in [AuthScheme::PhoneSession, AuthScheme::RemoteSession] {
        let phone = Principal {
            kind: PrincipalKind::Phone,
            via,
            device_id: Some(Uuid::now_v7().to_string()),
            ..ipc::owner_principal(AuthScheme::Peer)
        };
        let welcome = ipc::welcome_with(&service, &phone, requested);
        assert_eq!(
            welcome.features,
            [
                "accounts",
                "account_model_catalog",
                "account_profile_status"
            ]
        );
        let negotiated = Features::requested(&welcome.features);
        assert!(!negotiated.account_profile_recovery);
        let granted = |op: &str| {
            welcome
                .grants
                .iter()
                .any(|grant| grant.ops.iter().any(|name| name == op || name == "*"))
        };
        assert!(granted("account.model_options"));
        let id = Uuid::now_v7();
        for &operation in PROFILE_RECOVERY_OPS {
            assert!(!granted(operation));
            let mut frame = json!({"t":"req","id":1,"op":operation,"args":{"review_id":id}});
            match operation {
                "account.profile.review" => frame["args"] = json!({"account_id":id}),
                "account.profile.confirm" => {
                    frame["op_id"] = json!(Uuid::now_v7());
                    frame["args"]["accept_new_registration"] = json!(true);
                }
                "account.profile.cancel" => {}
                other => panic!("Untested recovery operation {other}"),
            }
            let call = service.decode_call(frame, negotiated, false).unwrap();
            assert!(
                matches!(call.decoded, Err(DecodeError::UnknownOp { id: 1, op }) if op == operation)
            );
        }
    }
}
