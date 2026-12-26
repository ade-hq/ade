use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ade_platform::fake::{Event, ProcCtx};
use serde_json::{Value, json};

use super::account_plan::SAFE_CLAUDE_MANAGED_SETTINGS;
use super::{Client, Core, FEATURES, ok};
use crate::ipc::{Features, owner_principal, welcome_with};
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
                let output = if has("--show-toplevel") {
                    format!("{}\n", project.display())
                } else if has("--git-common-dir") {
                    format!("{}\n", project.join(".git").display())
                } else if has("for-each-ref") {
                    git.refs
                        .iter()
                        .map(|(name, time)| format!("{name}\0\0{time}\n"))
                        .collect()
                } else if has("ls-remote") {
                    let name = args.last().unwrap();
                    git.asked.push(name.clone());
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
                } else if has("fetch") {
                    git.fetched.push(args.clone());
                    if git.fail_fetch {
                        return ctx.exit(128);
                    }
                    let (_, target) = args.last().unwrap().split_once(':').unwrap();
                    git.refs.insert(target.to_owned(), 2);
                    String::new()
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
}
