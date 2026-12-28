//! A letter already announced in a real managed-dialogue turn of the stand-in.

use super::*;

const NOTICE: &str = "ADE inbox notice: You have unread role mail. Read it with `ade mail inbox`.";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_the_key_wakes_the_same_dialogue_once_for_its_failed_mail_turn() {
    run_failed_notice(&["authentication_failed"], true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_the_key_reannounces_a_letter_the_failed_turn_never_took() {
    run_failed_notice(&["authentication_failed"], false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_repaired_refusal_reannounces_the_letter_only_once() {
    run_failed_notice(&["authentication_failed", "authentication_failed"], true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_non_authentication_failure_does_not_reannounce_the_returned_letter() {
    run_failed_notice(&["server_error"], true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn continuing_after_a_billing_failure_reannounces_the_untaken_letter_once() {
    run_failed_notice(&["billing_error", "billing_error"], false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_the_key_after_a_late_billing_record_reannounces_the_returned_letter_once() {
    run_failed_notice(&["billing_error"], true).await;
}

async fn run_failed_notice(failures: &[&str], takes_letter: bool) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let Some((program, version)) = team_dialogue::dialogue_package(&core).await else {
        // The managed dialogue is available on Linux and macOS.
        return;
    };
    let (launched, launches) = mpsc::channel();
    let (heard, messages) = mpsc::channel();
    let (finished, outcomes) = mpsc::channel();
    let outcomes = Mutex::new(outcomes);
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                    .unwrap();
                return;
            }
            let shown: Vec<_> = args
                .iter()
                .map(|arg| match arg.as_str() {
                    "--session-id"
                    | "--resume"
                    | "--name"
                    | "--model"
                    | "--effort"
                    | "--settings"
                    | "--input-format"
                    | "--output-format"
                    | "--verbose"
                    | "--include-partial-messages"
                    | "--replay-user-messages"
                    | "--print"
                    | "--"
                    | "stream-json" => arg.as_str(),
                    _ => "<value>",
                })
                .collect();
            eprintln!("claude start pid={} args={shown:?}", ctx.pid());
            let session = args
                .windows(2)
                .find(|args| matches!(args[0].as_str(), "--session-id" | "--resume"))
                .unwrap()[1]
                .clone();
            launched
                .send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    session: session.clone(),
                    args,
                    input_bytes: Default::default(),
                })
                .unwrap();
            let write = |frame: Value| {
                ctx.write_out(format!("{frame}\n").as_bytes()).unwrap();
            };
            let mut buffer = Vec::new();
            while let Some(frame) = protocol_line(&ctx, &mut buffer) {
                if frame["type"] == "control_request" {
                    write(json!({"type":"control_response","response":{
                        "subtype":"success", "request_id":frame["request_id"],
                        "response":{"session_state":"idle"}
                    }}));
                } else if frame["type"] == "user" {
                    let id = frame["uuid"].clone();
                    write(json!({"type":"user","uuid":id,"session_id":session,"isReplay":true}));
                    heard.send((ctx.pid(), frame)).unwrap();
                    let Ok(refused) = outcomes.lock().unwrap().recv_timeout(BOUND) else {
                        return;
                    };
                    write(
                        json!({"type":"result","subtype":"success","session_id":session,
                        "user_message_uuid":id,"is_error":refused}),
                    );
                }
            }
        }),
    );
    let mut owner = core.owner().await;
    let billing = failures.contains(&"billing_error");
    let prove_revocation =
        billing && takes_letter && std::env::var_os("ADE_1089_PROBE_MOVE_BEFORE_INBOX").is_some();
    if billing {
        let features = [FEATURES, &["key_balance_wait"]].concat();
        owner = core.hello(core.owner_pid, None, &features).await.0;
    }
    let pair = Pair::claude(&core, &mut owner, false).await;
    if billing {
        plan(
            &core,
            &pair.project,
            &[(&pair.first, None), (&pair.second, None)],
            &[],
            prove_revocation,
        );
    }
    let started = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":pair.project, "client":"claude_code", "managed":true,
                "role":{"key":"worker","title":"Worker"}, "control":{"set":"worker"},
                "account_id":pair.first.id, "cwd":{"kind":"project"}
            }),
            Uuid::now_v7(),
        )
        .await;
    let started = ok(&started).clone();
    let launch = wait("the managed stand-in launch", || launches.try_recv().ok()).await;
    let terminal = &started["terminal"];
    let peer = verified_claude(&core, terminal, &launch, false).await;
    mark_linked(&core, &pair.first, terminal);
    if billing {
        super::codex_check::mark_handoff(&core, &pair.first, terminal);
    }
    let mut session = Session {
        started,
        launch,
        peer,
    };

    let sent = owner
        .mutation(
            "mail.send",
            json!({
                "project_id":pair.project,
                "to":{"kind":"role","role_id":session.started["role"]["id"]},
                "text":"Read this build result"
            }),
            Uuid::now_v7(),
        )
        .await;
    let id = ok(&sent)["message"]["id"].as_str().unwrap();
    let (pid, first) = wait("the ordinary mail announcement", || {
        messages.try_recv().ok()
    })
    .await;
    assert_eq!(first["uuid"], id);
    assert_eq!(first["message"]["content"], NOTICE);
    assert_eq!(pid, session.launch.pid);

    let (mut worker, _) = core.capability(&session.launch).await;
    let delivery = || -> (String, Option<i64>) {
        core.db()
            .query_row(
                "SELECT state, delivered_at FROM messages WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let mut notices = vec![first["uuid"].clone()];
    for (attempt, error) in failures.iter().enumerate() {
        let prompt = format!("mail-attempt-{attempt}");
        session
            .reports(
                "UserPromptSubmit",
                json!({"prompt":NOTICE,"prompt_id":prompt}),
            )
            .await;
        wait("the announced prompt began", || {
            let view = adapter(&core, session.terminal())?;
            (view["binding"]["state"] == "running" && view["turn"]["end"].is_null()).then_some(())
        })
        .await;
        let delivered = if takes_letter {
            let inbox = worker.req("mail.inbox", json!({})).await;
            assert_eq!(ok(&inbox)["messages"][0]["id"], id);
            Some(
                wait("the failed turn's letter is delivered", || {
                    let (state, at) = delivery();
                    (state == "delivered").then_some(at).flatten()
                })
                .await,
            )
        } else {
            assert_eq!(delivery(), ("queued".into(), None));
            None
        };
        let submitted = adapter(&core, session.terminal()).unwrap()["last_prompt_submit"]
            .as_i64()
            .unwrap();
        if billing && !takes_letter {
            super::claude_balance::write_billing_record(&session, submitted, 400);
        }
        session
            .reports("StopFailure", json!({"error":error,"prompt_id":prompt}))
            .await;
        let refused = wait("the admitted failure", || {
            let view = adapter(&core, session.terminal())?;
            let end = &view["turn"]["end"];
            (end["code"] == *error)
                .then(|| end["at"].as_i64())
                .flatten()
        })
        .await;
        finished.send(true).unwrap();
        if let Some(delivered) = delivered {
            crate::tasks::mail::tick(
                &service,
                &mut handle.lock().unwrap(),
                delivered + service.mail.lease_ms,
            );
            assert_eq!(delivery().0, "queued", "the lease returned the same letter");
        } else {
            assert_eq!(delivery(), ("queued".into(), None));
        }
        if billing {
            if takes_letter {
                // The transcript flush can follow the failure hook.
                super::claude_balance::write_billing_record(&session, submitted, 400);
            }
            wait("the billing refusal is confirmed", || {
                (adapter(&core, session.terminal())?["key_balance_refusal"]["at"] == refused)
                    .then_some(())
            })
            .await;
            if prove_revocation {
                use tokio::io::AsyncWriteExt;

                let terminal = session.terminal();
                let generation = terminal["generation"].as_u64().unwrap();
                wait(
                    "the automatic move has stopped the original generation",
                    || {
                        (!move_states(&core, terminal).is_empty()
                            && terminal_generation(&core, terminal, generation).is_none())
                        .then_some(())
                    },
                )
                .await;
                let resumed = wait("the next Claude process enters the stand-in", || {
                    launches.try_recv().ok()
                })
                .await;
                let (next, payer) = wait("the next Claude process is recorded", || {
                    core.db()
                        .query_row(
                            "SELECT n, json_extract(launch, '$.account_id') FROM generations
                             WHERE terminal_id = ?1 AND json_extract(process, '$.pid') = ?2",
                            params![terminal["id"].as_str(), resumed.pid],
                            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
                        )
                        .ok()
                })
                .await;
                let (from, to, trigger, person_receipt): (String, String, String, bool) = core
                    .db()
                    .query_row(
                        "SELECT from_account_id, to_account_id, trigger, op_id IS NOT NULL
                         FROM account_moves WHERE terminal_id = ?1 AND generation = ?2",
                        params![terminal["id"].as_str(), terminal["generation"].as_i64()],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                    )
                    .unwrap();
                let handle = service.store_handle().unwrap();
                let account = handle
                    .lock()
                    .unwrap()
                    .account(&payer)
                    .unwrap()
                    .unwrap()
                    .account;
                eprintln!(
                    "claude launch origin: pid={} generation={next} trigger={trigger} person_receipt={person_receipt} payer={payer} from={from} to={to} has_key={} plan_may_take={}",
                    resumed.pid,
                    account.key.is_some(),
                    account.plan_may_take(),
                );
                assert_eq!(next, terminal["generation"].as_i64().unwrap() + 1);
                assert_eq!(trigger, "limit_prompt");
                assert!(!person_receipt);
                assert_eq!(from, pair.first.id);
                assert_eq!(to, pair.second.id);
                assert_eq!(payer, to);
                assert!(account.key.is_none() && account.plan_may_take());
                assert!(resumed.args.iter().any(|arg| arg == "--resume"));
                assert_eq!(
                    resumed.env.get(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR")),
                    Some(pair.second.home.as_os_str()),
                    "the resumed process uses the spare account's home",
                );
                // The original worker already made its first request. Attempt the second
                // on that same socket, and read the queued frame even if the write is closed.
                let bytes = serde_json::to_vec(&json!({
                    "t":"req","id":2,"op":"mail.inbox","args":{}
                }))
                .unwrap();
                let mut request = u32::try_from(bytes.len() + 1)
                    .unwrap()
                    .to_be_bytes()
                    .to_vec();
                request.push(0);
                request.extend(bytes);
                let write = worker.stream.write_all(&request).await;
                let frame = worker.read().await;
                eprintln!(
                    "mail.inbox after automatic move: write={:?}, frame={frame}",
                    write.err().map(|error| error.kind())
                );
                assert_eq!(frame["t"], "bye", "{frame}");
                assert_eq!(frame["code"], "capability_revoked", "{frame}");
                assert!(frame.get("id").is_none(), "{frame}");
                assert_eq!(
                    frame["id"], 2,
                    "mail.inbox: expected response id 2, received {frame}"
                );
            }
        } else if *error != "authentication_failed" {
            assert_eq!(
                session.tab(&mut owner).await["key_sign_in_refusal"],
                Value::Null
            );
            break;
        }
        let inbox = worker.req("mail.inbox", json!({})).await;
        assert_eq!(
            ok(&inbox)["messages"],
            json!([]),
            "still held on the refused key"
        );
        assert!(messages.try_recv().is_err());

        if billing && !takes_letter {
            let tab = session.tab(&mut owner).await;
            assert_eq!(tab["waits"]["reason"], "key_balance");
            let args = json!({"terminal_id":session.terminal()["id"],"id":tab["waits"]["id"]});
            ok(&owner.req("agent.go_on", args).await);
            wait(
                "the next billing attempt starts in a later millisecond",
                || (now() > refused).then_some(()),
            )
            .await;
        } else {
            // Model the committed replacement on this fake launch. The real probe performs key_replace.
            mark_linked(&core, &pair.first, session.terminal());
            repaired(&core, &pair.first, Some(refused + 1), None);
            service
                .pty
                .owned_key_repaired(&service, &mut handle.lock().unwrap(), &pair.first.id);
        }
        let (same_pid, retry) = if billing {
            messages
                .recv_timeout(BOUND)
                .expect("a repaired balance must wake the same dialogue")
        } else {
            wait("the same dialogue to announce the returned letter", || {
                messages.try_recv().ok()
            })
            .await
        };
        assert_eq!(same_pid, pid);
        assert_eq!(retry["message"]["content"], NOTICE);
        assert!(
            !notices.contains(&retry["uuid"]),
            "each retry has a new turn ID"
        );
        notices.push(retry["uuid"].clone());
    }
    if billing || failures.last() == Some(&"authentication_failed") {
        let inbox = worker.req("mail.inbox", json!({})).await;
        let letters = ok(&inbox)["messages"].as_array().unwrap();
        assert_eq!(letters.len(), 1);
        assert_eq!(letters[0]["id"], id);
        ok(&worker.req("mail.ack", json!({"message_ids":[id]})).await);
        finished.send(false).unwrap();
        session.reports("Stop", json!({})).await;
        assert_eq!(delivery().0, "acked");
        assert_eq!(
            ok(&worker.req("mail.inbox", json!({})).await)["messages"],
            json!([])
        );
    }
    let next = owner
        .mutation(
            "mail.send",
            json!({
                "project_id":pair.project,
                "to":{"kind":"role","role_id":session.started["role"]["id"]},
                "text":"Read the next build result"
            }),
            Uuid::now_v7(),
        )
        .await;
    let next_id = &ok(&next)["message"]["id"];
    let (next_pid, next_notice) = wait("the dialogue to announce the next letter", || {
        messages.try_recv().ok()
    })
    .await;
    assert_eq!(next_pid, pid);
    assert_eq!(
        next_notice["uuid"], *next_id,
        "only the new letter was announced"
    );
    finished.send(false).unwrap();
    assert!(launches.try_recv().is_err(), "the dialogue was relaunched");
}
