//! A letter already announced in a real managed-dialogue turn of the stand-in.

use super::*;

const NOTICE: &str = "ADE inbox notice: You have unread role mail. Read it with `ade mail inbox`.";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_the_key_wakes_the_same_dialogue_once_for_its_failed_mail_turn() {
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
            let session = args
                .windows(2)
                .find(|args| args[0] == "--session-id")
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
    let pair = Pair::claude(&core, &mut owner, false).await;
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

    session
        .reports(
            "UserPromptSubmit",
            json!({"prompt":NOTICE,"prompt_id":"mail-first"}),
        )
        .await;
    let (mut worker, _) = core.capability(&session.launch).await;
    let inbox = worker.req("mail.inbox", json!({})).await;
    assert_eq!(ok(&inbox)["messages"][0]["id"], id);
    let delivery = || -> (String, Option<i64>) {
        core.db()
            .query_row(
                "SELECT state, delivered_at FROM messages WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    let delivered = wait("the failed turn's letter is delivered", || {
        let (state, at) = delivery();
        (state == "delivered").then_some(at).flatten()
    })
    .await;

    session
        .reports(
            "StopFailure",
            json!({"error":"authentication_failed","prompt_id":"mail-first"}),
        )
        .await;
    let refused = wait("the admitted authentication failure", || {
        adapter(&core, session.terminal())?["key_sign_in_refusal"]["at"].as_i64()
    })
    .await;
    finished.send(true).unwrap();
    let service = core.service();
    let handle = service.store_handle().unwrap();
    crate::tasks::mail::tick(
        &service,
        &mut handle.lock().unwrap(),
        delivered + service.mail.lease_ms,
    );
    assert_eq!(delivery().0, "queued", "the lease returned the same letter");
    let inbox = worker.req("mail.inbox", json!({})).await;
    assert_eq!(
        ok(&inbox)["messages"],
        json!([]),
        "still held on the refused key"
    );
    assert!(messages.try_recv().is_err());

    // Model the committed replacement on this fake launch. The real probe performs key_replace.
    mark_linked(&core, &pair.first, session.terminal());
    repaired(&core, &pair.first, Some(refused + 1), None);
    service
        .pty
        .owned_key_repaired(&service, &mut handle.lock().unwrap(), &pair.first.id);
    let (same_pid, retry) = wait("the same dialogue to announce the returned letter", || {
        messages.try_recv().ok()
    })
    .await;
    assert_eq!(same_pid, pid);
    assert_eq!(retry["message"]["content"], NOTICE);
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
