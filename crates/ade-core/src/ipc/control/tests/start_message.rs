//! A client that quits before its first report, with and without a message in its start command
//! (docs/contracts/adapters.md 5.1).
use std::sync::atomic::{AtomicBool, Ordering};

use super::{account_plan::SAFE_CLAUDE_MANAGED_SETTINGS, *};
use crate::{
    ipc::object,
    wire::agents::{AdapterReportSource, ReportArgs},
};

const MESSAGE: Option<&str> = Some("Fix the build");
const NOTE: &str = "ended_unreported";

/// One role whose client quits by itself when the case says so.
struct Role {
    core: Core,
    owner: Client,
    project: String,
    account: String,
    quits: Arc<AtomicBool>,
}

impl Role {
    async fn new() -> Self {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = core.account(&mut owner).await;
        let quits = Arc::new(AtomicBool::new(false));
        let told = quits.clone();
        let claude = core.root.path().canonicalize().unwrap().join("bin/claude");
        core.machine.register_program(
            claude,
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"2.1.357 (Claude Code)\n").unwrap();
                    return;
                }
                if args == ["auth", "status"] {
                    let home = ctx
                        .environment()
                        .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                        .map(PathBuf::from);
                    let status = json!({"authMethod": "claude.ai", "configDirectory": home});
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                    return;
                }
                if claude_answers::asked(&args) {
                    claude_answers::answer(&ctx);
                    return;
                }
                while !told.swap(false, Ordering::AcqRel) {
                    if matches!(
                        ctx.next_event(true, Duration::from_millis(20)),
                        Ok(Event::Eof | Event::Signal(_)) | Err(_)
                    ) {
                        return;
                    }
                }
                ctx.exit(1);
            }),
        );
        Self {
            core,
            owner,
            project,
            account,
            quits,
        }
    }

    /// The role's first start; the tab as the reply has it.
    async fn start(&mut self, message: Option<&str>) -> Value {
        let mut args = json!({
            "project_id": self.project, "role": {"key": "worker", "title": "Worker"},
            "client": "claude_code", "account_id": self.account, "cwd": {"kind": "project"},
            "control": {"set": "worker"}
        });
        if let Some(message) = message {
            args["prompt"] = json!(message);
        }
        let reply = self
            .owner
            .mutation("agent.start", args, Uuid::now_v7())
            .await;
        ok(&reply)["terminal"].clone()
    }

    /// A new session of the stopped role.
    async fn start_again(&mut self, stopped: &Value, message: Option<&str>) -> Value {
        let mut args = json!({
            "role_id": stopped["agent"]["role_id"], "expect_generation": stopped["generation"],
            "session": "new"
        });
        if let Some(message) = message {
            args["prompt"] = json!(message);
        }
        let reply = self
            .owner
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await;
        ok(&reply)["terminal"].clone()
    }

    /// The client's first report.
    fn reports(&self, tab: &Value) {
        let session = &tab["agent"]["session"]["id"];
        let payload = json!({
            "hook_event_name": "SessionStart", "source": "startup", "session_id": session,
            "transcript_path": self.core.root.path().join("session.jsonl")
        });
        let service = self.core.service();
        let report = ReportArgs {
            terminal_id: tab["id"].as_str().unwrap().into(),
            generation: tab["generation"].as_u64().unwrap(),
            source: AdapterReportSource::ClaudeHook,
            event: Some("SessionStart".into()),
            payload_bytes: payload.to_string().len() as u64,
            payload: object(payload),
            truncated: false,
            host: None,
        };
        service.pty.adapter_report(&service, &report, None);
    }

    /// The person's line, once it has reached the client.
    async fn types(&self, tab: &Value, line: &str) {
        let id = tab["id"].as_str().unwrap();
        self.core.service().pty.test_type(id, line.as_bytes());
        tokio::time::timeout(BOUND, async {
            while self.core.service().pty.test_prompt_last_write(id).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the line reaches the client");
    }

    async fn tab(&mut self) -> Value {
        let reply = self
            .owner
            .req("terminal.list", json!({"project_id": self.project}))
            .await;
        ok(&reply)["terminals"][0].clone()
    }

    /// The client quits; the stopped tab as the window shows it.
    async fn quits(&mut self) -> Value {
        self.quits.store(true, Ordering::Release);
        tokio::time::timeout(BOUND, async {
            loop {
                let tab = self.tab().await;
                if tab["state"] == "exited" {
                    return tab;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the tab stops with its client")
    }

    /// The earlier sessions the role shows, newest first.
    async fn history(&mut self) -> Vec<(Value, Value)> {
        let reply = self
            .owner
            .req("role.list", json!({"project_id": self.project}))
            .await;
        let history = ok(&reply)["roles"][0]["history"].as_array().unwrap();
        history
            .iter()
            .map(|session| (session["id"].clone(), session["verification"].clone()))
            .collect()
    }
}

fn has(tab: &Value, note: &str) -> bool {
    let notes = tab["agent"]["notes"].as_array().unwrap();
    notes.contains(&json!(note))
}

fn session(tab: &Value) -> (Value, Value) {
    let session = &tab["agent"]["session"];
    (session["id"].clone(), session["verification"].clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_session_that_quits_unreported_after_a_message_is_told_of_and_stays_in_the_history() {
    let mut role = Role::new().await;
    let first = role.start(None).await;
    role.reports(&first);
    let before = role.quits().await;
    let earlier = session(&before);
    assert_eq!(earlier.1, "verified");

    let briefed = role.start_again(&before, MESSAGE).await;
    let left = (session(&briefed).0, json!("unverified"));
    assert_ne!(left.0, earlier.0);
    assert!(!has(&briefed, NOTE));
    let tab = role.quits().await;
    assert!(has(&tab, NOTE), "{tab}");
    assert_eq!(session(&tab), earlier);
    assert_eq!(role.history().await, std::slice::from_ref(&left));

    // An older core reads the stored notes with its own closed list, and skips a field it lacks.
    let stored: String = role
        .core
        .db()
        .query_row(
            "SELECT json_extract(launch, '$.adapter') FROM generations WHERE n = 2",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let stored: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(stored[NOTE], true);
    let notes = stored["binding"]["notes"].as_array().unwrap();
    assert!(!notes.contains(&json!(NOTE)), "{notes:?}");

    role.core.restart();
    role.owner = role.core.owner().await;
    let tab = role.tab().await;
    assert!(has(&tab, NOTE), "{tab}");

    // Without a message the way back is silent, and the session that did nothing is not kept.
    let silent = role.start_again(&tab, None).await;
    assert!(!has(&silent, NOTE));
    let tab = role.quits().await;
    assert!(!has(&tab, NOTE), "{tab}");
    assert_eq!(session(&tab), earlier);
    assert_eq!(role.history().await, [left]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_session_that_quits_unreported_is_told_of_and_the_next_start_keeps_its_id() {
    let mut role = Role::new().await;
    let started = role.start(MESSAGE).await;
    let only = session(&started);
    let tab = role.quits().await;
    assert!(has(&tab, NOTE), "{tab}");
    assert_eq!(session(&tab), only);
    assert_eq!(only.1, "pending");
    assert!(role.history().await.is_empty());

    let next = role.start_again(&tab, None).await;
    assert_ne!(session(&next).0, only.0);
    assert!(!has(&next, NOTE));
    assert_eq!(role.history().await, [(only.0, json!("unverified"))]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_back_at_a_session_it_cannot_resume_is_told_of_and_shows_it_unconfirmed() {
    let mut role = Role::new().await;
    role.start(MESSAGE).await;
    let tab = role.quits().await;
    let earlier = session(&tab);

    let second = role.start_again(&tab, MESSAGE).await;
    let left = session(&second).0;
    let tab = role.quits().await;
    assert!(has(&tab, NOTE), "{tab}");
    assert_eq!(session(&tab), (earlier.0, json!("pending")));
    assert_eq!(tab["agent"]["session"]["resumable"], false);
    assert_eq!(role.history().await, [(left, json!("unverified"))]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_with_a_message_that_the_person_typed_into_is_unverified_as_before() {
    let mut role = Role::new().await;
    let started = role.start(MESSAGE).await;
    role.types(&started, "And the tests\r").await;
    let tab = role.quits().await;
    assert_eq!(session(&tab), (session(&started).0, json!("unverified")));
    assert!(has(&tab, "session_unverified"), "{tab}");
    assert!(!has(&tab, NOTE), "{tab}");
}
