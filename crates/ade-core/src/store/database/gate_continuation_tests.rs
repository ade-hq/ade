use super::*;
use crate::{
    claude::Generation,
    supervisor::timestamp,
    wire::{
        accounts::{AccountGateStop, LimitGateKind},
        agents::{
            AccountClient, AdapterBinding, AdapterSession, AdapterSessionMode, AdapterState,
            AdapterVerification,
        },
    },
};

#[test]
fn upgrade_preserves_gate_stops_and_interrupted_moves() {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let paths = platform.paths.as_ref();
    let before = populated_profile_store(paths, 46);
    install_limit_policy(&before).unwrap();
    before.pragma_update(None, "user_version", 47).unwrap();
    before
        .execute(
            INSERT_PROFILE_ACCOUNT,
            params!["spare", "/fixture/spare", "11:3", false, None::<i64>],
        )
        .unwrap();
    before.execute_batch(
        "UPDATE roles SET state = 'ended', session = NULL WHERE id = 'r';
         INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
         VALUES ('r-move','p','moved','Interrupted','codex','ended',1,1),
                ('r-drain','p','drained','Drained','codex','ended',1,1);
         UPDATE terminals SET state = 'exited', updated_at = 2 WHERE id = 't';
         INSERT INTO terminals (
             id,project_id,role_id,cwd,cwd_canonical,shell_program,shell_args,env_names,
             cols,rows,state,generation,position,created_at,updated_at)
         SELECT 't-move',project_id,'r-move',cwd,cwd_canonical,shell_program,shell_args,env_names,
             cols,rows,'lost',1,1,1,2 FROM terminals WHERE id = 't'
         UNION ALL
         SELECT 't-drain',project_id,'r-drain',cwd,cwd_canonical,shell_program,shell_args,env_names,
             cols,rows,'lost',1,2,1,2 FROM terminals WHERE id = 't';
         UPDATE generations SET state = 'ended', ended_at = 2, end_reason = 'closed';
         INSERT INTO generations
             (terminal_id,n,state,boot,unit_kind,cwd_canonical,core_instance,started_at,ended_at,end_reason)
         SELECT 't-move',n,state,boot,unit_kind,cwd_canonical,core_instance,started_at,ended_at,'closed'
             FROM generations WHERE terminal_id = 't'
         UNION ALL
         SELECT 't-drain',n,state,boot,unit_kind,cwd_canonical,core_instance,started_at,ended_at,'core_stop'
             FROM generations WHERE terminal_id = 't';
         INSERT INTO recovery_drains (terminal_id,generation,recorded_at,at_limit)
         VALUES ('t-drain',1,2,0);
         INSERT INTO tasks (id,project_id,key,title,kind,state,last_step,created_by,
             created_at,opened_at,updated_at)
         VALUES ('work','p','P-1','Existing work','research','open','dispatched',
             '{\"kind\":\"owner\"}',1,1,1);
         INSERT INTO task_assignments (id,task_id,role_id,purpose,attempt,by_actor,started_at)
         VALUES ('assignment','work','r-move','work',1,'{\"kind\":\"owner\"}',1);
         INSERT INTO assignment_generations (assignment_id,terminal_id,generation,client,vendors,
             started_at,ended_at)
         VALUES ('assignment','t-move',1,'codex','[]',1,2);",
    ).unwrap();

    let gate = AccountGateStop {
        gate: LimitGateKind::ProjectThreshold,
        limit_percent: 99,
        percent: Some(99),
        window: Some("primary".into()),
        resets_at: Some(timestamp(3_600_000)),
    };
    for (terminal, role) in [("t", "r"), ("t-move", "r-move")] {
        let adapter = Generation::new_unbound(
            AdapterBinding {
                role_id: role.into(),
                client: AccountClient::Codex,
                session_mode: AdapterSessionMode::New,
                model: None,
                effort: None,
                session: AdapterSession {
                    client: AccountClient::Codex,
                    id: Some("fixture-session".into()),
                    bound_by: None,
                    verification: AdapterVerification::Verified,
                    resumable: true,
                    bound_at: None,
                },
                state: AdapterState::Ended,
                state_since: timestamp(2),
                idle_confirmed_at: None,
                limit: None,
                last_error: None,
                usage: None,
                notes: Vec::new(),
                gate_stop: Some(gate.clone()),
                profile: None,
            },
            1,
            PathBuf::from(PROFILE_HOME),
        );
        let launch = serde_json::json!({
            "account_id": "original",
            "client": "codex",
            "resolved_by": "role",
            "adapter": adapter,
        });
        before
            .execute(
                "UPDATE generations SET launch = ?2 WHERE terminal_id = ?1 AND n = 1",
                params![terminal, launch.to_string()],
            )
            .unwrap();
    }
    let evidence = serde_json::json!({
        "signal": "project_threshold",
        "detail": "The project reached its subscription usage threshold",
        "gate_stop": gate,
    });
    before.execute(
        "INSERT INTO account_moves (move_id,terminal_id,role_key,generation,client,from_account_id,
             to_account_id,trigger,evidence,vendor_session_id,state,failure,created_at,updated_at,finished_at)
         VALUES ('move','t-move','r-move',1,'codex','original','spare','relaunch',?1,
             'fixture-session','failed',
             '{\"code\":\"interrupted\",\"message\":\"Interrupted\",\"retryable\":true,\"admitted\":true,
               \"details\":{\"phase\":\"starting\"}}',3,4,4)",
        [evidence.to_string()],
    ).unwrap();
    let prior = table_rows(&before);
    drop(before);

    let guard = platform.lifetime.acquire_instance().unwrap();
    let upgraded = Store::open(paths, &guard).unwrap();
    assert_table_rows(&upgraded.connection, 54, &prior);
    let backups = assert_migration_backups(
        &upgraded,
        &[
            (47, 48),
            (48, 49),
            (49, 50),
            (50, 51),
            (51, 52),
            (52, 53),
            (53, 54),
        ],
    );
    assert!(matches!(
        verify_backup(&backups[0], Some(47)).unwrap(),
        Verdict::Valid
    ));
    assert_stored_rows(&backups[0], 47, &prior);
    assert_stored_rows(&backups[1], 48, &prior);
    let v48 = connect(&backups[1], OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let gate_rows: i64 = v48
        .query_row("SELECT count(*) FROM gate_continuations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(gate_rows, 0);
    drop(v48);
    let count: i64 = upgraded
        .connection
        .query_row("SELECT count(*) FROM gate_continuations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
    check_foreign_keys(&upgraded.connection).unwrap();

    let rows = || -> i64 {
        upgraded
            .connection
            .query_row("SELECT count(*) FROM gate_continuations", [], |row| {
                row.get(0)
            })
            .unwrap()
    };
    let key = ("t-move".to_owned(), 1);
    assert_eq!(
        upgraded
            .import_interrupted_gate_moves(5)
            .unwrap()
            .as_slice(),
        std::slice::from_ref(&key)
    );
    assert_eq!(rows(), 0);
    assert_eq!(upgraded.import_interrupted_gate_moves(5).unwrap(), [key]);
    assert_eq!(rows(), 0);
    assert!(upgraded.claim_gate_retry("t-move", 1).unwrap());
    assert!(upgraded.gate_continuation_claimed("t-move", 1).unwrap());
    assert!(!upgraded.claim_gate_retry("t-move", 1).unwrap());
    assert!(
        upgraded
            .import_interrupted_gate_moves(6)
            .unwrap()
            .is_empty()
    );
    assert!(upgraded.pending_gate_continuations().unwrap().is_empty());
    assert!(!upgraded.gate_continuation_claimed("t-move", 1).unwrap());
    assert_table_rows(&upgraded.connection, 54, &prior);
}
