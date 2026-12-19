//! Continue a hand-started conversation through the owner's real start operations.
use super::*;

fn past(core: &Core, home: &std::path::Path, account_id: Option<&str>) -> (Value, PathBuf) {
    let cwd = core.root.path().join("team").canonicalize().unwrap();
    let slug: String = cwd
        .to_str()
        .unwrap()
        .trim_start_matches(r"\\?\")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let id = Uuid::now_v7().to_string();
    let folder = home.join("projects").join(slug);
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join(format!("{id}.jsonl"));
    let prompt = json!({"type":"user","sessionId":id,"cwd":cwd,"timestamp":timestamp(now()),
        "message":{"role":"user","content":"  Continue the build  \nprivate second line"}});
    fs::write(&file, format!("{prompt}\n")).unwrap();
    (
        json!({"client":"claude_code","session_id":id,"account_id":account_id}),
        file,
    )
}

async fn list(owner: &mut Client, project: &str) -> Value {
    let response = owner
        .req(
            "terminal.list",
            json!({"project_id":project,"past_sessions":{"client":"claude_code"}}),
        )
        .await;
    ok(&response)["past_sessions"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn single_terminal_continues_on_the_source_even_when_the_plan_prefers_another_account() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, true).await;
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[Change::SetAgentMode {
            project: &pair.project,
            mode: AdapterAgentMode::Single,
        }])
        .unwrap();
    let (source, file) = past(&core, &pair.first.home, Some(&pair.first.id));
    let sessions = list(&mut owner, &pair.project).await;
    assert_eq!(sessions["plan_account_id"], pair.second.id);
    let first = &sessions["sessions"][0];
    assert_eq!(first["can_move_to_plan"], true);
    assert_eq!(first["title"], "Continue the build");
    assert_eq!(first["account_id"], pair.first.id);
    assert_eq!(first["live"], false);
    let args = json!({"cwd":{"kind":"project","project_id":pair.project},"resume_past":source});
    let response = owner
        .mutation("terminal.create", args.clone(), Uuid::now_v7())
        .await;
    let terminal = &ok(&response)["terminal"];
    let launch = last_launch(&core);
    assert_home(&launch, &pair.first);
    assert_eq!(source["session_id"], launch.session);
    assert_eq!(terminal["agent"]["session_mode"], "resume");
    let roles = owner
        .req("role.list", json!({"project_id":pair.project}))
        .await;
    let role = &ok(&roles)["roles"][0];
    assert_eq!(role["key"], "agent");
    assert_eq!(role["terminal_id"], terminal["id"]);
    assert_eq!(
        list(&mut owner, &pair.project).await["sessions"][0]["live"],
        true
    );
    assert!(
        !pair
            .second
            .home
            .join(file.strip_prefix(&pair.first.home).unwrap())
            .exists()
    );
    let duplicate = owner
        .mutation("terminal.create", args, Uuid::now_v7())
        .await;
    assert_eq!(duplicate["ok"], false);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_claude_source_carries_only_the_chosen_file_into_a_role_start() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, true).await;
    let (source, file) = past(&core, &pair.first.home, Some(&pair.first.id));
    let (_, other) = past(&core, &pair.first.home, Some(&pair.first.id));
    let bytes = fs::read(&file).unwrap();
    let target = |p: &std::path::Path| {
        pair.second
            .home
            .join(p.strip_prefix(&pair.first.home).unwrap())
    };
    let response=owner.mutation("agent.start",json!({
        "project_id":pair.project,"role":{"key":"worker","title":"Worker"},"client":"claude_code",
        "account_id":pair.second.id,"resume_past":source
    }),Uuid::now_v7()).await;
    assert_account(ok(&response), &pair.second);
    let launch = last_launch(&core);
    assert_home(&launch, &pair.second);
    assert_eq!(source["session_id"], launch.session);
    assert!(
        launch
            .args
            .windows(2)
            .any(|pair| pair[0] == "--resume" && pair[1] == launch.session)
    );
    assert_eq!(fs::read(target(&file)).unwrap(), bytes);
    assert_eq!(fs::read(file).unwrap(), bytes);
    assert!(!target(&other).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn team_terminal_resumes_its_adopted_codex_rollout_and_refuses_a_plain_move() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let launches = fake_codex(&core);
    let source = Account::register(&core, &mut owner, "source", AccountClient::Codex, false).await;
    let other = Account::register(&core, &mut owner, "other", AccountClient::Codex, false).await;
    let id = Uuid::now_v7().to_string();
    let dir = source.home.join("sessions/2026/01/02");
    fs::create_dir_all(&dir).unwrap();
    let cwd = core.root.path().join("team").canonicalize().unwrap();
    let meta = json!({"type":"session_meta","payload":{"id":id,"cwd":cwd}});
    fs::write(dir.join(format!("rollout-{id}.jsonl")), format!("{meta}\n")).unwrap();
    let mut args = json!({"cwd":{"kind":"project","project_id":project},"resume_past":{
        "client":"codex","session_id":id,"account_id":source.id}});
    args["target_account_id"] = json!(other.id);
    let refused = owner
        .mutation("terminal.create", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["details"]["reason"], "plain_home");
    args.as_object_mut().unwrap().remove("target_account_id");
    let response = owner
        .mutation("terminal.create", args, Uuid::now_v7())
        .await;
    assert!(ok(&response)["terminal"]["agent"].is_null());
    let launch = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(launch.session, id);
    assert_eq!(
        launch.env.get(OsStr::new("CODEX_HOME")),
        Some(source.home.as_os_str())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unregistered_default_home_never_falls_through_to_another_account() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let home = core.service().platform.paths.home().join(".claude");
    let (source, _) = past(&core, &home, None);
    let sessions = list(&mut owner, &project).await;
    assert_eq!(sessions["sessions"][0]["session_id"], source["session_id"]);
    assert!(sessions["sessions"][0]["account_id"].is_null());
    let response=owner.mutation("agent.start",json!({
        "project_id":project,"role":{"key":"worker","title":"Worker"},"client":"claude_code",
        "resume_past":source
    }),Uuid::now_v7()).await;
    assert_eq!(ok(&response)["terminal"]["agent"]["session_mode"], "resume");
    let launch = last_launch(&core);
    assert_eq!(source["session_id"], launch.session);
    assert!(launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")).is_none());
}
