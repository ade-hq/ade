//! The notice of a window that is opened again names the press after a reset where nobody else
//! starts the agent, by the same record as the agent's tab (docs/contracts/core-ipc.md 4.10).
use super::*;

/// The unsent line keeps this agent running until adehq itself has stopped.
const HAS_A_LINE: &str = "has-a-line";
const STOPPED: &str = "stopped";
const RETURN_OFF: &str = "return-off";

async fn recovery(owner: &mut Client, project: &str, worker: &Worker) -> Value {
    let roles = owner.req("role.list", json!({"project_id": project})).await;
    let roles = ok(&roles)["roles"].as_array().unwrap();
    let role = roles.iter().find(|role| role["id"] == worker.id).unwrap();
    role["recovery"].clone()
}

/// Event: three agents stand at the limit of their account when the person closes the window.
/// One has an unsent line. adehq brings it and the stopped agent with return enabled back after
/// the reset. The stopped agent with return switched off waits for its person.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_notice_asks_for_a_press_only_where_adehq_does_not_start_the_agent_itself() {
    for (language, waits, press) in [
        (
            "en",
            "waiting for the account limit to reset",
            ". After the reset, press Start",
        ),
        (
            "ru",
            "ждёт сброса лимита",
            ". После сброса нажмите «Запустить»",
        ),
    ] {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        core.service().pty.test_queue_turn_gates();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        // Only the window close may stop either agent before the reset.
        let accounts = [(&pair.first, None), (&pair.second, None)];
        plan(&core, &pair.project, &accounts, &[], false);
        let mut by_adehq = works(&core, &mut owner, &pair.project, &pair.first, HAS_A_LINE).await;
        let mut stopped = works(&core, &mut owner, &pair.project, &pair.first, STOPPED).await;
        let mut by_person = works(&core, &mut owner, &pair.project, &pair.first, RETURN_OFF).await;
        for (worker, on_reset) in [
            (&mut by_adehq, true),
            (&mut stopped, true),
            (&mut by_person, false),
        ] {
            reaches_its_limit(&core, worker, &pair.first).await;
            let policy = json!({"role_id": worker.id, "on_reboot": false, "on_reset": on_reset,
                "on_crash": false, "authority": "ade", "expect_revision": 0});
            ok(&owner.req("role.recovery.set", policy).await);
        }
        let terminal = by_adehq.terminal["id"].as_str().unwrap();
        core.service().pty.test_type(terminal, b"and then");
        let closed = close(&mut owner).await;
        let left = ok(&closed)["failures"].as_array().unwrap();
        assert_eq!(left.len(), 1, "{closed}");
        assert_eq!(left[0]["role_id"], by_adehq.id, "{closed}");
        assert_eq!(left[0]["reason"], "draft_possible", "{closed}");
        let stopped_roles = ok(&closed)["stopped"].as_array().unwrap();
        assert_eq!(stopped_roles.len(), 2, "{closed}");
        for worker in [&stopped, &by_person] {
            assert!(
                stopped_roles
                    .iter()
                    .any(|item| item["role_id"] == worker.id)
            );
        }

        let state = core.service().platform.paths.dirs().state.clone();
        let chosen = json!({"language": language}).to_string();
        fs::write(state.join("ui-settings.json"), chosen).unwrap();
        core.restart_with(|service| service.notifications.test_capture(service));
        let mut owner = core.owner().await;
        let service = core.service();
        let text = wait("the notice of the opened window", || {
            let shown = service.notifications.test_shown();
            shown.into_iter().find(|text| text.contains(waits))
        })
        .await;
        println!("ADE1108 the notice in {language}: {text}");
        let line = |key: &str| {
            let line = text.lines().find(|line| line.starts_with(key));
            line.unwrap_or_else(|| panic!("no line of {key}: {text}"))
        };
        for (worker, key, adehq_starts) in [
            (&by_adehq, HAS_A_LINE, true),
            (&stopped, STOPPED, true),
            (&by_person, RETURN_OFF, false),
        ] {
            let tab = recovery(&mut owner, &pair.project, worker).await;
            assert_eq!(tab["state"] == "waiting", adehq_starts, "{key}: {tab}");
            let line = line(key);
            assert!(line.contains(waits), "{line}");
            assert_eq!(
                line.ends_with(press),
                !adehq_starts,
                "the notice and the tab differ on who starts the agent: {line}"
            );
            if adehq_starts {
                assert!(!line.contains(press.trim_start_matches(". ")), "{line}");
            }
        }
        assert_no_launch(&core);
    }
}

/// The answers of `adehqReturns` in ui/src/core/comes-back.ts for an agent that does not run.
#[test]
fn a_recovery_that_waits_for_a_person_or_for_somebody_else_leaves_the_press_to_them() {
    use crate::wire::agents::RoleRecovery;
    let starts = |state: &str, authority: &str, waiting: Option<&str>| {
        let recovery: RoleRecovery = serde_json::from_value(json!({
            "on_reboot": true, "on_reset": true, "on_crash": true, "pm_role_id": null,
            "authority": authority, "revision": 1, "duty_role_id": null, "state": state,
            "cause": "reset", "attempts": 0, "waiting": waiting, "next_check_at": null,
            "deadline_at": null, "last": null,
        }))
        .unwrap();
        recovery.adehq_starts()
    };
    for waiting in [None, Some("limit"), Some("account_held")] {
        assert!(starts("waiting", "ade", waiting), "{waiting:?}");
        assert!(!starts("waiting", "duty", waiting), "{waiting:?}");
    }
    for state in ["starting", "verifying"] {
        assert!(starts(state, "ade", None), "{state}");
        assert!(!starts(state, "outside", None), "{state}");
    }
    assert!(!starts("idle", "ade", None));
    for waiting in [
        "project_paused",
        "invalid_pick_policy",
        "session_open",
        "sign_in",
        "try_failed",
    ] {
        assert!(
            !starts("waiting", "ade", Some(waiting)),
            "the notice promises a start that waits for a person: {waiting}"
        );
    }
}
