use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ade_platform::fake::{Event, ProcCtx};
use serde_json::{Value, json};

use super::account_plan::SAFE_CLAUDE_MANAGED_SETTINGS;
use super::{BOUND, Client, Core, FEATURES, ok, read_proof};
use crate::ipc::{Authentication, Features, Local, connection, owner_principal, welcome_with};
use crate::wire::common::{AuthScheme, Principal, PrincipalKind};

const OID: &str = "1234567890123456789012345678901234567890";
const FEATURE: &str = "project_branches";
const READ: &str = "project.branches";
const PREPARE: &str = "project.branch.prepare";

#[derive(Clone)]
enum Remote {
    Names(Vec<String>),
    Partial,
    Refused,
    Silent,
}

#[derive(Default)]
struct GitState {
    remotes: BTreeMap<String, Remote>,
    refs: BTreeMap<String, u64>,
    asked: Vec<String>,
    fetched: Vec<Vec<String>>,
    ssh: Vec<Option<String>>,
    prompts: Vec<bool>,
    fail_fetch: bool,
}

struct Repo {
    core: Core,
    id: String,
    git: Arc<Mutex<GitState>>,
}

impl Repo {
    async fn new() -> Self {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        drop(core.owner().await);
        let id = core.project("team");
        let home = core.root.path().canonicalize().unwrap();
        let project = home.join("team");
        let git = Arc::new(Mutex::new(GitState {
            refs: [("refs/heads/main".to_owned(), 1)].into(),
            ..GitState::default()
        }));
        let observed = git.clone();
        core.machine.register_program(
            home.join("bin/git"),
            Arc::new(move |ctx: ProcCtx, args| {
                let has = |name| args.iter().any(|value| value == name);
                let mut git = observed.lock().unwrap();
                let output = if has("--version") {
                    "git version 2.50.0\n".to_owned()
                } else if has("--show-toplevel") {
                    format!("{}\n", project.display())
                } else if has("--git-common-dir") {
                    format!("{}\n", project.join(".git").display())
                } else if has("for-each-ref") {
                    git.refs
                        .iter()
                        .map(|(name, time)| format!("{name}\0\0{time}\n"))
                        .collect()
                } else if has("ls-remote") || has("fetch") {
                    let env = ctx.environment();
                    let value = |key| env.get(OsStr::new(key)).and_then(OsStr::to_str);
                    git.ssh.push(value("GIT_SSH_COMMAND").map(str::to_owned));
                    git.prompts.push(
                        value("GIT_TERMINAL_PROMPT") != Some("0")
                            || value("GIT_ASKPASS").is_some()
                            || value("SSH_ASKPASS").is_some()
                            || value("SSH_ASKPASS_REQUIRE") != Some("never")
                            || value("GCM_INTERACTIVE") != Some("never")
                            || !has("core.askPass=")
                            || !has("credential.interactive=false"),
                    );
                    if has("fetch") {
                        git.fetched.push(args.clone());
                        if git.fail_fetch {
                            return ctx.exit(128);
                        }
                        let (_, target) = args.last().unwrap().split_once(':').unwrap();
                        git.refs.insert(target.to_owned(), 2);
                        drop(git);
                        return ctx.exit(0);
                    }
                    let name = args.last().unwrap();
                    git.asked.push(name.clone());
                    match git.remotes[name].clone() {
                        Remote::Names(branches) => branches
                            .iter()
                            .map(|branch| format!("{OID}\trefs/heads/{branch}\n"))
                            .collect(),
                        Remote::Partial => format!("{OID}\trefs/heads/visible\ntruncated"),
                        Remote::Refused => return ctx.exit(128),
                        Remote::Silent => {
                            drop(git);
                            while matches!(
                                ctx.next_event(false, Duration::from_secs(10)),
                                Ok(Event::Tick)
                            ) {}
                            return;
                        }
                    }
                } else if has("check-ref-format") {
                    String::new()
                } else if has("remote") && args.last().is_some_and(|value| value == "remote") {
                    git.remotes.keys().map(|name| format!("{name}\n")).collect()
                } else if has("get-url") {
                    if !git.remotes.contains_key("origin") {
                        return ctx.exit(2);
                    }
                    "../origin.git\n".to_owned()
                } else if has("core.sshCommand") {
                    "ssh -F own-settings -i own-key\n".to_owned()
                } else if has("--verify") {
                    let name = args.last().unwrap().trim_end_matches("^{commit}");
                    if !git.refs.contains_key(name) {
                        return ctx.exit(1);
                    }
                    format!("{OID}\n")
                } else {
                    return ctx.exit(1);
                };
                drop(git);
                ctx.write_out(output.as_bytes()).unwrap();
                ctx.exit(0);
            }),
        );
        Self { core, id, git }
    }

    fn remote(&self, name: &str, mode: Remote) {
        self.git
            .lock()
            .unwrap()
            .remotes
            .insert(name.to_owned(), mode);
    }

    async fn window(&self) -> Client {
        let features = [FEATURES, &[FEATURE]].concat();
        let (client, welcome) = self.core.hello(self.core.owner_pid, None, &features).await;
        assert!(
            welcome["features"]
                .as_array()
                .unwrap()
                .contains(&json!(FEATURE))
        );
        client
    }

    async fn list(&self, window: &mut Client, refresh: &str, search: &str) -> Value {
        ok(&window
            .req(
                READ,
                json!({"project_id": self.id, "refresh": refresh, "search": search}),
            )
            .await)
        .clone()
    }

    async fn completed(&self, window: &mut Client) -> Value {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let result = self.list(window, "none", "").await;
                if result["remotes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|row| row["checking"] == false)
                {
                    return result;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap()
    }

    async fn policy(&self, window: &mut Client) -> Value {
        ok(&window
            .req("task.policy.get", json!({"project_id": self.id}))
            .await)["policy"]
            .clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_remote_branches_fetch_one_ref() {
    let repo = Repo::new().await;
    repo.remote("origin", Remote::Names(vec!["release".into()]));
    repo.remote("gitlab", Remote::Names(vec!["release".into()]));
    let mut window = repo.window().await;
    repo.list(&mut window, "open", "").await;
    let ready = repo.completed(&mut window).await;
    let remotes: Vec<_> = ready["branches"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["name"] == "release")
        .map(|row| row["remote"].clone())
        .collect();
    assert_eq!(remotes, [json!("gitlab"), json!("origin")]);
    let picked = window
        .req(
            PREPARE,
            json!({"project_id":repo.id,"name":"release","remote":"gitlab"}),
        )
        .await;
    assert_eq!(ok(&picked)["ref"], "refs/remotes/gitlab/release");
    {
        let git = repo.git.lock().unwrap();
        assert_eq!(git.fetched.len(), 1);
        let args = &git.fetched[0];
        assert_eq!(
            &args[args.len() - 3..],
            [
                "--",
                "gitlab",
                "refs/heads/release:refs/remotes/gitlab/release"
            ]
        );
        for flag in [
            "--no-tags",
            "--no-prune",
            "--no-prune-tags",
            "--refmap=",
            "--no-write-fetch-head",
        ] {
            assert!(args.iter().any(|arg| arg == flag), "{flag}: {args:?}");
        }
        assert!(!git.refs.contains_key("refs/remotes/origin/release"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_target_round_trips_with_its_remote() {
    let repo = Repo::new().await;
    let mut window = repo.window().await;
    let mut policy = repo.policy(&mut window).await;
    policy["target"] = json!({"branch":"release","remote":"gitlab"});
    ok(&window
        .req(
            "task.policy.set",
            json!({"project_id":repo.id,"policy":policy}),
        )
        .await);
    let mut reopened = repo.window().await;
    assert_eq!(repo.policy(&mut reopened).await["target"], policy["target"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn branch_search_reaches_long_names_beyond_the_first_two_hundred() {
    let repo = Repo::new().await;
    let needle = format!("z/{}", "long-branch-name-".repeat(12));
    repo.remote(
        "origin",
        Remote::Names(
            (0..250)
                .map(|n| format!("branch-{n:03}"))
                .chain([needle.clone()])
                .collect(),
        ),
    );
    let mut window = repo.window().await;
    repo.list(&mut window, "open", "").await;
    let ready = repo.completed(&mut window).await;
    assert_eq!(ready["branches"].as_array().unwrap().len(), 200);
    assert_eq!(ready["cut"], true);
    let found = repo.list(&mut window, "none", &needle).await;
    assert_eq!(found["branches"][0]["name"], needle);
    assert_eq!(found["branches"].as_array().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_remote_does_not_hide_local_refs_or_a_remote_that_answered() {
    let repo = Repo::new().await;
    repo.remote("silent", Remote::Silent);
    repo.remote("origin", Remote::Refused);
    repo.remote("gitlab", Remote::Names(vec!["branch".into()]));
    repo.git
        .lock()
        .unwrap()
        .refs
        .insert("refs/remotes/origin/kept".into(), 3);
    let mut window = repo.window().await;
    let first = repo.list(&mut window, "open", "").await;
    assert_eq!(first["branches"][0]["name"], "main");
    assert!(
        first["remotes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["checking"] == true)
    );
    repo.list(&mut window, "open", "").await;
    let done = repo.completed(&mut window).await;
    let reopened = repo.list(&mut window, "open", "").await;
    assert!(
        reopened["remotes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|remote| remote["checking"] == false),
        "a completed refresh is kept through the next open: {reopened}"
    );
    assert_eq!(done["remotes"][0]["answered"], true);
    assert_eq!(done["remotes"][1]["answered"], false);
    assert_eq!(done["remotes"][2]["answered"], false);
    assert!(done["remotes"][2]["asked_at"].as_i64().is_some());
    let names: Vec<_> = done["branches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| &row["name"])
        .collect();
    assert_eq!(names, [&json!("main"), &json!("kept"), &json!("branch")]);
    assert_eq!(repo.git.lock().unwrap().asked.len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_offline_project_keeps_its_local_and_tracking_branches() {
    let repo = Repo::new().await;
    repo.remote("origin", Remote::Refused);
    repo.git
        .lock()
        .unwrap()
        .refs
        .insert("refs/remotes/origin/kept".into(), 3);
    let mut window = repo.window().await;
    repo.list(&mut window, "open", "").await;
    let done = repo.completed(&mut window).await;
    assert_eq!(done["remotes"][0]["answered"], false);
    assert!(done["remotes"][0]["asked_at"].as_i64().is_some());
    let names: Vec<_> = done["branches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| &row["name"])
        .collect();
    assert_eq!(names, [&json!("main"), &json!("kept")]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn git_uses_the_configured_ssh_command_without_password_prompts() {
    let repo = Repo::new().await;
    repo.remote("sign-in", Remote::Refused);
    let mut window = repo.window().await;
    repo.list(&mut window, "open", "").await;
    assert_eq!(
        repo.completed(&mut window).await["remotes"][0]["answered"],
        false
    );
    let git = repo.git.lock().unwrap();
    assert_eq!(
        git.ssh,
        [Some(
            "ssh -F own-settings -i own-key -o BatchMode=yes".into()
        )]
    );
    assert_eq!(git.prompts, [false]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listing_and_fetching_remove_inherited_askpass_programs() {
    let repo = Repo::new().await;
    repo.remote("origin", Remote::Names(vec!["remote-only".into()]));
    let root = repo.core.root.path().canonicalize().unwrap();
    let service = repo.core.service();
    let mut env = service.platform.shells.base_environment(false).unwrap().env;
    env.set("GIT_ASKPASS", "git-askpass-fixture");
    env.set("SSH_ASKPASS", "ssh-askpass-fixture");
    crate::git::refresh_git(
        &service.git,
        &root.join("team"),
        Some(root.join("bin/git")),
        env,
    )
    .unwrap();
    let mut window = repo.window().await;
    repo.list(&mut window, "open", "").await;
    repo.completed(&mut window).await;
    let prepared = window
        .req(
            PREPARE,
            json!({
                "project_id": repo.id, "name": "remote-only", "remote": "origin"
            }),
        )
        .await;
    assert_eq!(ok(&prepared)["ref"], "refs/remotes/origin/remote-only");
    let git = repo.git.lock().unwrap();
    assert_eq!(
        git.prompts,
        [false, false],
        "neither listing nor fetching prompts"
    );
    let ssh = Some("ssh -F own-settings -i own-key -o BatchMode=yes".to_owned());
    assert_eq!(git.ssh, [ssh.clone(), ssh]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_checkout_without_remotes_lists_local_branches() {
    let repo = Repo::new().await;
    let mut window = repo.window().await;
    let read = repo.list(&mut window, "open", "").await;
    assert_eq!(read["remotes"], json!([]));
    assert_eq!(
        read["branches"],
        json!([{"name":"main","remote":null,"last_commit_at":1000,"is_main":true,"on_disk":true,"gone":false}])
    );
    assert!(repo.git.lock().unwrap().asked.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_detached_checkout_lists_local_branches() {
    let repo = Repo::new().await;
    std::fs::write(
        repo.core.root.path().join("team/.git/HEAD"),
        format!("{OID}\n"),
    )
    .unwrap();
    repo.remote("origin", Remote::Names(vec!["remote-only".into()]));
    let mut window = repo.window().await;
    repo.list(&mut window, "open", "").await;
    let done = repo.completed(&mut window).await;
    assert_eq!(done["branches"][0]["name"], "main");
    assert_eq!(done["branches"][0]["on_disk"], true);
    assert_eq!(done["branches"][1]["name"], "remote-only");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preparation_needs_a_complete_answer_to_say_a_remote_branch_is_gone() {
    let repo = Repo::new().await;
    repo.remote("origin", Remote::Partial);
    let mut window = repo.window().await;
    let args = json!({"project_id":repo.id,"name":"unseen","remote":"origin"});
    assert_eq!(
        ok(&window.req(PREPARE, args.clone()).await)["reason"],
        "failed"
    );
    repo.list(&mut window, "open", "").await;
    let partial = repo.completed(&mut window).await;
    assert_eq!(partial["remotes"][0]["cut"], true);
    assert_eq!(partial["cut"], false);
    assert_eq!(
        ok(&window.req(PREPARE, args.clone()).await)["reason"],
        "failed"
    );
    repo.remote("origin", Remote::Names(vec!["visible".into()]));
    repo.list(&mut window, "force", "").await;
    let complete = repo.completed(&mut window).await;
    assert_eq!(complete["remotes"][0]["cut"], false);
    assert_eq!(ok(&window.req(PREPARE, args).await)["reason"], "gone");
    assert!(repo.git.lock().unwrap().fetched.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_preparation_leaves_the_old_target_and_creates_no_tracking_ref() {
    let repo = Repo::new().await;
    repo.remote("gitlab", Remote::Names(vec!["release".into()]));
    let mut window = repo.window().await;
    let old = repo.policy(&mut window).await["target"].clone();
    repo.list(&mut window, "open", "").await;
    repo.completed(&mut window).await;
    repo.git.lock().unwrap().fail_fetch = true;
    let refused = window
        .req(
            PREPARE,
            json!({"project_id":repo.id,"name":"release","remote":"gitlab"}),
        )
        .await;
    assert_eq!(ok(&refused)["reason"], "failed");
    assert_eq!(repo.policy(&mut window).await["target"], old);
    assert!(
        !repo
            .git
            .lock()
            .unwrap()
            .refs
            .contains_key("refs/remotes/gitlab/release")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn branch_catalogue_requires_hello_and_phone_fetch_requires_policy_write() {
    let repo = Repo::new().await;
    let (mut old, _) = repo.core.hello(repo.core.owner_pid, None, FEATURES).await;
    assert_eq!(
        old.req(READ, json!({"project_id":repo.id})).await["error"]["code"],
        "unknown_op"
    );
    let prepare = json!({"project_id": repo.id, "name": "main", "remote": null});
    assert_eq!(
        old.req(PREPARE, prepare.clone()).await["error"]["code"],
        "unknown_op"
    );
    let phone = Principal {
        kind: PrincipalKind::Phone,
        via: AuthScheme::PhoneSession,
        ..owner_principal(AuthScheme::Peer)
    };
    let only_read = welcome_with(
        &repo.core.service(),
        &phone,
        Features::requested(&[FEATURE.into()]),
    );
    assert!(
        only_read
            .grants
            .iter()
            .flat_map(|grant| &grant.ops)
            .any(|op| op == READ)
    );
    assert!(
        !only_read
            .grants
            .iter()
            .flat_map(|grant| &grant.ops)
            .any(|op| op == PREPARE)
    );
    let all = [FEATURES, &[FEATURE]]
        .concat()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let writes = welcome_with(&repo.core.service(), &phone, Features::requested(&all));
    assert!(
        writes
            .grants
            .iter()
            .flat_map(|grant| &grant.ops)
            .any(|op| op == PREPARE)
    );
    let mut owner = repo.core.owner().await;
    owner.listen_on_lan().await;
    let code = ok(&owner.req("lan.pairing_code", json!({})).await)["code"].clone();
    let connect = |auth: Value| {
        let service = repo.core.service();
        async move {
            let (stream, server) = tokio::io::duplex(65_536);
            let mut client = Client { stream, id: 0 };
            tokio::spawn(connection(
                service,
                Local::new(server),
                Authentication::Lan,
                BOUND,
            ));
            client
                .send(&json!({
                    "t": "hello", "protocol": {"versions": [1]},
                    "client": {"name": "branch-phone-fixture", "version": "1"},
                    "features": [FEATURE], "auth": auth
                }))
                .await;
            let welcome = client.read().await;
            assert_eq!(welcome["t"], "welcome", "{welcome}");
            (client, welcome)
        }
    };
    let (mut pairing, _) = connect(json!({"scheme": "phone-pairing"})).await;
    let paired = pairing
        .req(
            "device.pair",
            json!({"name": "Branch phone fixture", "code": code}),
        )
        .await;
    let (mut paired, welcome) = connect(json!({
        "scheme": "phone-session", "proof": ok(&paired)["token"]
    }))
    .await;
    assert_eq!(welcome["principal"]["kind"], "phone");
    assert_eq!(
        repo.list(&mut paired, "none", "").await["branches"][0]["name"],
        "main"
    );
    assert_eq!(
        paired.req(PREPARE, prepare).await["error"]["code"],
        "permission_denied"
    );

    let account = repo.core.account(&mut owner).await;
    let (_, agent) = repo
        .core
        .launch(&mut owner, &repo.id, &account, "worker", "worker")
        .await;
    let (_, agent_welcome) = repo
        .core
        .hello(
            agent.pid,
            Some(json!({"scheme": "role-capability", "proof": read_proof(&agent)})),
            &[FEATURE, "tasks", "control"],
        )
        .await;
    assert_eq!(agent_welcome["principal"]["kind"], "role");
    assert!(
        !agent_welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!(FEATURE))
    );
    for grant in agent_welcome["grants"].as_array().unwrap() {
        for op in grant["ops"].as_array().unwrap() {
            assert!(![READ, PREPARE, "*"].contains(&op.as_str().unwrap()));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_remote_answer_retires_only_the_gone_tracking_branches() {
    let repo = Repo::new().await;
    let refs = {
        let mut git = repo.git.lock().unwrap();
        for (name, time) in [
            ("refs/heads/local-older", 10),
            ("refs/heads/shared", 20),
            ("refs/remotes/origin/shared", 15),
            ("refs/remotes/origin/stale", 6),
            ("refs/remotes/origin/saved", 3),
        ] {
            git.refs.insert(name.into(), time);
        }
        git.refs.clone()
    };
    let mut window = repo.window().await;
    let mut policy = repo.policy(&mut window).await;
    policy["target"] = json!({"branch": "saved", "remote": "origin"});
    ok(&window
        .req(
            "task.policy.set",
            json!({"project_id": repo.id, "policy": policy}),
        )
        .await);
    repo.remote("origin", Remote::Partial);
    repo.list(&mut window, "open", "").await;
    let partial = repo.completed(&mut window).await;
    let branches = |result: Value| result["branches"].as_array().unwrap().clone();
    let partial = branches(partial);
    for branch in ["shared", "stale", "saved"] {
        assert!(
            partial.iter().any(|row| row["name"] == branch
                && row["remote"] == "origin"
                && row["on_disk"] == true
                && row["gone"] == false),
            "partial answer retains origin/{branch}: {partial:?}"
        );
    }
    assert_eq!(partial[1]["name"], "shared");
    assert_eq!(partial[1]["last_commit_at"], 20_000);
    assert_eq!(partial[3]["name"], "local-older");
    assert_eq!(partial[3]["last_commit_at"], 10_000);

    repo.remote("origin", Remote::Names(vec!["visible".into()]));
    repo.list(&mut window, "force", "").await;
    let complete = branches(repo.completed(&mut window).await);
    assert!(
        !complete
            .iter()
            .any(|row| row["remote"] == "origin"
                && (row["name"] == "stale" || row["name"] == "shared")),
        "complete answer hides stale remote branches: {complete:?}"
    );
    assert!(
        complete
            .iter()
            .any(|row| row["name"] == "shared" && row["remote"].is_null() && row["gone"] == false)
    );
    assert!(
        complete.iter().any(|row| row["name"] == "saved"
            && row["remote"] == "origin"
            && row["on_disk"] == true
            && row["gone"] == true),
        "the saved remote target stays listed as gone"
    );
    assert_eq!(repo.git.lock().unwrap().refs, refs);

    policy["target"] = json!({"branch": "deleted-local", "remote": null});
    ok(&window
        .req(
            "task.policy.set",
            json!({"project_id": repo.id, "policy": policy}),
        )
        .await);
    let local = branches(repo.list(&mut window, "none", "").await);
    assert!(
        local.iter().any(|row| row["name"] == "deleted-local"
            && row["remote"].is_null()
            && row["on_disk"] == false
            && row["gone"] == true),
        "the saved local target stays listed as gone"
    );
    let refused = window
        .req(
            PREPARE,
            json!({
                "project_id": repo.id, "name": "deleted-local", "remote": null
            }),
        )
        .await;
    assert_eq!(ok(&refused)["reason"], "gone");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_answer_reaches_only_the_subscribed_window_with_branch_capability() {
    let repo = Repo::new().await;
    repo.remote("origin", Remote::Names(vec!["from-network".into()]));
    let mut window = repo.window().await;
    let mut reader = repo.window().await;
    let (mut old, _) = repo.core.hello(repo.core.owner_pid, None, FEATURES).await;
    let subscription = json!({"topics": ["projects"], "project_id": repo.id, "snapshot": false});
    let sub = ok(&window.req("events.subscribe", subscription.clone()).await)["sub"].clone();
    ok(&old.req("events.subscribe", subscription).await);
    let first = repo.list(&mut reader, "open", "").await;
    assert_eq!(first["remotes"][0]["checking"], true);
    assert_eq!(first["branches"].as_array().unwrap().len(), 1);
    let started = tokio::time::timeout(Duration::from_secs(8), window.read())
        .await
        .expect("the subscribed window receives the first branch refresh event");
    let complete = tokio::time::timeout(Duration::from_secs(8), window.read())
        .await
        .expect("the subscribed window receives the branch refresh result");
    for event in [&started, &complete] {
        assert_eq!(event["sub"], sub);
        assert_eq!(event["name"], "project.branches.updated");
        assert_eq!(event["data"]["project_id"], repo.id);
    }
    assert_eq!(started["data"]["revision"], first["revision"]);
    assert!(complete["data"]["revision"].as_u64().unwrap() > first["revision"].as_u64().unwrap());
    let latest = repo.list(&mut reader, "none", "").await;
    assert_eq!(latest["revision"], complete["data"]["revision"]);
    assert_eq!(latest["branches"][1]["name"], "from-network");
    assert!(
        tokio::time::timeout(Duration::from_millis(200), old.read())
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_git_lists_and_fetches_one_branch_from_a_detached_checkout() {
    let repo = Repo::new().await;
    let root = repo.core.root.path().canonicalize().unwrap();
    let checkout = root.join("team");
    let origin = root.join("origin.git");
    std::fs::create_dir(&origin).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let program = std::env::split_paths(&path)
        .filter(|path| path.is_absolute())
        .map(|path| path.join(format!("git{}", std::env::consts::EXE_SUFFIX)))
        .find(|path| path.is_file())
        .expect("Git on the CI runner's PATH");
    let mut env = ade_platform::Environment::new();
    env.set("PATH", path);
    env.set("HOME", &root);
    env.set("GIT_CONFIG_GLOBAL", root.join("test.gitconfig"));
    env.set("GIT_CONFIG_NOSYSTEM", "1");
    env.set("GIT_ALLOW_PROTOCOL", "file");
    for key in ["SystemRoot", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(key) {
            env.set(key, value);
        }
    }
    let command = move |dir: &Path| {
        let mut command = Command::new(&program);
        command.current_dir(dir).env_clear().envs(env.iter());
        command
    };
    let run = |dir: &Path, args: &[&str]| {
        let output = command(dir).args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    run(&checkout, &["init", "--initial-branch=main"]);
    run(
        &checkout,
        &[
            "-c",
            "user.name=Git Fixture",
            "-c",
            "user.email=git@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "Initial commit",
        ],
    );
    run(&origin, &["init", "--bare", "--initial-branch=main"]);
    run(
        &checkout,
        &[
            "push",
            "../origin.git",
            "main",
            "main:remote-only",
            "main:other",
            "main:refs/tags/fixture",
        ],
    );
    run(&checkout, &["remote", "add", "origin", "../origin.git"]);
    run(
        &checkout,
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    run(
        &checkout,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    run(&checkout, &["checkout", "--detach"]);
    assert_eq!(
        run(&checkout, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
        "HEAD"
    );
    let original = run(&checkout, &["for-each-ref", "--format=%(refname)"]);

    let native_checkout = checkout.clone();
    let command = Arc::new(command);
    let native = command.clone();
    repo.core.machine.register_program(
        root.join("bin/git"),
        Arc::new(move |ctx, args| {
            let output = native(&native_checkout).args(&args).output().unwrap();
            ctx.write_out(&output.stdout).unwrap();
            ctx.exit(u32::try_from(output.status.code().unwrap()).unwrap());
        }),
    );
    let mut window = repo.window().await;
    let local = repo.list(&mut window, "open", "").await;
    assert_eq!(local["branches"][0]["name"], "main");
    assert_eq!(local["branches"][0]["remote"], Value::Null);
    assert_eq!(local["branches"][0]["on_disk"], true);
    assert!(
        !local["branches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["name"] == "HEAD"),
        "symbolic refs are excluded from the local answer"
    );
    let advertised = repo.completed(&mut window).await;
    let branches = advertised["branches"].as_array().unwrap();
    assert!(
        !branches.iter().any(|row| row["name"] == "HEAD"),
        "symbolic refs are excluded"
    );
    for name in ["remote-only", "other"] {
        assert!(
            branches.iter().any(|row| row["name"] == name
                && row["remote"] == "origin"
                && row["on_disk"] == false),
            "listing advertises {name} before fetching"
        );
    }
    let refs = |command: &mut Command| {
        let output = command
            .args(["for-each-ref", "--format=%(refname)"])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(refs(&mut command(&checkout)), original);
    let prepared = window
        .req(
            PREPARE,
            json!({
                "project_id": repo.id, "name": "remote-only", "remote": "origin"
            }),
        )
        .await;
    assert_eq!(ok(&prepared)["ref"], "refs/remotes/origin/remote-only");
    let expected = original
        .lines()
        .chain(["refs/remotes/origin/remote-only"])
        .collect::<std::collections::BTreeSet<_>>();
    let actual = refs(&mut command(&checkout));
    assert_eq!(
        actual.lines().collect::<std::collections::BTreeSet<_>>(),
        expected
    );
    assert!(!checkout.join(".git/FETCH_HEAD").exists());
}
