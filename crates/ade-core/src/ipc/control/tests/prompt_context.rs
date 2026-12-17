use super::*;
use crate::{
    homes::codex_process::{ProcessStamp, Recorded},
    store::tasks::NewMail,
    wire::{
        agents::{AccountClient, AdapterVerification, PROMPT_CONTEXT_OP},
        tasks::{TaskActor, TaskMailDeliveryState, TaskMailKind, TaskMailSource, TaskMailbox},
    },
};

fn owner_mail(
    core: &Core,
    project: &str,
    role: &str,
    at: i64,
    source: Option<TaskMailSource>,
) -> String {
    let id = Uuid::now_v7().to_string();
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[Change::PutMail(&NewMail {
            id: id.clone(),
            project_id: project.into(),
            task_id: None,
            from: TaskActor::Owner,
            owner_source: source,
            to: TaskMailbox::Role {
                role_id: role.into(),
            },
            kind: TaskMailKind::Note,
            text: "Owner note".into(),
            reply_to: None,
            sent_at: at,
        })])
        .unwrap();
    id
}

async fn hook_peer(core: &Core, pid: u32, parent: Option<ProcessStamp>) -> Client {
    let (client, server) = tokio::io::duplex(65_536);
    let mut client = Client {
        stream: client,
        id: 0,
    };
    tokio::spawn(ipc::connection(
        core.service(),
        Local::new(server),
        Authentication::LocalPeer {
            pid: Some(pid),
            parent,
        },
        BOUND,
    ));
    client
        .send(&json!({
            "t": "hello", "protocol": {"versions": [1]},
            "client": {"name": "ade-hook", "version": "1"},
            "features": ["agents"], "auth": {"scheme": "peer"}
        }))
        .await;
    let welcome = client.read().await;
    assert_eq!(welcome["principal"]["kind"], "role");
    client
}

async fn phone(client: &mut Client, args: &Value) -> bool {
    let reply = client.req(PROMPT_CONTEXT_OP, args.clone()).await;
    let result = ok(&reply);
    assert!(result["phone"].is_boolean());
    result["phone"] == true
}

async fn check_prompt_context(client: AccountClient) {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (tab, launch) = core
        .launch(&mut owner, &project, &account, "lead", "lead")
        .await;
    let terminal = tab["terminal"]["id"].as_str().unwrap();
    let role = tab["role"]["id"].as_str().unwrap();
    let generation = tab["terminal"]["generation"].as_u64().unwrap();
    let at = now();
    let service = core.service();
    let handle = service.store_handle().unwrap();
    {
        // Seed the vendor binding so the test exercises the hook read against a real
        // core and an instrumented fake PTY without needing a vendor account.
        let mut store = handle.lock().unwrap();
        let mut row = store.generation(terminal, generation).unwrap().unwrap();
        row.started_at = at - 600_000;
        let mut adapter = store
            .claude_generation(terminal, generation)
            .unwrap()
            .unwrap();
        adapter.binding.client = client;
        adapter.binding.session.client = client;
        adapter.binding.session.id = Some(launch.session.clone());
        adapter.binding.session.verification = AdapterVerification::Verified;
        adapter.codex_scoped_hooks = client == AccountClient::Codex;
        store.save_claude(terminal, &adapter).unwrap();
        store.apply(&[Change::PutGeneration(&row)]).unwrap();
    }
    let parent = (client == AccountClient::Codex).then_some(ProcessStamp {
        pid: launch.pid,
        start: 1,
    });
    if let Some(parent) = parent {
        assert!(
            service
                .pty
                .test_set_prompt_codex_host(terminal, Recorded::Native(parent))
        );
    }
    let mut hook = hook_peer(&core, launch.pid, parent).await;
    let mut args = json!({
        "terminal_id": terminal, "generation": generation, "session_id": launch.session
    });
    assert!(!phone(&mut hook, &args).await);
    owner_mail(
        &core,
        &project,
        role,
        at - 600_001,
        Some(TaskMailSource::Phone),
    );
    owner_mail(
        &core,
        &project,
        role,
        at - 300_001,
        Some(TaskMailSource::Phone),
    );
    assert!(!phone(&mut hook, &args).await);

    let recent = owner_mail(&core, &project, role, at - 10, Some(TaskMailSource::Phone));
    assert!(phone(&mut hook, &args).await);
    if let Some(parent) = parent {
        let wrong_parent = ProcessStamp {
            start: parent.start + 1,
            ..parent
        };
        let mut foreign = hook_peer(&core, launch.pid, Some(wrong_parent)).await;
        assert!(!phone(&mut foreign, &args).await);
    }
    let refused = owner.req(PROMPT_CONTEXT_OP, args.clone()).await;
    reason(&refused, "capability_required");
    args["generation"] = json!(generation + 1);
    assert!(!phone(&mut hook, &args).await);
    args["generation"] = json!(generation);
    args["session_id"] = json!(Uuid::now_v7().to_string());
    assert!(!phone(&mut hook, &args).await);
    args["session_id"] = json!(launch.session);

    owner_mail(
        &core,
        &project,
        role,
        at - 9,
        Some(TaskMailSource::Computer),
    );
    assert!(!phone(&mut hook, &args).await);
    owner_mail(&core, &project, role, at - 8, Some(TaskMailSource::Phone));
    assert!(phone(&mut hook, &args).await);
    owner_mail(&core, &project, role, at - 7, None);
    assert!(!phone(&mut hook, &args).await);
    owner_mail(&core, &project, role, at - 6, Some(TaskMailSource::Phone));
    assert!(phone(&mut hook, &args).await);
    {
        let mut store = handle.lock().unwrap();
        let mut row = store.generation(terminal, generation).unwrap().unwrap();
        row.started_at = at - 5;
        store.apply(&[Change::PutGeneration(&row)]).unwrap();
    }
    assert!(!phone(&mut hook, &args).await);
    let store = handle.lock().unwrap();
    let mail = store.mail(&recent).unwrap().unwrap();
    drop(store);
    assert_eq!(mail.delivery.state, TaskMailDeliveryState::Queued);
    assert_eq!(mail.delivery.deliveries, 0);
    assert_eq!(
        launch
            .input_bytes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert_eq!(service.pty.test_prompt_last_write(terminal), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_prompt_hook_reads_recent_phone_context_without_terminal_input() {
    check_prompt_context(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_prompt_hook_reads_recent_phone_context_without_terminal_input() {
    check_prompt_context(AccountClient::Codex).await;
}
