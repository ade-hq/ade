use super::*;
use crate::{
    store::{OperationScope, OperationTarget},
    wire::{
        common::{AuthScheme, Principal, PrincipalKind},
        terminals::Survivors,
    },
};

struct Ledger {
    row: Option<OperationRecord>,
}

impl ReceiptStore for Ledger {
    fn lookup(&self, _id: Uuid) -> Result<OperationLookup, StoreError> {
        Ok(self.row.clone().map_or(OperationLookup::Missing, |row| {
            OperationLookup::Found(Box::new(row))
        }))
    }

    fn admit(
        &mut self,
        request: &OperationRequest,
        progress: &OperationProgress,
        _changes: &[Change<'_>],
    ) -> Result<Admission, StoreError> {
        if let Some(row) = &self.row {
            return Ok(
                if request.op == row.request.op && request.args_hash == row.request.args_hash {
                    Admission::Replay(Box::new(row.clone()))
                } else {
                    Admission::Conflict
                },
            );
        }
        self.row = Some(OperationRecord {
            request: request.clone(),
            progress: progress.clone(),
            created_at: now(),
            updated_at: now(),
            finished: None,
        });
        Ok(Admission::Admitted)
    }
}

#[test]
fn admission_then_running_replay_success_and_conflict_do_not_resolve_the_deleted_target() {
    let mut receipt = Receipt {
        request: OperationRequest {
            op_id: Uuid::now_v7(),
            op: "worktree.remove".into(),
            args_hash: [9; 32],
            target: Some(OperationTarget {
                kind: "worktree".into(),
                id: Uuid::now_v7().to_string(),
            }),
            scope: OperationScope::default(),
            principal: Principal {
                kind: PrincipalKind::Owner,
                via: AuthScheme::Peer,
                role_id: None,
                project_id: None,
                generation: None,
                device_id: None,
                set: None,
                session: None,
            },
            core_instance: Uuid::now_v7().to_string(),
        },
    };
    let progress = OperationProgress {
        phase: None,
        plan: None,
        trees: vec![],
        unit_kind: None,
        survivors: Survivors::None,
    };
    let mut ledger = Ledger { row: None };
    assert_eq!(receipt.check(&ledger).unwrap(), None);
    assert_eq!(receipt.admit_to(&mut ledger, &progress, &[]).unwrap(), None);
    let running = receipt.admit_to(&mut ledger, &progress, &[]).unwrap_err();
    assert_eq!(running.code, ErrorCode::OpInProgress);
    assert!(!running.admitted);

    let result =
        crate::ipc::object(json!({"worktree_id": receipt.request.target.as_ref().unwrap().id}));
    ledger.row.as_mut().unwrap().finished = Some((now(), Completion::Succeeded(result.clone())));
    assert_eq!(receipt.check(&ledger).unwrap(), Some(result.clone()));
    assert_eq!(
        receipt.admit_to(&mut ledger, &progress, &[]).unwrap(),
        Some(result)
    );
    receipt.request.args_hash = [7; 32];
    assert_eq!(
        receipt.check(&ledger).unwrap_err().code,
        ErrorCode::OpIdConflict
    );
}

#[test]
fn account_key_add_receipt_hashes_only_public_arguments() {
    assert_key_receipt_hash("account.key_add", json!({"client": "claude_code"}));
}

#[test]
fn account_key_replace_receipt_hashes_only_public_arguments() {
    assert_key_receipt_hash("account.key_replace", json!({"account_id": Uuid::now_v7()}));
}

fn assert_key_receipt_hash(op: &str, public: serde_json::Value) {
    let principal = Principal {
        kind: PrincipalKind::Owner,
        via: AuthScheme::Peer,
        role_id: None,
        project_id: None,
        generation: None,
        device_id: None,
        set: None,
        session: None,
    };
    let public = crate::ipc::object(public);
    let mut submitted = public.clone();
    submitted.insert(
        "key".into(),
        json!(format!("stand-in-{}", Uuid::now_v7().simple())),
    );
    let receipt = request(
        &principal,
        Uuid::now_v7().to_string(),
        op,
        &Uuid::now_v7().to_string(),
        &submitted,
    )
    .unwrap();

    assert!(
        receipt.request.args_hash == store::hash_arguments(&public).unwrap(),
        "the receipt digest must exclude the submitted key"
    );
}
