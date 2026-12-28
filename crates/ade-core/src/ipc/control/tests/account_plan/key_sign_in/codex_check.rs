//! A verified Codex turn can prompt one check of its linked key at the vendor.

use super::*;

use std::{
    io::Write,
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::{mpsc as async_mpsc, oneshot},
};

mod balance;

struct Vendor {
    origin: reqwest::Url,
    seen: Arc<AtomicUsize>,
    requests: async_mpsc::UnboundedReceiver<oneshot::Sender<Option<u16>>>,
    server: tokio::task::JoinHandle<()>,
}

impl Vendor {
    async fn start(core: &Core) -> Self {
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin =
            reqwest::Url::parse(&format!("http://{}", socket.local_addr().unwrap())).unwrap();
        let seen = Arc::new(AtomicUsize::new(0));
        let seen_by_server = Arc::clone(&seen);
        let (sent, requests) = async_mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            while let Ok((mut peer, _)) = socket.accept().await {
                seen_by_server.fetch_add(1, Ordering::Relaxed);
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.ends_with(b"\r\n\r\n") {
                    let Ok(read) = peer.read(&mut buffer).await else {
                        break;
                    };
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..read]);
                    assert!(request.len() < 8192);
                }
                assert!(request.starts_with(b"GET /v1/models HTTP/1.1\r\n"));
                assert!(
                    String::from_utf8_lossy(&request)
                        .lines()
                        .any(|line| line.starts_with("authorization: Bearer "))
                );
                let (answer, replied) = oneshot::channel();
                if sent.send(answer).is_err() {
                    return;
                }
                if let Ok(Some(status)) = replied.await {
                    let body = if status == 200 {
                        r#"{"object":"list","data":[]}"#
                    } else {
                        "{}"
                    };
                    let response = format!(
                        "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = peer.write_all(response.as_bytes()).await;
                }
            }
        });
        let vendor = Self {
            origin,
            seen,
            requests,
            server,
        };
        vendor.attach(core);
        vendor
    }

    fn attach(&self, core: &Core) {
        core.service()
            .accounts
            .model_catalogs
            .key_vendor
            .set(self.origin.clone())
            .expect("one synthetic vendor");
    }

    fn count(&self) -> usize {
        self.seen.load(Ordering::Relaxed)
    }

    async fn next(&mut self) -> oneshot::Sender<Option<u16>> {
        tokio::time::timeout(BOUND, self.requests.recv())
            .await
            .expect("the unanswered Codex turn should check its linked key")
            .expect("the synthetic vendor is still serving")
    }

    async fn quiet(&mut self) {
        assert!(
            tokio::time::timeout(Duration::from_millis(1100), self.requests.recv())
                .await
                .is_err(),
            "unexpected key check"
        );
    }
}

impl Drop for Vendor {
    fn drop(&mut self) {
        self.server.abort();
    }
}

pub(in crate::ipc::control::tests::account_plan) fn mark_handoff(
    core: &Core,
    account: &Account,
    terminal: &Value,
) {
    let handle = core.service().store_handle().unwrap();
    let store = handle.lock().unwrap();
    let slot = store
        .account(&account.id)
        .unwrap()
        .unwrap()
        .account
        .key
        .unwrap()
        .slot
        .unwrap();
    assert_eq!(
        core.db()
            .execute(
                "UPDATE generations SET launch = json_set(launch,
                '$.adapter.owned_key_slot', ?3, '$.adapter.owned_key_handed_at', ?4)
             WHERE terminal_id = ?1 AND n = ?2",
                params![
                    terminal["id"].as_str(),
                    terminal["generation"].as_i64(),
                    slot.to_string(),
                    now()
                ]
            )
            .unwrap(),
        1
    );
}

pub(in crate::ipc::control::tests::account_plan) async fn close_turn(
    core: &Core,
    terminal: &Value,
    rollout: &Path,
    kind: &str,
    answer: Value,
    error: Value,
) {
    let bound = adapter(core, terminal).unwrap()["binding"]["session"]["bound_at"]
        .as_str()
        .and_then(parse_limit_timestamp)
        .unwrap();
    wait("the next Codex turn starts after the binding", || {
        (now() > bound).then_some(())
    })
    .await;
    let turn = Uuid::now_v7();
    let started = now();
    wait("a later timestamp for the end of the turn", || {
        (now() > started).then_some(())
    })
    .await;
    let ended = now();
    let mut rollout = fs::OpenOptions::new().append(true).open(rollout).unwrap();
    let records = [
        json!({"type":"event_msg","timestamp":timestamp(started),
            "payload":{"type":"task_started","turn_id":turn}}),
        json!({"type":"event_msg","timestamp":timestamp(ended),
            "payload":{"type":kind,"turn_id":turn,"last_agent_message":answer,"error":error}}),
    ];
    writeln!(rollout, "{}\n{}", records[0], records[1]).unwrap();
    wait("adehq read the closing Codex record", || {
        (adapter(core, terminal)?["turn"]["end"]["at"] == ended).then_some(())
    })
    .await;
}

struct Scene {
    core: Core,
    owner: Client,
    account: Account,
    project: String,
    role: String,
    terminal: Value,
    launch: Launch,
    rollout: PathBuf,
}

impl Scene {
    async fn new() -> Self {
        Self::start(true).await
    }

    async fn start(linked: bool) -> Self {
        Self::for_payer(linked, &[]).await
    }

    async fn for_payer(linked: bool, offered: &[&str]) -> Self {
        Self::in_project("codex-key-check", linked, offered).await
    }

    async fn in_project(project: &str, linked: bool, offered: &[&str]) -> Self {
        let core = Core::start(FakeContainment::Cgroup);
        let launches = fake_codex(&core);
        drop(core.owner().await);
        let features = [FEATURES, &["key_sign_in_wait", "unread_wait"], offered].concat();
        let mut owner = core.hello(core.owner_pid, None, &features).await.0;
        let project = core.project(project);
        let label = if linked {
            "Linked Codex"
        } else {
            "Codex subscription"
        };
        let account = Account::create_codex(&mut owner, label).await;
        account.catalogue(&["gpt-6.2-sol"]);
        let started = start_codex(&mut owner, &project, &account, "worker").await;
        let terminal = started["terminal"].clone();
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&account, &launch);
        prove_codex(&core, &terminal, &launch, false).await;
        if linked {
            mark_linked(&core, &account, &terminal);
            mark_handoff(&core, &account, &terminal);
        }
        let rollout = account.home.join(format!(
            "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{}.jsonl",
            launch.session
        ));
        Self {
            core,
            owner,
            account,
            project,
            role: started["role"]["id"].as_str().unwrap().into(),
            terminal,
            launch,
            rollout,
        }
    }

    async fn closes(&self, kind: &str, answer: Value, error: Value) {
        close_turn(
            &self.core,
            &self.terminal,
            &self.rollout,
            kind,
            answer,
            error,
        )
        .await;
    }

    async fn tab(&mut self) -> Value {
        let list = self.owner.req("terminal.list", json!({})).await;
        ok(&list)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == self.terminal["id"])
            .unwrap()
            .clone()
    }

    async fn no_refusal(&mut self) {
        let tab = self.tab().await;
        assert!(tab["key_sign_in_refusal"].is_null());
        assert_ne!(tab["waits"]["reason"], "key_sign_in");
        assert_eq!(overview::notices(&self.core), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unanswered_codex_turn_with_a_vendor_401_shows_one_key_refusal() {
    let mut scene = Scene::new().await;
    let mut vendor = Vendor::start(&scene.core).await;
    scene
        .closes("task_complete", Value::Null, Value::Null)
        .await;
    vendor.next().await.send(Some(401)).unwrap();
    wait(
        "one account notification for the rejected Codex key",
        || (overview::notices(&scene.core) > 0).then_some(()),
    )
    .await;
    let tab = scene.tab().await;
    assert_eq!(tab["waits"]["reason"], "key_sign_in");
    assert_eq!(tab["key_sign_in_refusal"]["account_id"], scene.account.id);
    vendor.quiet().await;
    assert_eq!(overview::notices(&scene.core), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_key_check_only_treats_a_vendor_401_as_rejection() {
    let mut scene = Scene::new().await;
    let mut vendor = Vendor::start(&scene.core).await;
    for status in [Some(200), Some(403), Some(429), None] {
        scene
            .closes("turn_complete", Value::Null, Value::Null)
            .await;
        vendor.next().await.send(status).unwrap();
        vendor.quiet().await;
        scene.no_refusal().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_answered_limited_or_locked_codex_turn_does_not_send_a_key_check() {
    let mut scene = Scene::new().await;
    let mut vendor = Vendor::start(&scene.core).await;
    scene.closes("turn_aborted", Value::Null, Value::Null).await;
    vendor.quiet().await;
    scene
        .closes("task_complete", json!("An answer"), Value::Null)
        .await;
    vendor.quiet().await;
    scene
        .closes(
            "task_complete",
            Value::Null,
            json!({"codex_error_info":"usage_limit_exceeded"}),
        )
        .await;
    vendor.quiet().await;
    scene.core.machine.lock_secrets(true);
    let prompts = scene.core.machine.prompts_shown();
    scene
        .closes("task_complete", Value::Null, Value::Null)
        .await;
    vendor.quiet().await;
    assert_eq!(scene.core.machine.prompts_shown(), prompts);
    scene.no_refusal().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_subscription_or_a_persons_stop_does_not_send_a_key_check() {
    for linked in [false, true] {
        let mut scene = Scene::start(linked).await;
        let mut vendor = Vendor::start(&scene.core).await;
        if linked {
            let handle = scene.core.service().store_handle().unwrap();
            let _store = handle.lock().unwrap();
            assert_eq!(
                scene
                    .core
                    .db()
                    .execute(
                        "UPDATE generations SET launch = json_set(launch,
                        '$.adapter.stopped_by_person', json('true'))
                     WHERE terminal_id = ?1 AND n = ?2",
                        params![
                            scene.terminal["id"].as_str(),
                            scene.terminal["generation"].as_i64()
                        ],
                    )
                    .unwrap(),
                1
            );
        }
        scene
            .closes("task_complete", Value::Null, Value::Null)
            .await;
        vendor.quiet().await;
        scene.no_refusal().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_codex_key_check_cannot_mark_the_replacement_as_rejected() {
    let mut scene = Scene::new().await;
    let mut vendor = Vendor::start(&scene.core).await;
    scene
        .closes("task_complete", Value::Null, Value::Null)
        .await;
    let reply = vendor.next().await;
    key_without_limit::mark_key_without_limit(&scene.core, &scene.account);
    reply.send(Some(401)).unwrap();
    vendor.quiet().await;
    scene.no_refusal().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_a_rejected_codex_key_leaves_the_failed_turns_letter_unread_until_ack() {
    for taken in [false, true] {
        let mut scene = Scene::new().await;
        let mut vendor = Vendor::start(&scene.core).await;
        let sent = scene
            .owner
            .mutation(
                "mail.send",
                json!({"project_id":scene.project, "to":{"kind":"role", "role_id":scene.role},
                    "text":"Review the change"}),
                Uuid::now_v7(),
            )
            .await;
        let id = ok(&sent)["message"]["id"].as_str().unwrap();
        let (mut worker, _) = scene.core.capability(&scene.launch).await;
        let delivery = || -> (String, Option<i64>) {
            scene
                .core
                .db()
                .query_row(
                    "SELECT state, delivered_at FROM messages WHERE id = ?1",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap()
        };
        let delivered = if taken {
            let inbox = worker.req("mail.inbox", json!({})).await;
            assert_eq!(ok(&inbox)["messages"][0]["id"], id);
            Some(wait("the Codex turn took the letter", || delivery().1).await)
        } else {
            None
        };

        scene
            .closes("task_complete", Value::Null, Value::Null)
            .await;
        vendor.next().await.send(Some(401)).unwrap();
        wait("the rejected key holds the Codex inbox", || {
            adapter(&scene.core, &scene.terminal)?["key_sign_in_refusal"]["at"].as_i64()
        })
        .await;
        if let Some(delivered) = delivered {
            assert_eq!(delivery().0, "delivered");
            let service = scene.core.service();
            let handle = service.store_handle().unwrap();
            crate::tasks::mail::tick(
                &service,
                &mut handle.lock().unwrap(),
                delivered + service.mail.lease_ms,
            );
        }
        assert_eq!(delivery().0, "queued");
        assert_eq!(
            ok(&worker.req("mail.inbox", json!({})).await)["messages"],
            json!([]),
            "the refusal holds both untouched and returned letters"
        );
        assert_eq!(scene.tab().await["waits"]["reason"], "key_sign_in");

        let replace = scene.owner.mutation(
            "account.key_replace",
            json!({"account_id":scene.account.id, "key":format!("stand-in-{}", Uuid::now_v7())}),
            Uuid::now_v7(),
        );
        let (result, ()) = tokio::join!(replace, async {
            vendor.next().await.send(Some(200)).unwrap();
        });
        ok(&result);

        let service = scene.core.service();
        service.pty.test_look_for_wait(
            &service,
            scene.terminal["id"].as_str().unwrap(),
            now() + 61_000,
        );
        let tab = scene.tab().await;
        assert!(tab["key_sign_in_refusal"].is_null());
        assert_eq!(tab["waits"]["reason"], "unread");
        assert_eq!(tab["unread_mail_count"], 1);
        let sender = scene
            .owner
            .req("mail.list", json!({"project_id":scene.project}))
            .await;
        let unread = ok(&sender)["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["id"] == id)
            .unwrap();
        assert_eq!(unread["delivery"]["state"], "queued");
        assert_eq!(unread["delivery"]["reach"], "on_read");
        assert!(unread["delivery"]["kept"].is_null());

        let inbox = worker.req("mail.inbox", json!({})).await;
        let messages = ok(&inbox)["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["id"], id);
        ok(&worker.req("mail.ack", json!({"message_ids":[id]})).await);
        assert_eq!(
            ok(&worker.req("mail.inbox", json!({})).await)["messages"],
            json!([])
        );
    }
}
