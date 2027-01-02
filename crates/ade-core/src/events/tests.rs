use serde_json::{Value, json};

use super::*;
use crate::{ipc::default_limits, wire::session::SubscribeResult};

const EPOCH: &str = "01a254bc-f780-7000-8000-5eed00000000";

fn updated() -> SubscriptionData {
    let examples: Value = serde_json::from_str(include_str!(
        "../../../../contracts/core-ipc/events.valid.json"
    ))
    .unwrap();
    let event = examples["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| &case["message"])
        .find(|event| event["name"] == "core.updated")
        .expect("core.updated example");
    serde_json::from_value(event.clone()).unwrap()
}

fn next(hub: &Hub, connection: ConnectionId) -> Value {
    let frame = hub.next(connection).expect("a frame is queued");
    serde_json::from_str(frame.text().expect("text frame")).unwrap()
}

fn subscribe(hub: &Hub, connection: ConnectionId, cursor: Option<Cursor>) -> SubscribeResult {
    hub.subscribe(
        connection,
        1,
        SubscribeArgs {
            topics: vec![Topic::Core],
            cursor,
            project_id: None,
            snapshot: None,
        },
        None,
    )
    .unwrap();
    serde_json::from_value(next(hub, connection)["result"].clone()).unwrap()
}

fn stopped_limit_tab() -> Terminal {
    let examples: Value = serde_json::from_str(include_str!(
        "../../../../contracts/core-ipc/events.valid.json"
    ))
    .unwrap();
    let mut tab = examples["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "terminal.updated")
        .unwrap()["message"]["data"]["terminal"]
        .clone();
    tab["state"] = json!("exited");
    tab["process"] = Value::Null;
    tab["limit_goes_on"] = json!(false);
    tab["agent"] = json!({
        "role_id": EPOCH, "client": "claude_code", "session_mode": "new", "model": null,
        "effort": null, "session": {
            "client": "claude_code", "id": null, "bound_by": null,
            "verification": "pending", "resumable": false
        },
        "state": "ended", "state_since": "2026-12-08T08:25:00.000Z",
        "idle_confirmed_at": null, "limit": null, "last_error": null, "usage": null, "notes": [],
        "gate_stop": { "gate": "vendor_limit", "limit_percent": 100, "percent": 100,
                       "window": null, "resets_at": null }
    });
    serde_json::from_value(tab).unwrap()
}

fn window_with_stopped_limit(hub: &Hub, tab: Terminal) -> ConnectionId {
    let (connection, _) = hub.attach_with_features(true, true);
    hub.enable_late_waits(
        connection,
        LateWaits {
            limit_goes_on: true,
            ..LateWaits::default()
        },
    );
    hub.subscribe(
        connection,
        1,
        SubscribeArgs {
            topics: vec![Topic::Terminals],
            cursor: None,
            project_id: tab.project_id.clone(),
            snapshot: Some(true),
        },
        Some(SubscriptionSnapshot {
            core: None,
            machine_load: None,
            projects: None,
            worktrees: None,
            terminals: Some(vec![tab]),
            operations: None,
            accounts: None,
        }),
    )
    .unwrap();
    assert!(next(hub, connection)["result"]["snapshot"]["terminals"].is_array());
    connection
}

/// The contract's example of a tab that adehq stopped at the start bound of its account.
const START_BOUND_STOP: &str =
    "terminal.updated: adehq stopped the agent at the start bound of its account";

/// ADE-1143: an event of a stop at the start bound reaches every page with a kind it knows. Only a
/// page that asked for the kind is sent it. The others get the threshold with the same figures, or
/// no stop kind where they do not know the threshold either. The event is the contract's own
/// example, and the page that asked for both kinds gets it as it is committed.
#[test]
fn an_event_of_a_start_bound_stop_reaches_each_page_with_a_kind_it_knows() {
    let examples: Value = serde_json::from_str(include_str!(
        "../../../../contracts/core-ipc/events.valid.json"
    ))
    .unwrap();
    let example = examples["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == START_BOUND_STOP)
        .expect("the contract's example of a stop at the start bound")["message"]
        .clone();
    let stop = example["data"]["terminal"]["agent"]["gate_stop"].clone();
    assert_eq!(stop["gate"], "start_bound", "{example}");
    let tab: Terminal = serde_json::from_value(example["data"]["terminal"].clone()).unwrap();
    let hub = Hub::new(EPOCH.into(), default_limits());
    let asked = [(true, true), (true, false), (false, true), (false, false)];
    let pages = asked.map(|(limit_policy, start_bound)| {
        let (page, _) = hub.attach_with_features(true, true);
        if limit_policy {
            hub.enable_account_limit_policy(page);
        }
        if start_bound {
            hub.enable_start_bound(page);
        }
        let terminals = SubscribeArgs {
            topics: vec![Topic::Terminals],
            cursor: None,
            project_id: tab.project_id.clone(),
            snapshot: None,
        };
        hub.subscribe(page, 1, terminals, None).unwrap();
        let sub = next(&hub, page)["result"]["sub"].clone();
        assert!(sub.is_number(), "{sub}");
        (page, sub)
    });
    hub.publish(SubscriptionData::TerminalUpdated { terminal: tab }, None);
    let frames = pages.clone().map(|(page, _)| next(&hub, page));
    let mut committed = example.clone();
    committed["sub"] = pages[0].1.clone();
    committed["ev"] = json!(hub.head());
    assert_eq!(frames[0], committed, "the page that asked for both kinds");
    let sent = frames.map(|frame| frame["data"]["terminal"]["agent"]["gate_stop"].clone());
    let mut threshold = stop.clone();
    threshold["gate"] = json!("project_threshold");
    assert_eq!(sent, [stop.clone(), threshold, stop, Value::Null]);
}

/// ADE-1143: the first answer of a subscription brings the tabs as they stand. A stop at the start
/// bound in it reaches each page with a kind it knows, as the event after it does.
#[test]
fn a_first_snapshot_with_a_start_bound_stop_reaches_each_page_with_a_kind_it_knows() {
    let examples: Value = serde_json::from_str(include_str!(
        "../../../../contracts/core-ipc/events.valid.json"
    ))
    .unwrap();
    let example = examples["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == START_BOUND_STOP)
        .expect("the contract's example of a stop at the start bound")["message"]
        .clone();
    let stop = example["data"]["terminal"]["agent"]["gate_stop"].clone();
    assert_eq!(stop["gate"], "start_bound", "{example}");
    let tab: Terminal = serde_json::from_value(example["data"]["terminal"].clone()).unwrap();
    let hub = Hub::new(EPOCH.into(), default_limits());
    let asked = [(true, true), (true, false), (false, true), (false, false)];
    let sent = asked.map(|(limit_policy, start_bound)| {
        let (page, _) = hub.attach_with_features(true, true);
        if limit_policy {
            hub.enable_account_limit_policy(page);
        }
        if start_bound {
            hub.enable_start_bound(page);
        }
        let terminals = SubscribeArgs {
            topics: vec![Topic::Terminals],
            cursor: None,
            project_id: tab.project_id.clone(),
            snapshot: Some(true),
        };
        let snapshot = SubscriptionSnapshot {
            core: None,
            machine_load: None,
            projects: None,
            worktrees: None,
            terminals: Some(vec![tab.clone()]),
            operations: None,
            accounts: None,
        };
        hub.subscribe(page, 1, terminals, Some(snapshot)).unwrap();
        let answer = next(&hub, page);
        let tabs = answer["result"]["snapshot"]["terminals"]
            .as_array()
            .expect("the tabs of the first answer")
            .clone();
        assert_eq!(tabs.len(), 1, "{answer}");
        tabs[0].clone()
    });
    assert_eq!(
        sent[0], example["data"]["terminal"],
        "the page that asked for both kinds"
    );
    let sent = sent.map(|tab| tab["agent"]["gate_stop"].clone());
    let mut threshold = stop.clone();
    threshold["gate"] = json!("project_threshold");
    assert_eq!(sent, [stop.clone(), threshold, stop, Value::Null]);
}

#[test]
fn a_stopped_limit_snapshot_is_the_first_answer_after_a_restart() {
    let tab = stopped_limit_tab();
    let hub = Hub::new(EPOCH.into(), default_limits());
    let window = window_with_stopped_limit(&hub, tab.clone());
    for _ in 0..2 {
        assert!(!hub.publish_if_limit_changed(tab.clone()));
    }
    assert!(hub.next(window).is_none());
    assert_eq!(hub.published_stopped_limits(), 0);

    let mut changed = tab;
    changed.limit_goes_on = Some(true);
    assert!(hub.publish_if_limit_changed(changed));
    assert_eq!(
        next(&hub, window)["data"]["terminal"]["limit_goes_on"],
        true
    );
    assert_eq!(hub.published_stopped_limits(), 1);
}

#[test]
fn a_late_stopped_limit_snapshot_does_not_take_the_answer_from_the_first_window() {
    let mut tab = stopped_limit_tab();
    let hub = Hub::new(EPOCH.into(), default_limits());
    hub.publish(
        SubscriptionData::TerminalUpdated {
            terminal: tab.clone(),
        },
        None,
    );
    let earlier = window_with_stopped_limit(&hub, tab.clone());
    tab.limit_goes_on = Some(true);
    let later = window_with_stopped_limit(&hub, tab.clone());

    assert!(hub.publish_if_limit_changed(tab.clone()));
    assert_eq!(
        next(&hub, earlier)["data"]["terminal"]["limit_goes_on"],
        true
    );
    assert!(hub.next(later).is_none());
    assert!(!hub.publish_if_limit_changed(tab));
}

#[test]
fn published_stopped_limits_are_forgotten_on_restart_replacement_and_removal() {
    let mut tab = stopped_limit_tab();
    let hub = Hub::new(EPOCH.into(), default_limits());
    for _ in 0..1_440 {
        // One separate stop per minute of a day, with several ways a tab can leave that stop.
        tab.id = uuid::Uuid::now_v7().to_string();
        tab.generation = 1;
        tab.state = crate::wire::terminals::State::Exited;
        hub.publish(
            SubscriptionData::TerminalUpdated {
                terminal: tab.clone(),
            },
            None,
        );
        assert_eq!(hub.published_stopped_limits(), 1);
        tab.generation = 2;
        tab.state = crate::wire::terminals::State::Running;
        hub.publish(
            SubscriptionData::TerminalUpdated {
                terminal: tab.clone(),
            },
            None,
        );
        assert_eq!(hub.published_stopped_limits(), 0);

        tab.state = crate::wire::terminals::State::Exited;
        assert!(hub.publish_if_limit_changed(tab.clone()));
        tab.state = crate::wire::terminals::State::Closed;
        hub.publish(
            SubscriptionData::TerminalUpdated {
                terminal: tab.clone(),
            },
            None,
        );
        assert_eq!(hub.published_stopped_limits(), 0);

        tab.state = crate::wire::terminals::State::Exited;
        assert!(hub.publish_if_limit_changed(tab.clone()));
        hub.publish(
            SubscriptionData::TerminalRemoved {
                terminal_id: tab.id.clone(),
            },
            None,
        );
        assert_eq!(hub.published_stopped_limits(), 0);
    }
}

#[test]
fn lag_notice_replaces_first_dropped_event_before_queued_response() {
    let hub = Hub::new(
        EPOCH.into(),
        Limits {
            max_sub_pending: 2,
            ..default_limits()
        },
    );
    let (connection, _) = hub.attach();
    let subscribed = subscribe(&hub, connection, None);
    hub.publish(updated(), None);
    assert_eq!(next(&hub, connection)["ev"], 1);

    hub.publish(updated(), None); // pending 2
    hub.respond(connection, 2, |ev| Success::new(2, ev, json!({})));
    hub.publish(updated(), None); // pending 3
    hub.publish(updated(), None); // dropping 2, 3 and 4

    let lag = next(&hub, connection);
    assert_eq!(lag["name"], "events.lagged");
    assert_eq!(lag["sub"], subscribed.sub);
    assert_eq!(lag["data"]["cursor"], json!({"epoch": EPOCH, "ev": 1}));
    assert!(lag.get("ev").is_none());
    let response = next(&hub, connection);
    assert_eq!(response["id"], 2);
    assert_eq!(response["ev"], 2);
    assert!(!hub.unsubscribe(connection, subscribed.sub));
    assert!(hub.next(connection).is_none());
}

#[test]
fn resume_cursor_stays_at_the_requested_position_and_replays_before_live_events() {
    let hub = Hub::new(EPOCH.into(), default_limits());
    let (connection, _) = hub.attach();
    hub.publish(updated(), None);
    hub.publish(updated(), None);
    let cursor = Cursor {
        epoch: EPOCH.into(),
        ev: 1,
    };
    let resumed = subscribe(&hub, connection, Some(cursor.clone()));
    assert_eq!(resumed.cursor, cursor);
    hub.publish(updated(), None);
    assert_eq!(next(&hub, connection)["ev"], 2);
    assert_eq!(next(&hub, connection)["ev"], 3);
}

#[test]
fn eviction_by_count_and_age_sets_the_oldest_replayable_cursor() {
    let hub = Hub::new(
        EPOCH.into(),
        Limits {
            journal_events: 2,
            journal_ms: 500,
            ..default_limits()
        },
    );
    let (connection, _) = hub.attach();
    for _ in 0..3 {
        hub.publish(updated(), None);
    }
    let expired = |epoch: &str, ev| {
        assert!(matches!(
            hub.subscribe(
                connection,
                1,
                SubscribeArgs {
                    topics: vec![Topic::Core],
                    cursor: Some(Cursor {
                        epoch: epoch.into(),
                        ev
                    }),
                    project_id: None,
                    snapshot: None,
                },
                None
            ),
            Err(Fault::CursorExpired)
        ));
    };
    expired(EPOCH, 0);
    expired("01a254bc-f780-7000-8000-5eed00000001", 3);
    expired(EPOCH, 4);
    assert_eq!(
        subscribe(
            &hub,
            connection,
            Some(Cursor {
                epoch: EPOCH.into(),
                ev: 1
            })
        )
        .cursor
        .ev,
        1
    );
    hub.lock().journal.front_mut().unwrap().at -= Duration::from_secs(1);
    expired(EPOCH, 1);
}

#[test]
fn inflight_ids_are_held_until_the_writer_completes_the_response() {
    let hub = Hub::new(
        EPOCH.into(),
        Limits {
            max_inflight: 1,
            ..default_limits()
        },
    );
    let (connection, _) = hub.attach();
    assert!(matches!(
        hub.begin_request(connection, 1),
        RequestSlot::Tracked
    ));
    assert!(matches!(
        hub.begin_request(connection, 1),
        RequestSlot::Duplicate
    ));
    assert!(matches!(
        hub.begin_request(connection, 2),
        RequestSlot::Full
    ));
    hub.respond(connection, 1, |ev| Success::new(1, ev, json!({})));
    let response = hub.next(connection).unwrap();
    hub.finish_write(connection, &response);
    assert!(matches!(
        hub.begin_request(connection, 2),
        RequestSlot::Duplicate
    ));
    assert!(matches!(
        hub.begin_request(connection, 1),
        RequestSlot::Full
    ));
}

#[test]
fn outbound_byte_limit_closes_the_connection() {
    let hub = Hub::new(
        EPOCH.into(),
        Limits {
            max_outbound_bytes: 128,
            ..default_limits()
        },
    );
    let (connection, _) = hub.attach();
    hub.respond(connection, 2, |ev| {
        Success::new(2, ev, json!({"large": "x".repeat(120)}))
    });
    assert!(matches!(
        hub.next(connection),
        Some(Output::Close(Fault::SlowConsumer))
    ));
    assert!(hub.next(connection).is_none());
}

#[test]
fn outbound_byte_limit_counts_current_write_and_releases_completed_bytes() {
    let hub = Hub::new(
        EPOCH.into(),
        Limits {
            max_outbound_bytes: 128,
            ..default_limits()
        },
    );
    let (connection, _) = hub.attach();
    let send = |id| {
        hub.respond(connection, id, |ev| {
            Success::new(id, ev, json!({"data": "x".repeat(40)}))
        });
    };
    send(1);
    let first = hub.next(connection).unwrap();
    assert!(matches!(first, Output::Response { id: 1, .. }));
    hub.finish_write(connection, &first);
    send(2);
    let second = hub.next(connection).unwrap();
    assert!(matches!(second, Output::Response { id: 2, .. }));
    send(3);
    assert!(matches!(
        hub.next(connection),
        Some(Output::Close(Fault::SlowConsumer))
    ));
}

#[test]
fn committed_subscription_examples_use_the_journal_encoder() {
    let examples: Value = serde_json::from_str(include_str!(
        "../../../../contracts/core-ipc/events.valid.json"
    ))
    .unwrap();
    let hub = Hub::new(EPOCH.into(), default_limits());
    let (connection, _) = hub.attach_with_features(false, true);
    hub.enable_account_limit_policy(connection);
    // The creation events reach only a connection that negotiated `create_project`.
    hub.enable_create_project(connection);
    hub.enable_worktree_cleanup(connection);
    hub.enable_project_branches(connection);
    hub.subscribe(
        connection,
        1,
        SubscribeArgs {
            topics: vec![
                Topic::Core,
                Topic::Machine,
                Topic::Projects,
                Topic::Worktrees,
                Topic::Terminals,
                Topic::Operations,
                Topic::Usage,
                Topic::Accounts,
            ],
            cursor: None,
            project_id: None,
            snapshot: None,
        },
        None,
    )
    .unwrap();
    let sub = next(&hub, connection)["result"]["sub"].clone();
    let mut count = 0;
    for case in examples["cases"].as_array().unwrap() {
        let mut wire = case["message"].clone();
        if wire.get("sub").is_none() || wire.get("ev").is_none() {
            continue;
        }
        // Only a connection that negotiated `agents` is sent this event; the next
        // test covers it.
        if wire["name"] == "terminal.dialogue_updated" {
            continue;
        }
        // Nor is this connection sent the agent of a tab, which this one example carries:
        // `an_event_of_a_start_bound_stop_reaches_each_page_with_a_kind_it_knows` sends it to
        // four pages and finds it as committed on the one that asked for both kinds.
        if case["name"] == START_BOUND_STOP {
            continue;
        }
        let event: SubscriptionData = serde_json::from_value(wire.clone()).unwrap();
        hub.publish(event, None);
        wire.as_object_mut()
            .unwrap()
            .retain(|name, _| matches!(name.as_str(), "t" | "sub" | "ev" | "name" | "data"));
        if case["name"] == "subscription event with an extension field" {
            assert!(
                wire["data"]["project"]
                    .as_object_mut()
                    .unwrap()
                    .remove("color")
                    .is_some()
            );
        }
        wire["sub"] = sub.clone();
        wire["ev"] = json!(hub.head());
        assert_eq!(next(&hub, connection), wire, "{}", case["name"]);
        count += 1;
    }
    assert!(count >= 12);
}

#[test]
fn branch_catalogue_events_require_the_negotiated_feature() {
    let hub = Hub::new(EPOCH.into(), default_limits());
    let (plain, _) = hub.attach();
    let (branches, _) = hub.attach();
    hub.enable_project_branches(branches);
    for connection in [plain, branches] {
        hub.subscribe(
            connection,
            1,
            SubscribeArgs {
                topics: vec![Topic::Projects],
                cursor: None,
                project_id: None,
                snapshot: None,
            },
            None,
        )
        .unwrap();
        next(&hub, connection);
    }

    let project_id = "01a254bc-f780-7001-8001-5eed00000001".to_owned();
    hub.publish(
        SubscriptionData::ProjectBranchesUpdated {
            project_id: project_id.clone(),
            revision: 7,
        },
        None,
    );
    let event = next(&hub, branches);
    assert_eq!(event["name"], "project.branches.updated");
    assert_eq!(event["data"]["revision"], 7);
    assert!(hub.next(plain).is_none());

    hub.publish(SubscriptionData::ProjectRemoved { project_id }, None);
    for connection in [plain, branches] {
        assert_eq!(next(&hub, connection)["name"], "project.removed");
    }
}

#[test]
fn dialogue_example_reaches_only_connections_that_negotiated_agents() {
    let examples: Value = serde_json::from_str(include_str!(
        "../../../../contracts/core-ipc/events.valid.json"
    ))
    .unwrap();
    let example = examples["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| &case["message"])
        .find(|message| message["name"] == "terminal.dialogue_updated")
        .expect("terminal.dialogue_updated example");
    let event: SubscriptionData = serde_json::from_value(example.clone()).unwrap();
    let hub = Hub::new(EPOCH.into(), default_limits());
    let subscribe_to_terminals = |connection| {
        hub.subscribe(
            connection,
            1,
            SubscribeArgs {
                topics: vec![Topic::Terminals],
                cursor: None,
                project_id: None,
                snapshot: None,
            },
            None,
        )
        .unwrap();
        next(&hub, connection)["result"]["sub"].clone()
    };
    let (plain, _) = hub.attach();
    subscribe_to_terminals(plain);
    let (agents, _) = hub.attach_with_features(true, false);
    let sub = subscribe_to_terminals(agents);
    hub.publish(event, None);
    assert!(hub.next(plain).is_none());
    let mut wire = example.clone();
    wire["sub"] = sub;
    wire["ev"] = json!(hub.head());
    assert_eq!(next(&hub, agents), wire);
}

#[test]
fn settled_internal_unlock_is_hidden_from_live_and_replay_clients() {
    use ade_platform::fake::{FakeConfig, platform};
    use uuid::Uuid;

    use crate::{
        ipc::WORKTREE_UNLOCK_OP,
        store::{
            Admission, Completion, OperationLookup, OperationProgress, OperationRequest, Store,
        },
        supervisor::{now, timestamp},
        wire::{
            common::{AuthScheme, Operation, OperationOutcome, Principal, PrincipalKind},
            terminals::Survivors,
        },
    };

    let root = tempfile::tempdir().unwrap();
    let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
    let request = OperationRequest {
        op_id: Uuid::now_v7(),
        op: WORKTREE_UNLOCK_OP.into(),
        args_hash: crate::store::hash_arguments(&Default::default()).unwrap(),
        target: None,
        scope: Default::default(),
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
        core_instance: EPOCH.into(),
    };
    let progress = OperationProgress {
        phase: None,
        plan: None,
        trees: Vec::new(),
        unit_kind: None,
        survivors: Survivors::None,
    };
    assert_eq!(
        store.admit(&request, &progress, now(), &[]).unwrap(),
        Admission::Admitted
    );

    let hub = Hub::new(EPOCH.into(), default_limits());
    let (live, _) = hub.attach();
    let args = SubscribeArgs {
        topics: vec![Topic::Core, Topic::Operations],
        cursor: None,
        project_id: None,
        snapshot: None,
    };
    hub.subscribe(live, 1, args.clone(), None).unwrap();
    let result: SubscribeResult =
        serde_json::from_value(next(&hub, live)["result"].clone()).unwrap();

    let completion = Completion::Succeeded(Default::default());
    store
        .update_operation(request.op_id, &progress, Some(&completion), now(), &[])
        .unwrap();
    let OperationLookup::Found(row) = store.operation(request.op_id, now()).unwrap() else {
        panic!("expected the committed unlock receipt");
    };
    let Some((_, Completion::Succeeded(result_data))) = row.finished else {
        panic!("expected the unlock to settle successfully");
    };
    // Exercise the journal's own filter with the committed result as input.
    hub.publish(
        SubscriptionData::OperationUpdated {
            operation: Operation {
                op_id: row.request.op_id.to_string(),
                op: row.request.op,
                outcome: OperationOutcome::Succeeded {
                    result: result_data,
                },
                phase: row.progress.phase,
                created_at: timestamp(row.created_at),
                updated_at: timestamp(row.updated_at),
            },
        },
        None,
    );
    hub.publish(updated(), None);
    assert_eq!(next(&hub, live)["name"], "core.updated");
    assert!(hub.next(live).is_none());

    let (replay, _) = hub.attach();
    hub.subscribe(
        replay,
        1,
        SubscribeArgs {
            cursor: Some(result.cursor),
            ..args
        },
        None,
    )
    .unwrap();
    assert_eq!(next(&hub, replay)["ok"], true);
    assert_eq!(next(&hub, replay)["name"], "core.updated");
    assert!(hub.next(replay).is_none());
}
