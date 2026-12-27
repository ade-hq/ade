use std::{ffi::OsStr, net::Ipv4Addr, sync::mpsc::sync_channel, thread};

use ade_platform::{
    CoreLifetime, Paths, Platform, TraceEvent, TraceSink,
    fake::{self, FakeConfig, ProcCtx},
};
use serde_json::Value;

use super::*;
use crate::{
    store::{Change, ProjectRecord},
    supervisor::{Options, dispatch_tests::FixtureShells, run_service},
    tasks::tests::Running,
    wire::{
        events::SubscriptionData,
        projects::{ProjectOrigin, ProjectState},
        tasks::{TaskRef, TaskStatus, TaskSubjectRef},
    },
};
use rusqlite::params;

mod event_wait;
mod poll_close;
mod stalls;
mod steps;

pub(crate) const REPOSITORY: &str = "ade-hq/ade";
const PROJECT: &str = "0194abde-d200-7000-8000-000000000001";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const FAKE_AUTH: &str = "ade-ci-fixture-auth-value";
const BOUND: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Traces(Mutex<Vec<TraceEvent>>);

impl TraceSink for Traces {
    fn event(&self, event: &TraceEvent) {
        self.0.lock().unwrap().push(event.clone());
    }
}

pub(crate) struct FakeGh {
    pub(crate) platform: Platform,
    trace: Arc<Traces>,
    answers: Arc<Mutex<HashMap<String, String>>>,
    /// Every endpoint that was asked for, answered or not.
    asked: Arc<Mutex<Vec<String>>>,
    /// None: the project has no origin.
    origin: Arc<Mutex<Option<String>>>,
    controller: Arc<dyn CoreLifetime>,
    _root: tempfile::TempDir,
}

impl FakeGh {
    pub(crate) fn new(answers: impl IntoIterator<Item = (String, String)>) -> Self {
        Self::with_git(answers, |_| {})
    }

    fn with_git(
        answers: impl IntoIterator<Item = (String, String)>,
        before_git: impl Fn(&[String]) + Send + Sync + 'static,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let trace = Arc::new(Traces::default());
        let mut config = FakeConfig::new(root.path());
        config.trace_sinks.push(trace.clone());
        let (mut platform, machine) = fake::platform(config).unwrap();
        std::fs::create_dir_all(platform.paths.home()).unwrap();
        let bin = root.path().canonicalize().unwrap();
        let git = bin.join("git-fixture");
        let checkout = platform.paths.home().to_path_buf();
        let origin = Arc::new(Mutex::new(Some(format!(
            "https://github.com/{REPOSITORY}.git"
        ))));
        let remote = origin.clone();
        machine.register_program(
            &git,
            Arc::new(move |ctx: ProcCtx, args| {
                before_git(&args);
                let output = match args.last().map(String::as_str) {
                    Some("--version") => "git version 2.49.0\n".into(),
                    Some("--show-toplevel" | "--git-common-dir") => {
                        format!("{}\n", checkout.display())
                    }
                    Some("origin") if remote.lock().unwrap().is_some() => {
                        format!("{}\n", remote.lock().unwrap().as_ref().unwrap())
                    }
                    _ => {
                        ctx.exit(2);
                        return;
                    }
                };
                ctx.write_out(output.as_bytes()).unwrap();
                ctx.exit(0);
            }),
        );
        let mut env = platform.shells.base_environment(false).unwrap().env;
        env.set("PATH", bin.as_os_str());
        env.set("GH_DEBUG", "api");
        env.set("DEBUG", "yes");
        env.set("GH_FORCE_TTY", "yes");
        platform.shells = Arc::new(FixtureShells {
            delegate: platform.shells,
            git: Some((git, env)),
            refresh_pause: None,
        });
        let answers = Arc::new(Mutex::new(answers.into_iter().collect::<HashMap<_, _>>()));
        let replies = answers.clone();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let requests = asked.clone();
        machine.register_program(
            bin.join("gh"),
            Arc::new(move |ctx: ProcCtx, args| {
                let vars = ctx.environment();
                assert!(
                    ["GH_DEBUG", "DEBUG", "GH_FORCE_TTY"]
                        .iter()
                        .all(|name| vars.get(OsStr::new(name)).is_none())
                );
                assert_eq!(
                    vars.get(OsStr::new("GH_PROMPT_DISABLED")),
                    Some(OsStr::new("1"))
                );
                if args == ["auth", "token", "--hostname", "github.com"] {
                    ctx.write_out(FAKE_AUTH.as_bytes()).unwrap();
                    ctx.exit(0);
                    return;
                }
                assert!(vars.get(OsStr::new("GH_TOKEN")) == Some(OsStr::new(FAKE_AUTH)));
                assert!(args.iter().all(|arg| !arg.contains(FAKE_AUTH)));
                let endpoint = args.iter().find(|arg| arg.starts_with("repos/")).unwrap();
                requests.lock().unwrap().push(endpoint.clone());
                if endpoint.contains("/check-runs") {
                    assert_eq!(endpoint, &checks_endpoint());
                    assert!(args.iter().any(|arg| arg == "--paginate"));
                    assert!(args.iter().any(|arg| arg == "--slurp"));
                }
                if endpoint.ends_with("/actions/runs") {
                    assert!(args.iter().any(|arg| arg == "branch=main"));
                    assert!(args.iter().any(|arg| arg == "per_page=30"));
                }
                if let Some(answer) = replies.lock().unwrap().get(endpoint) {
                    ctx.write_out(answer.as_bytes()).unwrap();
                    ctx.exit(0);
                } else {
                    ctx.exit(1);
                }
            }),
        );
        Self {
            platform,
            trace,
            answers,
            asked,
            origin,
            controller: machine.another_instance().lifetime,
            _root: root,
        }
    }
}

fn checks_endpoint() -> String {
    format!("repos/{REPOSITORY}/commits/{HEAD}/check-runs?filter=all&per_page=100")
}

fn gate() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/ci_receipts/gate.json"
    ))
    .unwrap()
}

fn required() -> TaskCiChecks {
    serde_json::from_value(json!({
        "mode": "required",
        "required": [{
            "check": "gate", "workflow": ".github/workflows/gate.yml",
            "events": ["push"], "refs": ["main", "full/*"],
            "runner": { "hosted": true, "labels": ["ubuntu-24.04"] }
        }]
    }))
    .unwrap()
}

fn api_fixture(rows: &[Value]) -> Vec<(String, String)> {
    let pages = if rows.is_empty() {
        vec![json!({"check_runs":[]})]
    } else {
        rows.iter()
            .map(|row| json!({"check_runs":[row["check"]]}))
            .collect()
    };
    let mut answers = vec![(checks_endpoint(), json!(pages).to_string())];
    for row in rows {
        if !row["job"].is_null() {
            answers.push((
                format!("repos/{REPOSITORY}/actions/jobs/{}", row["check"]["id"]),
                row["job"].to_string(),
            ));
        }
        if !row["run"].is_null() {
            answers.push((
                format!("repos/{REPOSITORY}/actions/runs/{}", row["run"]["id"]),
                row["run"].to_string(),
            ));
        }
    }
    answers
}

fn fetch(fixture: &FakeGh, policy: &TaskCiChecks) -> Result<Vec<CiEvidence>, ()> {
    let gh = Gh::connect(&fixture.platform).unwrap();
    read(&gh, REPOSITORY, PROJECT, HEAD, policy, now(), &[])
}

fn decide(rows: &[Value], policy: &TaskCiChecks) -> CiResult {
    assess(
        HEAD,
        policy,
        &fetch(&FakeGh::new(api_fixture(rows)), policy).unwrap(),
    )
}

fn change(pointer: &str, value: Value) -> Value {
    let mut row = gate();
    *row.pointer_mut(pointer).unwrap() = value;
    row
}

#[test]
fn merge_guard_fixture_verdicts() {
    let policy = required();
    // Inputs in scripts/merge-guard.fixture.mjs, with the job and run ids and
    // attempt fields checked by the receipt reader.
    let mut self_hosted = change("/job/labels", json!(["self-hosted", "linux"]));
    self_hosted["job"]["runner_name"] = json!("own-runner-1");
    self_hosted["job"]["runner_group_name"] = json!("Default");
    let mut fork_pr = change("/run/event", json!("pull_request"));
    fork_pr["run"]["head_repository"]["full_name"] = json!("someone/ade");
    let quick_only = [
        change("/check/name", json!("quick")),
        change("/check/name", json!("Check")),
    ];
    for (name, rows, state, refused) in [
        ("full push", vec![gate()], State::Passed, None),
        (
            "main push",
            vec![change("/run/head_branch", json!("main"))],
            State::Passed,
            None,
        ),
        (
            "manual",
            vec![change("/run/event", json!("workflow_dispatch"))],
            State::Failed,
            Some(Refused::Event),
        ),
        (
            "other branch",
            vec![change("/run/head_branch", json!("DXVSI/task"))],
            State::Failed,
            Some(Refused::Ref),
        ),
        (
            "self-hosted",
            vec![self_hosted],
            State::Failed,
            Some(Refused::Runner),
        ),
        ("fork pull request", vec![fork_pr], State::Missing, None),
        (
            "other repository",
            vec![change(
                "/run/head_repository/full_name",
                json!("someone/ade"),
            )],
            State::Failed,
            Some(Refused::Repository),
        ),
        (
            "other workflow",
            vec![change("/run/path", json!(".github/workflows/other.yml"))],
            State::Failed,
            Some(Refused::Workflow),
        ),
        ("quick only", quick_only.to_vec(), State::Missing, None),
    ] {
        let result = decide(&rows, &policy);
        assert_eq!(result.state, state, "{name}");
        assert_eq!(
            result.receipts.first().and_then(|r| r.refused),
            refused,
            "{name}"
        );
    }
}

#[test]
fn all_refusal_reasons_and_malformed_action_links() {
    let policy = required();
    for (pointer, value, refused) in [
        ("/check/conclusion", json!("failure"), Refused::Conclusion),
        ("/check/head_sha", json!(OTHER), Refused::Conclusion),
        ("/check/app/slug", json!("external-ci"), Refused::App),
        ("/job/run_id", Value::Null, Refused::Malformed),
        ("/job/run_attempt", Value::Null, Refused::Malformed),
        ("/job/id", json!(99), Refused::Malformed),
        ("/run/head_sha", json!(OTHER), Refused::RunHead),
        (
            "/run/head_repository/full_name",
            json!("fork/ade"),
            Refused::Repository,
        ),
        (
            "/run/path",
            json!(".github/workflows/extra.yml"),
            Refused::Workflow,
        ),
        ("/run/event", json!("schedule"), Refused::Event),
        ("/run/head_branch", json!("topic"), Refused::Ref),
        ("/job/runner_name", json!("GitHub Actions"), Refused::Runner),
        ("/job/runner_group_name", json!("Default"), Refused::Runner),
        (
            "/job/labels",
            json!(["ubuntu-24.04", "extra"]),
            Refused::Runner,
        ),
    ] {
        let result = decide(&[change(pointer, value)], &policy);
        assert_eq!(result.state, State::Failed, "{pointer}");
        let receipt = &result.receipts[0];
        assert!(!receipt.accepted, "{pointer}");
        assert_eq!(receipt.refused, Some(refused), "{pointer}");
    }
}

fn rerun(id: u64, run_id: u64, attempt: u64, event: &str) -> Value {
    let mut row = gate();
    row["check"]["id"] = json!(id);
    row["job"]["id"] = json!(id);
    row["job"]["run_id"] = json!(run_id);
    row["job"]["run_attempt"] = json!(attempt);
    row["run"]["id"] = json!(run_id);
    row["run"]["run_attempt"] = json!(attempt);
    row["run"]["event"] = json!(event);
    row
}

#[test]
fn paginates_skips_newer_pull_request_and_uses_the_job_attempt() {
    let policy = required();
    let mut first = gate();
    first["check"]["conclusion"] = json!("failure");
    let second = rerun(2, 5, 2, "push");
    let pr = rerun(3, 6, 1, "pull_request");
    let fixture = FakeGh::new(api_fixture(&[first.clone(), second.clone(), pr]));
    let mut receipts = fetch(&fixture, &policy).unwrap();
    link_receipts(HEAD, &policy, &mut receipts);
    assert_eq!(
        receipts.iter().map(|r| r.check_id).collect::<Vec<_>>(),
        [3, 2, 1]
    );
    let [_, latest, old] = &receipts[..] else {
        panic!("expected three receipts");
    };
    assert_eq!(latest.run.as_ref().unwrap().attempt, 2);
    assert_eq!(old.run.as_ref().unwrap().attempt, 1);
    assert_eq!(old.superseded_by.as_ref(), Some(&latest.id));
    assert!(!old.accepted);
    assert!(latest.accepted);
    assert!(later_than(old, latest));
    assert_eq!(assess(HEAD, &policy, &receipts).receipts[0].check_id, 2);

    let manual = rerun(4, 7, 1, "workflow_dispatch");
    let result = decide(&[first, second, manual], &policy);
    assert_eq!(result.receipts[0].check_id, 4);
    assert_eq!(result.receipts[0].refused, Some(Refused::Event));
}

#[test]
fn missing_running_and_policy_modes() {
    let policy = required();
    assert_eq!(decide(&[], &policy).state, State::Missing);
    let mut queued = change("/check/status", json!("queued"));
    queued["check"]["conclusion"] = Value::Null;
    let result = decide(&[queued], &policy);
    assert_eq!(result.state, State::Running);
    assert_eq!(result.receipts[0].refused, None);

    let check = |id: u64, name: &str, conclusion: &str| {
        json!({"check": {
            "id": id, "name": name, "conclusion": conclusion, "status": "completed", "head_sha": HEAD,
            "app": {"slug":"external-ci"}
        }})
    };
    let skip = check(2, "skip", "skipped");
    let neutral = check(3, "neutral", "neutral");
    assert_eq!(
        decide(&[gate(), skip.clone(), neutral.clone()], &TaskCiChecks::All).state,
        State::Passed
    );
    assert_eq!(
        decide(&[skip, neutral], &TaskCiChecks::All).state,
        State::Failed
    );
    let failure = check(4, "other", "failure");
    assert_eq!(
        decide(&[gate(), failure], &TaskCiChecks::All).state,
        State::Failed
    );
    assert_eq!(assess(HEAD, &TaskCiChecks::None, &[]).state, State::None);
}

#[test]
fn unreadable_answers_leave_receipts_alone_and_third_failure_is_unavailable() {
    let policy = required();
    let target = Target::new(PROJECT, HEAD, TaskWaitForChecks::Merge);
    let reader = Reader::default();
    let saved = fetch(&FakeGh::new(api_fixture(&[gate()])), &policy).unwrap();
    assert_eq!(
        reader
            .observe(
                &target,
                &policy,
                Some((State::Passed, HashSet::from([1]))),
                &CiResult::without_receipts(State::Missing),
                true,
            )
            .0,
        State::Passed
    );
    let malformed = FakeGh::new([(checks_endpoint(), "[{\"check_runs\":[]}, null]".to_string())]);
    for state in [State::Passed, State::Passed, State::Unavailable] {
        assert!(fetch(&malformed, &policy).is_err());
        assert_eq!(
            reader
                .observe(&target, &policy, None, &assess(HEAD, &policy, &saved), true)
                .0,
            state
        );
    }
    assert_eq!(assess(HEAD, &policy, &saved).state, State::Passed);
    assert_eq!(
        reader
            .observe(
                &target,
                &policy,
                Some((State::Passed, HashSet::from([1]))),
                &assess(HEAD, &policy, &saved),
                true,
            )
            .0,
        State::Passed
    );
}

#[test]
fn authentication_value_is_absent_from_trace_and_receipts() {
    let policy = required();
    let fixture = FakeGh::new(api_fixture(&[gate()]));
    let receipts = fetch(&fixture, &policy).unwrap();
    assert!(
        !serde_json::to_string(&receipts)
            .unwrap()
            .contains(FAKE_AUTH)
    );
    assert!(!format!("{:?}", fixture.trace.0.lock().unwrap()).contains(FAKE_AUTH));

    let reflected = change("/job/runner_name", json!(FAKE_AUTH));
    assert!(fetch(&FakeGh::new(api_fixture(&[reflected])), &policy).is_err());
}

fn task_policy(checks: TaskCiChecks) -> TaskPolicy {
    serde_json::from_value(json!({
        "prefix":"CASE", "target": {"branch":"main","remote":"origin"},
        "independence":"role", "max_review_rounds":2, "handin":{"pushed":false,"ci":{"mode":"none"}},
        "ci":checks, "refuse_attribution":false, "require_files_named":false
    })).unwrap()
}

fn seed_project(store: &mut Store, paths: &dyn Paths, policy: &TaskPolicy) {
    let now = now();
    let path = paths.home();
    let canonical = paths.canonicalize(path).unwrap();
    let file = paths.file_id(path).unwrap();
    let project = ProjectRecord {
        id: PROJECT.into(),
        key: "fixture".into(),
        name: "Fixture".into(),
        path: path.to_string_lossy().into_owned(),
        canonical_path: canonical.clone(),
        file_id: file.clone(),
        common_dir: canonical,
        common_dir_file_id: file,
        default_branch: Some("main".into()),
        state: ProjectState::Ok,
        origin: ProjectOrigin::Local,
        added_at: now,
        updated_at: now,
        removed_at: None,
    };
    store.apply(&[Change::PutProject(&project)]).unwrap();
    store.put_task_policy(PROJECT, policy).unwrap();
}

fn seed_task(store: &mut Store, paths: &dyn Paths, policy: &TaskPolicy) -> String {
    seed_project(store, paths, policy);
    let now = now();
    let created = crate::tasks::record::create(
        store,
        &Caller::Owner,
        policy,
        &serde_json::from_value(
            json!({"project_id":PROJECT,"title":"Receipt test","kind":"routine"}),
        )
        .unwrap(),
        now,
    )
    .unwrap();
    let task_id = created.record.summary.id.clone();
    store
        .apply(&[Change::InsertTask(
            &created.record,
            created.next,
            &created.journal,
        )])
        .unwrap();

    let db = rusqlite::Connection::open(paths.dirs().state.join("ade.sqlite3")).unwrap();
    db.execute(
        "UPDATE tasks SET head = ?2 WHERE id = ?1",
        params![task_id, HEAD],
    )
    .unwrap();
    db.execute(
        "INSERT INTO task_assignments (id, task_id, session, purpose, attempt, by_actor, started_at)
         VALUES (?1, ?2, 'lead-fixture', 'lead', 1, ?3, ?4)",
        params![Uuid::now_v7().to_string(), task_id, json!({"kind":"core"}).to_string(), now],
    ).unwrap();
    assert_eq!(
        store.ci_open_heads().unwrap(),
        [(PROJECT.into(), HEAD.into())]
    );
    task_id
}

#[test]
fn persists_attempts_journals_final_results_and_waits_for_the_requested_attempt() {
    let mut first = gate();
    first["check"]["conclusion"] = json!("failure");
    let second = rerun(2, 5, 2, "push");
    let fixture = FakeGh::new(api_fixture(&[first, second]));
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    let policy = task_policy(required());
    let task_id = seed_task(&mut store, paths, &policy);
    let now = now();

    let mut attempts = fetch(&fixture, &policy.ci).unwrap();
    let (failed, events) = store
        .save_ci(
            PROJECT,
            HEAD,
            &policy.ci,
            &mut attempts[1..],
            now,
            Some(State::Missing),
        )
        .unwrap();
    assert_eq!(failed.state, State::Failed);
    assert!(events.iter().any(|event| matches!(event, SubscriptionData::MailUpdated(mail)
        if mail.message.notice.as_ref().is_some_and(|notice| notice.result.as_deref() == Some("failed")))));
    let old = failed.receipts[0].clone();
    let mut condition = Condition {
        index: 0,
        target: Target::new(PROJECT, HEAD, TaskWaitForChecks::Merge),
        newer: Some(old.clone()),
        attempt: Some(TaskWaitForAttempt {
            run_id: 5,
            attempt: 2,
        }),
    };
    let reader = Reader::default();
    assert!(condition.result(&store, &reader).unwrap().is_none());

    let (passed, events) = store
        .save_ci(
            PROJECT,
            HEAD,
            &policy.ci,
            &mut attempts,
            now + 1,
            Some(State::Failed),
        )
        .unwrap();
    assert_eq!(passed.state, State::Passed);
    assert!(events.iter().any(|event| matches!(event, SubscriptionData::MailUpdated(mail)
        if mail.message.notice.as_ref().is_some_and(|notice| notice.result.as_deref() == Some("passed")
            && notice.subject == Some(TaskSubjectRef::Commit { head:HEAD.into() })))));
    assert_eq!(
        store
            .task(&TaskRef::Id { task_id })
            .unwrap()
            .unwrap()
            .summary
            .ci,
        State::Passed
    );
    let history = store.ci_history(PROJECT, HEAD).unwrap();
    assert_eq!(history[1].id, old.id);
    assert_eq!(history[1].superseded_by.as_ref(), Some(&history[0].id));
    assert_eq!(history[1].refused, Some(Refused::Conclusion));
    assert_eq!(
        condition
            .result(&store, &reader)
            .unwrap()
            .unwrap()
            .ci
            .unwrap()
            .state,
        EventWaitResultMetItemCiState::Passed
    );

    condition.newer = None;
    condition.attempt = Some(TaskWaitForAttempt {
        run_id: 5,
        attempt: 1,
    });
    assert_eq!(
        condition
            .result(&store, &reader)
            .unwrap()
            .unwrap()
            .ci
            .unwrap()
            .state,
        EventWaitResultMetItemCiState::Failed
    );
    let (_, repeat) = store
        .save_ci(
            PROJECT,
            HEAD,
            &policy.ci,
            &mut attempts,
            now + 2,
            Some(State::Passed),
        )
        .unwrap();
    assert!(repeat.is_empty());
}

fn workflow_job(id: u64, run: u64, attempt: u64, name: &str, conclusion: &str) -> Value {
    let mut row = rerun(id, run, attempt, "push");
    row["check"]["name"] = json!(name);
    row["check"]["conclusion"] = json!(conclusion);
    row
}

#[test]
fn newer_than_waits_through_a_two_check_rerun() {
    let both = TaskCiChecks::Required {
        required: ["unit", "gate"]
            .into_iter()
            .map(|check| serde_json::from_value(json!({"check": check})).unwrap())
            .collect(),
    };
    for checks in [TaskCiChecks::All, both] {
        let fixture = FakeGh::new([]);
        let paths = fixture.platform.paths.as_ref();
        let guard = fixture.platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &guard).unwrap();
        seed_project(&mut store, paths, &task_policy(checks.clone()));
        let failed_unit = workflow_job(1, 5, 1, "unit", "failure");
        let failed_gate = workflow_job(2, 5, 1, "gate", "failure");
        let first = [failed_unit, failed_gate];
        let save = |store: &mut Store, rows: &[Value]| {
            let reading = FakeGh::new(api_fixture(rows));
            let mut receipts = fetch(&reading, &checks).unwrap();
            store
                .save_ci(PROJECT, HEAD, &checks, &mut receipts, now(), None)
                .unwrap()
                .0
        };
        let initial = save(&mut store, &first);
        let old = initial.receipts.iter().find(|r| r.check == "unit").unwrap();
        let reader = Reader::default();
        let condition = Condition {
            index: 0,
            target: Target::new(PROJECT, HEAD, TaskWaitForChecks::Merge),
            newer: Some(old.clone()),
            attempt: None,
        };
        assert!(condition.result(&store, &reader).unwrap().is_none());

        let mut unit = workflow_job(3, 5, 2, "unit", "success");
        unit["run"]["status"] = json!("in_progress");
        let mut running = unit.clone();
        running["check"]["status"] = json!("in_progress");
        running["check"]["conclusion"] = Value::Null;
        let mut rows = first.to_vec();
        rows.push(running);
        save(&mut store, &rows);
        assert!(condition.result(&store, &reader).unwrap().is_none());

        rows[2] = unit;
        save(&mut store, &rows);
        assert!(condition.result(&store, &reader).unwrap().is_none());

        rows.push(workflow_job(4, 5, 2, "gate", "success"));
        save(&mut store, &rows);
        assert_eq!(
            condition
                .result(&store, &reader)
                .unwrap()
                .unwrap()
                .ci
                .unwrap()
                .state,
            EventWaitResultMetItemCiState::Passed
        );
    }
}

#[test]
fn failure_notice_uses_the_failing_check_once_per_attempt() {
    let checks = TaskCiChecks::All;
    let fixture = FakeGh::new([]);
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    seed_task(&mut store, paths, &task_policy(checks.clone()));
    let save = |store: &mut Store, rows: &[Value]| {
        let fixture = FakeGh::new(api_fixture(rows));
        let mut evidence = fetch(&fixture, &checks).unwrap();
        let (_, events) = store
            .save_ci(
                PROJECT,
                HEAD,
                &checks,
                &mut evidence,
                now(),
                Some(State::Failed),
            )
            .unwrap();
        let notices = events
            .into_iter()
            .filter_map(|event| match event {
                SubscriptionData::MailUpdated(mail) => mail.message.notice,
                _ => None,
            })
            .collect::<Vec<_>>();
        (notices, evidence)
    };
    let mut rows = vec![
        workflow_job(1, 5, 1, "unit", "failure"),
        workflow_job(2, 5, 1, "deploy", "skipped"),
    ];
    let (notices, receipts) = save(&mut store, &rows);
    let [notice] = notices.as_slice() else {
        panic!("expected one failure notice");
    };
    assert_eq!(notice.result.as_deref(), Some("failed"));
    assert_eq!(notice.receipt_id.as_ref(), Some(&receipts[1].id));
    rows.push(workflow_job(3, 5, 1, "gate", "failure"));
    assert!(save(&mut store, &rows).0.is_empty());
    rows.push(workflow_job(4, 5, 2, "gate", "failure"));
    let (notices, receipts) = save(&mut store, &rows);
    let [notice] = notices.as_slice() else {
        panic!("expected a notice for the second attempt");
    };
    assert_eq!(notice.receipt_id.as_ref(), Some(&receipts[0].id));
}

#[test]
fn all_skips_unfinished_jobs_and_waits_for_workflow_completion() {
    let mut unfinished = change("/check/status", json!("in_progress"));
    unfinished["check"]["conclusion"] = Value::Null;
    unfinished["job"] = Value::Null;
    assert_eq!(
        decide(&[unfinished], &TaskCiChecks::All).state,
        State::Running
    );

    let active = change("/run/status", json!("in_progress"));
    let fixture = FakeGh::new(api_fixture(&[active]));
    let evidence = fetch(&fixture, &TaskCiChecks::All).unwrap();
    assert_eq!(
        assess(HEAD, &TaskCiChecks::All, &evidence).state,
        State::Running
    );

    let completed = FakeGh::new(
        api_fixture(&[gate()])
            .into_iter()
            .filter(|(endpoint, _)| !endpoint.contains("/jobs/")),
    );
    let gh = Gh::connect(&completed.platform).unwrap();
    let evidence = read(
        &gh,
        REPOSITORY,
        PROJECT,
        HEAD,
        &TaskCiChecks::All,
        now(),
        &evidence,
    )
    .unwrap();
    assert_eq!(
        assess(HEAD, &TaskCiChecks::All, &evidence).state,
        State::Passed
    );
}

#[test]
fn attempt_wait_checks_the_named_workflow_only() {
    let checks: TaskCiChecks = serde_json::from_value(json!({
        "mode": "required",
        "required": [
            {"check": "gate", "workflow": ".github/workflows/gate.yml"},
            {"check": "deploy", "workflow": ".github/workflows/gate.yml"},
            {"check": "lint", "workflow": ".github/workflows/lint.yml"}
        ]
    }))
    .unwrap();
    let fixture = FakeGh::new([]);
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    seed_project(&mut store, paths, &task_policy(checks.clone()));
    let mut lint = workflow_job(3, 6, 1, "lint", "failure");
    lint["run"]["path"] = json!(".github/workflows/lint.yml");
    let mut rows = vec![gate(), lint];
    let reader = Reader::default();
    let mut condition = Condition {
        index: 0,
        target: Target::new(PROJECT, HEAD, TaskWaitForChecks::Merge),
        newer: None,
        attempt: Some(TaskWaitForAttempt {
            run_id: 5,
            attempt: 1,
        }),
    };
    let save = |store: &mut Store, rows: &[Value]| {
        let fixture = FakeGh::new(api_fixture(rows));
        let mut receipts = fetch(&fixture, &checks).unwrap();
        store
            .save_ci(PROJECT, HEAD, &checks, &mut receipts, now(), None)
            .unwrap();
    };
    save(&mut store, &rows);
    assert!(condition.result(&store, &reader).unwrap().is_none());
    rows.push(workflow_job(2, 5, 1, "deploy", "success"));
    save(&mut store, &rows);
    let ci = condition
        .result(&store, &reader)
        .unwrap()
        .unwrap()
        .ci
        .unwrap();
    assert_eq!(ci.state, EventWaitResultMetItemCiState::Passed);
    assert_eq!(
        ci.receipts
            .iter()
            .map(|r| r.check.as_str())
            .collect::<Vec<_>>(),
        ["deploy", "gate"]
    );
    condition.attempt.as_mut().unwrap().attempt = 2;
    assert!(condition.result(&store, &reader).unwrap().is_none());
}

#[test]
fn required_attempt_wait_stays_pending_without_receipts_for_the_run() {
    let checks = required();
    let fixture = FakeGh::new(api_fixture(&[gate()]));
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    seed_project(&mut store, paths, &task_policy(checks.clone()));
    let reader = Reader::default();
    let condition = Condition {
        index: 0,
        target: Target::new(PROJECT, HEAD, TaskWaitForChecks::Merge),
        newer: None,
        attempt: Some(TaskWaitForAttempt {
            run_id: 6,
            attempt: 1,
        }),
    };

    assert!(condition.result(&store, &reader).unwrap().is_none());
    let mut receipts = fetch(&fixture, &checks).unwrap();
    store
        .save_ci(PROJECT, HEAD, &checks, &mut receipts, now(), None)
        .unwrap();
    assert!(condition.result(&store, &reader).unwrap().is_none());
    assert_eq!(
        assess(
            HEAD,
            &TaskCiChecks::Required { required: vec![] },
            &receipts
        )
        .state,
        State::Missing
    );
}

#[test]
fn attempt_wait_keeps_name_only_requirements_until_their_checks_appear() {
    let checks: TaskCiChecks = serde_json::from_value(json!({
        "mode": "required",
        "required": [{"check": "unit"}, {"check": "gate"}, {"check": "lint"}]
    }))
    .unwrap();
    let fixture = FakeGh::new([]);
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    seed_project(&mut store, paths, &task_policy(checks.clone()));
    let reader = Reader::default();
    let condition = Condition {
        index: 0,
        target: Target::new(PROJECT, HEAD, TaskWaitForChecks::Merge),
        newer: None,
        attempt: Some(TaskWaitForAttempt {
            run_id: 6,
            attempt: 1,
        }),
    };
    let save = |store: &mut Store, rows: &[Value]| {
        let fixture = FakeGh::new(api_fixture(rows));
        let mut receipts = fetch(&fixture, &checks).unwrap();
        store
            .save_ci(PROJECT, HEAD, &checks, &mut receipts, now(), None)
            .unwrap();
    };
    let mut lint = workflow_job(2, 4, 1, "lint", "failure");
    lint["run"]["path"] = json!(".github/workflows/lint.yml");
    let mut rows = vec![lint, workflow_job(3, 6, 1, "unit", "success")];
    save(&mut store, &rows);
    assert!(condition.result(&store, &reader).unwrap().is_none());

    // A gate from an earlier run of the same workflow confirms the requirement
    // belongs here. Only this run's gate can satisfy it.
    rows.push(gate());
    save(&mut store, &rows);
    assert!(condition.result(&store, &reader).unwrap().is_none());

    rows.push(workflow_job(4, 6, 1, "gate", "success"));
    save(&mut store, &rows);
    let ci = condition
        .result(&store, &reader)
        .unwrap()
        .unwrap()
        .ci
        .unwrap();
    assert_eq!(ci.state, EventWaitResultMetItemCiState::Passed);
    assert_eq!(
        ci.receipts.iter().map(|r| r.check_id).collect::<Vec<_>>(),
        [4, 3]
    );
}

#[test]
fn due_respects_the_failure_window_and_retries_read_errors() {
    let failure = 1000;
    let expires = failure + FAILED_WINDOW.as_millis() as i64;
    for (state, errors, waiting, polled, at, seconds, due) in [
        (State::Passed, 0, false, true, failure, 600, false),
        (State::Passed, 0, true, true, failure, 60, true),
        (State::Passed, 1, false, true, failure, 59, false),
        (State::Passed, 1, false, true, failure, 60, true),
        (State::Passed, 3, false, true, failure, 60, true),
        (State::Passed, 0, false, false, failure, 0, true),
        (State::Failed, 0, false, true, expires - 1, 299, false),
        (State::Failed, 0, false, true, expires - 1, 300, true),
        (State::Failed, 0, false, true, expires, 300, false),
        (State::Failed, 0, true, true, expires, 60, true),
        (State::Failed, 3, false, true, expires, 60, true),
        (State::Running, 0, false, true, failure, 59, false),
        (State::Missing, 0, false, true, failure, 60, true),
    ] {
        let observation = Observation {
            checks: TaskCiChecks::All,
            state,
            read: Instant::now(),
            errors,
            failed_since: Some(failure),
            visible: None,
            polled,
        };
        assert_eq!(
            observation.due(waiting, at, Duration::from_secs(seconds)),
            due,
            "{state:?}, errors={errors}, waiting={waiting}, polled={polled}, at={at}, elapsed={seconds}s"
        );
    }
}

/// The service goes first, as in `tasks::tests::Core`.
struct RunningCore {
    service: Arc<Service>,
    answers: Arc<Mutex<HashMap<String, String>>>,
    asked: Arc<Mutex<Vec<String>>>,
    _running: Running,
    _root: tempfile::TempDir,
}

impl RunningCore {
    fn start(fixture: FakeGh) -> Self {
        let (send, receive) = sync_channel(1);
        let thread = thread::spawn(move || {
            run_service(
                fixture.platform,
                Options::default(),
                crate::ipc::default_limits(),
                Some(vec![Ipv4Addr::LOCALHOST]),
                |service| send.send(service.clone()).unwrap(),
            )
        });
        let core = Self {
            service: receive.recv_timeout(BOUND).unwrap(),
            answers: fixture.answers,
            asked: fixture.asked,
            _running: Running::new(fixture.controller, thread),
            _root: fixture._root,
        };
        let deadline = Instant::now() + BOUND;
        while core.service.store_handle().is_none() {
            assert!(Instant::now() < deadline, "service store never opened");
            thread::sleep(Duration::from_millis(10));
        }
        core
    }
}

#[test]
fn background_newer_than_wait_uses_fresh_run_evidence_with_cached_jobs() {
    let mut rows = vec![
        workflow_job(1, 5, 1, "unit", "failure"),
        workflow_job(2, 5, 1, "gate", "failure"),
    ];
    let core = RunningCore::start(FakeGh::new(api_fixture(&rows)));
    let service = core.service.as_ref();
    let store = service.store_handle().unwrap();
    seed_project(
        &mut store.lock().unwrap(),
        service.platform.paths.as_ref(),
        &task_policy(TaskCiChecks::All),
    );
    let target = Target::new(PROJECT, HEAD, TaskWaitForChecks::Merge);
    let initial = refresh(service, &target, true).unwrap();
    assert_eq!(initial.state, State::Failed);
    let condition = Condition {
        index: 0,
        target: target.clone(),
        newer: initial.receipts.into_iter().find(|r| r.check == "unit"),
        attempt: None,
    };
    assert!(condition.newer.is_some());
    let waited = || {
        condition
            .result(&store.lock().unwrap(), &service.ci_receipts)
            .unwrap()
    };

    let mut unit = workflow_job(3, 5, 2, "unit", "success");
    unit["run"]["status"] = json!("in_progress");
    let mut running = unit.clone();
    running["check"]["status"] = json!("in_progress");
    running["check"]["conclusion"] = Value::Null;
    rows.push(running);
    // This poll can read only the check list. The old jobs still carry the
    // workflow's completed attempt 1, and the running job has no run evidence.
    let listed = checks_endpoint();
    *core.answers.lock().unwrap() = api_fixture(&rows)
        .into_iter()
        .filter(|(endpoint, _)| endpoint == &listed)
        .collect();
    assert_eq!(
        refresh(service, &target, true).unwrap().state,
        State::Failed
    );
    assert!(waited().is_none());

    let poll_with_new_job = |rows: &[Value], new_job| {
        let job_endpoint = format!("repos/{REPOSITORY}/actions/jobs/{new_job}");
        *core.answers.lock().unwrap() = api_fixture(rows)
            .into_iter()
            .filter(|(endpoint, _)| !endpoint.contains("/jobs/") || endpoint == &job_endpoint)
            .collect();
        refresh(service, &target, true).unwrap()
    };
    rows[2] = unit;
    assert_eq!(poll_with_new_job(&rows, 3).state, State::Failed);
    assert!(waited().is_none());
    let saved = store.lock().unwrap().ci_evidence(PROJECT, HEAD).unwrap();
    let old_gate = saved.iter().find(|r| r.check_id == 2).unwrap();
    let workflow = old_gate.workflow.unwrap();
    assert_eq!(old_gate.run.as_ref().unwrap().attempt, 1);
    assert_eq!(workflow.latest_attempt, 2);
    assert!(!workflow.completed);

    rows.push(workflow_job(4, 5, 2, "gate", "success"));
    assert_eq!(poll_with_new_job(&rows, 4).state, State::Passed);
    assert_eq!(
        waited().unwrap().ci.unwrap().state,
        EventWaitResultMetItemCiState::Passed
    );
}

#[test]
fn read_fresh_uses_the_handin_policy_and_fails_closed_on_an_unreadable_answer() {
    let core = RunningCore::start(FakeGh::new(api_fixture(&[gate()])));
    let service = core.service.as_ref();
    let store = service.store_handle().unwrap();
    let mut policy = task_policy(TaskCiChecks::None);
    policy.handin.ci = required();
    seed_project(
        &mut store.lock().unwrap(),
        service.platform.paths.as_ref(),
        &policy,
    );

    assert_eq!(
        read_fresh(service, PROJECT, HEAD, TaskWaitForChecks::Merge).state,
        State::None
    );
    let passed = read_fresh(service, PROJECT, HEAD, TaskWaitForChecks::Handin);
    assert_eq!(passed.state, State::Passed);
    assert_eq!(passed.receipts[0].head, HEAD);

    core.answers.lock().unwrap().remove(&checks_endpoint());
    let unreadable = read_fresh(service, PROJECT, HEAD, TaskWaitForChecks::Handin);
    assert_eq!(unreadable.state, State::Unavailable);
    assert!(unreadable.receipts.is_empty());
    assert_eq!(
        store.lock().unwrap().ci_history(PROJECT, HEAD).unwrap(),
        passed.receipts
    );
}

// --- Status `failed` (tasks.md 2.5, the third rule) ---

fn checks_endpoint_head(head: &str) -> String {
    format!("repos/{REPOSITORY}/commits/{head}/check-runs?filter=all&per_page=100")
}

fn api_fixture_head(rows: &[Value], head: &str) -> Vec<(String, String)> {
    let pages = if rows.is_empty() {
        vec![json!({"check_runs":[]})]
    } else {
        rows.iter()
            .map(|row| json!({"check_runs":[row["check"]]}))
            .collect()
    };
    let mut answers = vec![(checks_endpoint_head(head), json!(pages).to_string())];
    for row in rows {
        if !row["job"].is_null() {
            answers.push((
                format!("repos/{REPOSITORY}/actions/jobs/{}", row["check"]["id"]),
                row["job"].to_string(),
            ));
        }
        if !row["run"].is_null() {
            answers.push((
                format!("repos/{REPOSITORY}/actions/runs/{}", row["run"]["id"]),
                row["run"].to_string(),
            ));
        }
    }
    answers
}

fn save_receipts(store: &mut Store, checks: &TaskCiChecks, head: &str, rows: &[Value]) {
    let fixture = FakeGh::new(api_fixture_head(rows, head));
    let gh = Gh::connect(&fixture.platform).unwrap();
    let mut receipts = read(&gh, REPOSITORY, PROJECT, head, checks, now(), &[]).unwrap();
    store
        .save_ci(PROJECT, head, checks, &mut receipts, now(), None)
        .unwrap();
}

fn failing_gate() -> Value {
    change("/check/conclusion", json!("failure"))
}

fn task_status(store: &Store, task_id: &str) -> TaskStatus {
    store
        .task(&TaskRef::Id {
            task_id: task_id.to_owned(),
        })
        .unwrap()
        .unwrap()
        .summary
        .status
}

fn open_db(paths: &dyn Paths) -> rusqlite::Connection {
    rusqlite::Connection::open(paths.dirs().state.join("ade.sqlite3")).unwrap()
}

/// A lead-held task is `failed` while a required check of its head is red, and
/// the status returns to `waiting` when a rerun of the check passes.
#[test]
fn failed_status_wins_over_waiting_and_clears_when_a_rerun_passes() {
    let checks = required();
    let fixture = FakeGh::new([]);
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    let task_id = seed_task(&mut store, paths, &task_policy(checks.clone()));

    // No receipts yet: the check is missing, not failed.
    assert_eq!(task_status(&store, &task_id), TaskStatus::Waiting);
    save_receipts(&mut store, &checks, HEAD, &[failing_gate()]);
    assert_eq!(task_status(&store, &task_id), TaskStatus::Failed);
    // A rerun of the same check passes: `failed` clears.
    save_receipts(
        &mut store,
        &checks,
        HEAD,
        &[failing_gate(), rerun(2, 5, 2, "push")],
    );
    assert_eq!(task_status(&store, &task_id), TaskStatus::Waiting);
}

/// `failed` clears when the task moves to a new head whose check passes. The
/// new head's receipt is stored directly: the shared gh fixture only answers
/// for HEAD.
#[test]
fn failed_status_clears_when_a_new_head_passes() {
    let checks = required();
    let fixture = FakeGh::new([]);
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    let task_id = seed_task(&mut store, paths, &task_policy(checks.clone()));
    save_receipts(&mut store, &checks, HEAD, &[failing_gate()]);
    assert_eq!(task_status(&store, &task_id), TaskStatus::Failed);

    open_db(paths)
        .execute(
            "UPDATE tasks SET head = ?2 WHERE id = ?1",
            params![task_id, OTHER],
        )
        .unwrap();
    let mut passing: CiEvidence = serde_json::from_value(json!({
        "id": Uuid::now_v7().to_string(),
        "project_id": PROJECT,
        "head": OTHER,
        "check": "gate",
        "check_id": 2,
        "app": "github-actions",
        "status": "completed",
        "conclusion": "success",
        "run": {
            "id": 6, "attempt": 1, "head": OTHER, "repository": REPOSITORY,
            "workflow": ".github/workflows/gate.yml", "event": "push",
            "ref": "full/DXVSI/task",
            "url": format!("https://github.com/{REPOSITORY}/actions/runs/6")
        },
        "runner": {
            "labels": ["ubuntu-24.04"], "group": "GitHub Actions", "name": "GitHub Actions 7"
        },
        "accepted": false,
        "refused": null,
        "superseded_by": null,
        "read_at": timestamp(now())
    }))
    .unwrap();
    store
        .save_ci(
            PROJECT,
            OTHER,
            &checks,
            std::slice::from_mut(&mut passing),
            now(),
            None,
        )
        .unwrap();
    assert_eq!(task_status(&store, &task_id), TaskStatus::Waiting);
}

/// An unanswered owner question and a closed task both outrank `failed`.
#[test]
fn failed_status_loses_to_owner_and_closed() {
    let checks = required();
    let fixture = FakeGh::new([]);
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    let task_id = seed_task(&mut store, paths, &task_policy(checks.clone()));
    save_receipts(&mut store, &checks, HEAD, &[failing_gate()]);
    assert_eq!(task_status(&store, &task_id), TaskStatus::Failed);

    let db = open_db(paths);
    db.execute(
        "INSERT INTO messages (id, project_id, task_id, origin_installation_id, from_actor,
             to_role_id, to_session, kind, text, sent_at, state)
         VALUES ('q1', ?1, ?2, (SELECT id FROM installation WHERE singleton = 1),
             '{\"kind\":\"core\"}', NULL, NULL, 'question', 'A decision is needed', 1, 'queued')",
        params![PROJECT, task_id],
    )
    .unwrap();
    assert_eq!(task_status(&store, &task_id), TaskStatus::Owner);

    db.execute(
        "UPDATE tasks SET state = 'closed', closed_at = 2 WHERE id = ?1",
        [&task_id],
    )
    .unwrap();
    assert_eq!(task_status(&store, &task_id), TaskStatus::Closed);
}

/// Only a `plan` or `lead` holder can be `failed`; a `work` holder is `waiting`
/// or `returned` even while the head's check is red.
#[test]
fn failed_status_needs_a_planning_holder() {
    let checks = required();
    let fixture = FakeGh::new([]);
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    let task_id = seed_task(&mut store, paths, &task_policy(checks.clone()));
    save_receipts(&mut store, &checks, HEAD, &[failing_gate()]);
    assert_eq!(task_status(&store, &task_id), TaskStatus::Failed);

    let db = open_db(paths);
    db.execute(
        "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at, seat)
         VALUES ('worker-role', ?1, 'worker', 'Worker', 'codex', 'never_started', 1, 1, 'worker')",
        [PROJECT],
    )
    .unwrap();
    db.execute(
        "UPDATE task_assignments SET session = NULL, role_id = 'worker-role', purpose = 'work'
         WHERE task_id = ?1",
        [&task_id],
    )
    .unwrap();
    // attempt 1: a work holder is not `failed`.
    assert_eq!(task_status(&store, &task_id), TaskStatus::Waiting);
    // attempt above 1: `returned`, still not `failed`.
    db.execute(
        "UPDATE task_assignments SET attempt = 2 WHERE task_id = ?1",
        [&task_id],
    )
    .unwrap();
    assert_eq!(task_status(&store, &task_id), TaskStatus::Returned);
}

/// Turn the seeded lead session holder into a lead role whose terminal runs, so
/// the task's base status is `working`.
fn running_lead_holder(paths: &dyn Paths, task_id: &str) {
    let db = open_db(paths);
    db.execute(
        "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at, seat)
         VALUES ('lead-role', ?1, 'developer', 'Developer', 'codex', 'running', 1, 1, 'lead')",
        [PROJECT],
    )
    .unwrap();
    db.execute(
        "INSERT INTO terminals (id, project_id, cwd, cwd_canonical, shell_program, shell_args,
             env_names, cols, rows, state, generation, position, created_at, updated_at, role_id)
         SELECT 'lead-terminal', id, path, canonical_path, 'fake', '[]', '[]', 100, 30, 'running', 1, 1, 1, 1, 'lead-role'
         FROM projects WHERE id = ?1",
        [PROJECT],
    )
    .unwrap();
    db.execute(
        "UPDATE task_assignments SET session = NULL, role_id = 'lead-role' WHERE task_id = ?1",
        [task_id],
    )
    .unwrap();
}

/// With a running holder, `failed` wins over `working`, and when the failure
/// clears the status returns to `working` (not `waiting`). Covers both the
/// override and the `holder_working` revert with a running terminal.
#[test]
fn failed_status_wins_over_working_and_back() {
    let checks = required();
    let fixture = FakeGh::new([]);
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    let task_id = seed_task(&mut store, paths, &task_policy(checks.clone()));
    running_lead_holder(paths, &task_id);
    assert_eq!(task_status(&store, &task_id), TaskStatus::Working);

    // A required check fails: `failed` wins over `working`.
    save_receipts(&mut store, &checks, HEAD, &[failing_gate()]);
    assert_eq!(task_status(&store, &task_id), TaskStatus::Failed);

    // The observed overlay clears the failure while the summary still says
    // `failed` (as `Reader::task_state` does): the revert recomputes `working`
    // from the running holder, not `waiting`.
    let mut task = store
        .task(&TaskRef::Id {
            task_id: task_id.clone(),
        })
        .unwrap()
        .unwrap();
    assert_eq!(task.summary.status, TaskStatus::Failed);
    task.summary.ci = State::Passed;
    store.settle_task_status(&mut task.summary).unwrap();
    assert_eq!(task.summary.status, TaskStatus::Working);

    // A passing rerun also returns the stored summary to `working`.
    save_receipts(
        &mut store,
        &checks,
        HEAD,
        &[failing_gate(), rerun(2, 5, 2, "push")],
    );
    assert_eq!(task_status(&store, &task_id), TaskStatus::Working);
}
