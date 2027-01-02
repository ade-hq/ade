use super::*;

fn seed(core: &Core, settings: Value) {
    fs::write(
        core.service()
            .platform
            .paths
            .dirs()
            .state
            .join("ui-settings.json"),
        settings.to_string(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_names_the_explicit_project_document_language_without_an_inheritance_pointer() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    seed(
        &core,
        json!({
            "document_language": "en",
            (format!("{}/project_document_language", pair.project)): "ru"
        }),
    );
    start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    let launch = last_launch(&core);
    let instructions = told(&launch);
    assert!(
        instructions.contains("Use Russian for internal work read by agents"),
        "{instructions}"
    );
    assert!(
        instructions.contains("The saved choice for this project takes priority"),
        "{instructions}"
    );
    assert!(
        !instructions.contains("follow any explicit internal document language"),
        "{instructions}"
    );
    assert!(
        instructions.contains("Speak with the owner in English"),
        "{instructions}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_inherits_the_non_english_app_document_language_as_a_fallback() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    seed(&core, json!({"document_language":"ru"}));
    start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    let launch = last_launch(&core);
    let instructions = told(&launch);
    assert!(
        instructions.contains("Use Russian if that file gives no clear language for this work."),
        "{instructions}"
    );
    assert!(instructions.contains("follow any explicit internal document language in the registered project's root AGENTS.md"), "{instructions}");
    assert!(
        instructions.contains("Speak with the owner in English"),
        "{instructions}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changing_document_language_reaches_the_next_launch_and_preserves_the_current_generation() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let running = start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    let launch = last_launch(&core);
    assert!(told(&launch).contains("Use English if that file gives no clear language"));
    let terminal = running["terminal"]["id"].as_str().unwrap();
    let recorded_launch = || {
        core.db()
            .query_row(
                "SELECT launch FROM generations WHERE terminal_id = ?1 AND n = 1",
                [terminal],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
    };
    let before = recorded_launch();
    let set = owner
        .req(
            "settings.set",
            json!({"id":"document_language","value":"ru"}),
        )
        .await;
    assert_eq!(ok(&set)["value"], "ru");
    assert_no_launch(&core);
    assert_eq!(recorded_launch(), before);
    let relaunched = relaunch(&mut owner, &running, "new").await;
    assert_eq!(relaunched["terminal"]["generation"], 2);
    assert_eq!(
        relaunched["terminal"]["agent"]["document_language_delivery"],
        "launch"
    );
    assert!(told(&last_launch(&core)).contains("Use Russian if that file gives no clear language"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsupported_qwen_carries_document_language_in_the_task_or_a_core_letter() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let program = core.root.path().canonicalize().unwrap().join("bin/qwen");
    fs::write(&program, "").unwrap();
    let (sent, launches) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
            if args == ["--version"] {
                ctx.write_out(b"0.29.8\n").unwrap();
                return;
            }
            sent.send(args).unwrap();
            while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                ctx.next_event(true, BOUND)
            {}
        }),
    );
    let mut owner = core.owner().await;
    let project = core.project("team");
    let qwen = Account::register(
        &core,
        &mut owner,
        "older-qwen",
        AccountClient::QwenCode,
        false,
    )
    .await;
    plan(&core, &project, &[(&qwen, None)], &[], false);
    seed(&core, json!({"document_language":"ru"}));
    let created = owner
        .mutation(
            "task.create",
            json!({"project_id":project, "kind":"research", "title":"Read this"}),
            Uuid::now_v7(),
        )
        .await;
    let task = &ok(&created)["task"]["id"];
    let request = |key: &str| {
        json!({
            "project_id":project, "role":{"key":key,"title":key}, "client":"qwen_code",
            "account_id":qwen.id, "cwd":{"kind":"project"}, "control":{"set":"worker"}
        })
    };
    let mut with_task = request("builder");
    with_task["task"] = json!({"task_id":task,"purpose":"work","note":"Слова владельца"});
    let response = owner
        .mutation("agent.start", with_task, Uuid::now_v7())
        .await;
    assert_eq!(
        ok(&response)["terminal"]["agent"]["document_language_delivery"],
        "first_task"
    );
    let args = launches.recv_timeout(BOUND).unwrap();
    assert!(
        !args
            .iter()
            .any(|arg| arg.starts_with("--append-system-prompt="))
    );
    let prompt = args
        .iter()
        .find_map(|arg| arg.strip_prefix("--prompt-interactive="))
        .unwrap();
    assert!(
        prompt.contains("Use Russian if that file gives no clear language"),
        "{prompt}"
    );
    assert!(prompt.contains("Слова владельца"), "{prompt}");

    let response = owner
        .mutation("agent.start", request("reader"), Uuid::now_v7())
        .await;
    let started = ok(&response);
    assert_eq!(
        started["terminal"]["agent"]["document_language_delivery"],
        "letter"
    );
    let args = launches.recv_timeout(BOUND).unwrap();
    assert!(
        !args
            .iter()
            .any(|arg| arg.starts_with("--prompt-interactive="))
    );
    let (text, state): (String, String) = core
        .db()
        .query_row(
            "SELECT text, state FROM messages WHERE to_role_id = ?1 AND kind = 'note'",
            [started["role"]["id"].as_str().unwrap()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(
        text.contains("Use Russian if that file gives no clear language"),
        "{text}"
    );
    assert_eq!(state, "queued");
}

async fn start_solo_on_old_qwen(
    core: &Core,
    owner: &mut Client,
    project: &str,
    prompt: Option<&str>,
) -> (Value, Vec<String>) {
    mode(core, project, AdapterAgentMode::Single);
    let program = core.root.path().canonicalize().unwrap().join("bin/qwen");
    fs::write(&program, "").unwrap();
    let (sent, launches) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
            if args == ["--version"] {
                ctx.write_out(b"0.29.8\n").unwrap();
                return;
            }
            sent.send(args).unwrap();
            while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                ctx.next_event(true, BOUND)
            {}
        }),
    );
    let account =
        Account::register(core, owner, "older-qwen", AccountClient::QwenCode, false).await;
    let mut start = json!({
        "project_id":project, "role":{"key":"agent","title":"Agent"}, "client":"qwen_code",
        "account_id":account.id, "cwd":{"kind":"project"}
    });
    if let Some(prompt) = prompt {
        start["prompt"] = json!(prompt);
    }
    let response = owner.mutation("agent.start", start, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    assert_eq!(started["role"]["control"]["set"], "agent");
    let args = launches.recv_timeout(BOUND).unwrap();
    assert!(
        !args
            .iter()
            .any(|arg| arg.starts_with("--append-system-prompt="))
    );
    (started, args)
}

async fn assert_solo_has_no_mail(core: &Core, owner: &mut Client, project: &str, started: &Value) {
    let role = started["role"]["id"].as_str().unwrap();
    let letters: i64 = core
        .db()
        .query_row(
            "SELECT count(*) FROM messages WHERE to_role_id = ?1",
            [role],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(letters, 0);
    let listed = owner
        .req("terminal.list", json!({"project_id":project}))
        .await;
    let tab = ok(&listed)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|terminal| terminal["id"] == started["terminal"]["id"])
        .unwrap();
    assert!(tab.get("unread_mail").is_none(), "{tab}");
    assert!(tab.get("unread_mail_count").is_none(), "{tab}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_qwen_gives_a_solo_agent_the_language_in_its_first_prompt() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("solo");
    seed(&core, json!({"document_language":"ru"}));
    let words = "Прочитай план \"как есть\".\nСохрани цитату.";
    let (started, args) = start_solo_on_old_qwen(&core, &mut owner, &project, Some(words)).await;
    let prompt = args
        .iter()
        .find_map(|arg| arg.strip_prefix("--prompt-interactive="))
        .unwrap();
    assert!(
        prompt.contains("Use Russian if that file gives no clear language"),
        "{prompt}"
    );
    assert!(prompt.ends_with(&format!("\n\n{words}")), "{prompt}");
    let terminal = &started["terminal"];
    assert_eq!(
        terminal["agent"]["document_language_delivery"],
        "first_task"
    );
    let recorded: String = core
        .db()
        .query_row(
            "SELECT json_extract(launch, '$.args') FROM generations WHERE terminal_id = ?1 AND n = 1",
            [terminal["id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    let recorded: Vec<String> = serde_json::from_str(&recorded).unwrap();
    assert!(
        recorded
            .iter()
            .any(|arg| arg == "--prompt-interactive=<prompt>")
    );
    assert_solo_has_no_mail(&core, &mut owner, &project, &started).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_qwen_reports_a_chosen_solo_language_not_sent_when_there_is_no_first_prompt() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("solo");
    seed(
        &core,
        json!({(format!("{project}/project_document_language")):"ru"}),
    );
    let (started, args) = start_solo_on_old_qwen(&core, &mut owner, &project, None).await;
    assert!(
        !args
            .iter()
            .any(|arg| arg.starts_with("--prompt-interactive="))
    );
    assert_eq!(
        started["terminal"]["agent"]["document_language_delivery"],
        "not_sent"
    );
    assert_solo_has_no_mail(&core, &mut owner, &project, &started).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_qwen_shows_no_solo_delivery_when_there_is_no_choice_or_first_prompt() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("solo");
    let (started, args) = start_solo_on_old_qwen(&core, &mut owner, &project, None).await;
    assert!(
        !args
            .iter()
            .any(|arg| arg.starts_with("--prompt-interactive="))
    );
    assert!(
        started["terminal"]["agent"]
            .get("document_language_delivery")
            .is_none()
    );
    assert_solo_has_no_mail(&core, &mut owner, &project, &started).await;
}
