use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use serde_json::{Value, json};

use crate::{
    tasks::ci_receipts::tests::{FakeGh, REPOSITORY},
    wire::telemetry::{CiStatus, ProjectCi},
};

use super::*;

const INSTANCE: &str = "https://forge.example.com";
const REPO: &str = "team/repo";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct SecondHost(Arc<AtomicUsize>);

impl HostAdapter for SecondHost {
    fn kind(&self) -> HostKind {
        HostKind("test-forge")
    }

    fn bind(&self, remote: &str, url: &str) -> Option<ProjectBinding> {
        let repository_id = url.strip_prefix(INSTANCE)?.strip_prefix('/')?;
        Some(ProjectBinding {
            kind: self.kind(),
            instance_base: INSTANCE.into(),
            remote: remote.into(),
            repository_id: repository_id.into(),
            account_ref: Some("test-account".into()),
            web_url: url.into(),
        })
    }

    fn capability(&self, _binding: &ProjectBinding, operation: Operation) -> Capability {
        match operation {
            Operation::ListRuns => Capability::Supported,
            _ => Capability::Unsupported,
        }
    }

    fn connect<'a>(
        &self,
        _platform: &'a Platform,
        binding: &ProjectBinding,
    ) -> Result<Box<dyn HostSession + 'a>, HostError> {
        assert_eq!(binding.instance_base, INSTANCE);
        assert_eq!(binding.repository_id, REPO);
        assert_eq!(binding.remote, "upstream");
        assert_eq!(binding.account_ref.as_deref(), Some("test-account"));
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(SecondSession))
    }
}

struct SecondSession;

impl HostSession for SecondSession {
    fn list_runs(&self, binding: &ProjectBinding, branch: &str) -> Result<Vec<HostRun>, HostError> {
        Ok(vec![HostRun {
            id: Some("opaque-run".into()),
            workflow_id: "opaque-workflow".into(),
            created_at: at("2026-03-02T09:51:23Z"),
            summary: CiRun {
                number: 1,
                workflow: binding.repository_id.clone(),
                branch: branch.into(),
                head_sha: HEAD.into(),
                status: CiStatus::Passed,
                started_at: "2026-03-02T09:51:23Z".into(),
                duration_seconds: None,
                manual: false,
                old: false,
                headline: None,
                jobs: None,
            },
        }])
    }

    fn list_jobs(&self, _binding: &ProjectBinding, _run_id: &str) -> Result<Vec<CiJob>, HostError> {
        panic!("the registry dispatched an unsupported read")
    }
}

#[test]
fn registry_routes_each_binding_and_rejects_an_unsupported_operation_before_connecting() {
    let fixture = FakeGh::new([(
        format!("repos/{REPOSITORY}/actions/runs"),
        include_str!("../../tests/fixtures/ci_receipts/overview.json").into(),
    )]);
    let connections = Arc::new(AtomicUsize::new(0));
    let mut hosts = Registry::default();
    hosts
        .adapters
        .push(Box::new(SecondHost(connections.clone())));
    let github_url = format!("https://github.com/{REPOSITORY}.git");
    let github = hosts.bind("origin", Some(&github_url)).unwrap();
    let second_url = format!("{INSTANCE}/{REPO}");
    let binding = hosts.bind("upstream", Some(&second_url)).unwrap();

    let runs = hosts
        .overview(&fixture.platform, &github, vec!["main"])
        .unwrap();
    assert_eq!(runs[0].number, 9);
    assert_eq!(connections.load(Ordering::SeqCst), 0);

    let runs = hosts
        .overview(&fixture.platform, &binding, vec!["trunk"])
        .unwrap();
    assert_eq!(runs[0].workflow, REPO);
    assert_eq!(runs[0].branch, "trunk");
    assert!(runs[0].jobs.is_none());
    assert_eq!(connections.load(Ordering::SeqCst), 1);

    let result = hosts.read_commit_checks(
        &fixture.platform,
        Some(&binding),
        CommitChecks {
            project_id: "test-project",
            head: HEAD,
            policy: &TaskCiChecks::All,
            at: 0,
            cached: &[],
        },
    );
    assert!(matches!(
        result,
        Err(HostError::Unsupported(Operation::ReadCommitChecks))
    ));
    assert_eq!(connections.load(Ordering::SeqCst), 1);
}

const EARLIER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const GATE: u64 = 1;
const NIGHT: u64 = 2;
const PACKAGE: u64 = 3;

fn at(time: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(time).unwrap().to_utc()
}

/// The clock of every case below.
fn now() -> DateTime<Utc> {
    at("2026-03-20T12:00:00Z")
}

/// A run as GitHub lists it, started `hours` before the clock. `result` is a
/// status, or the conclusion of a completed run.
fn run(id: u64, workflow: u64, result: &str, head: &str, hours: i64) -> Value {
    let (status, conclusion) = match result {
        "queued" | "in_progress" => (result, Value::Null),
        _ => ("completed", json!(result)),
    };
    let time = (now() - TimeDelta::hours(hours)).to_rfc3339_opts(SecondsFormat::Secs, true);
    json!({
        "id": id, "workflow_id": workflow, "run_number": id,
        "name": format!("workflow {workflow}"), "event": "push",
        "head_branch": "main", "head_sha": head, "status": status, "conclusion": conclusion,
        "created_at": time, "run_started_at": time, "updated_at": time,
        "repository": {"id": 7}, "head_repository": {"id": 7}
    })
}

fn with(mut run: Value, field: &str, value: Value) -> Value {
    run[field] = value;
    run
}

fn manual(run: Value) -> Value {
    with(run, "event", json!("workflow_dispatch"))
}

fn read(answers: Vec<(String, String)>) -> ProjectCi {
    let fixture = FakeGh::new(answers);
    let gh = test_support::Gh::connect(&fixture.platform).unwrap();
    test_support::read_branches_at(&gh, REPOSITORY, vec!["main"], now())
}

fn runs_answer(body: String) -> Vec<(String, String)> {
    vec![(format!("repos/{REPOSITORY}/actions/runs"), body)]
}

/// Every listed run has a job named after it, so the jobs show which was read.
fn overview(runs: &[Value]) -> Vec<CiRun> {
    let mut answers = runs_answer(json!({ "workflow_runs": runs }).to_string());
    answers.extend(runs.iter().map(|run| {
        let job = json!({
            "name": format!("job of {}", run["id"]), "status": "completed",
            "conclusion": "success", "started_at": null, "completed_at": null
        });
        (
            test_support::jobs_endpoint(REPOSITORY, &run["id"]),
            json!([{ "jobs": [job] }]).to_string(),
        )
    }));
    let ProjectCi::Ready { runs } = read(answers) else {
        panic!("overview unavailable");
    };
    runs
}

#[test]
fn ci_headline_is_the_worst_latest_run_and_its_jobs_are_the_ones_read() {
    let two_weeks = 14 * 24;
    let renamed = with(
        run(2, GATE, "success", HEAD, 1),
        "name",
        json!("Renamed gate"),
    );
    let same_name = with(
        run(2, NIGHT, "success", HEAD, 1),
        "name",
        json!("workflow 1"),
    );
    // Run 1 was repeated after run 2 had started.
    let repeated = with(
        run(1, GATE, "failure", EARLIER, 5),
        "run_started_at",
        json!("2026-03-20T11:30:00Z"),
    );
    for (name, runs, number, same_state) in [
        ("one workflow", vec![run(1, GATE, "success", HEAD, 1)], 1, 0),
        (
            "a green night run after a red gate",
            vec![
                run(2, NIGHT, "success", HEAD, 1),
                run(1, GATE, "failure", HEAD, 2),
            ],
            1,
            0,
        ),
        (
            "a running run after a red one",
            vec![
                run(2, NIGHT, "in_progress", HEAD, 1),
                run(1, GATE, "failure", HEAD, 2),
            ],
            1,
            0,
        ),
        (
            "failed before cancelled",
            vec![
                run(2, NIGHT, "cancelled", HEAD, 1),
                run(1, GATE, "failure", HEAD, 2),
            ],
            1,
            0,
        ),
        (
            "cancelled before running",
            vec![
                run(2, NIGHT, "in_progress", HEAD, 1),
                run(1, GATE, "cancelled", HEAD, 2),
            ],
            1,
            0,
        ),
        (
            "running before queued",
            vec![
                run(2, NIGHT, "queued", HEAD, 1),
                run(1, GATE, "in_progress", HEAD, 2),
            ],
            1,
            0,
        ),
        (
            "queued before passed",
            vec![
                run(2, NIGHT, "success", HEAD, 1),
                run(1, GATE, "queued", HEAD, 2),
            ],
            1,
            0,
        ),
        (
            "skipped only without another state",
            vec![
                run(3, PACKAGE, "neutral", HEAD, 1),
                run(2, NIGHT, "skipped", HEAD, 1),
                run(1, GATE, "success", HEAD, 2),
            ],
            1,
            0,
        ),
        (
            "a newer run of the same workflow",
            vec![
                run(2, GATE, "success", HEAD, 1),
                run(1, GATE, "failure", EARLIER, 2),
            ],
            2,
            0,
        ),
        (
            "a cancelled run after a green one",
            vec![
                run(2, GATE, "cancelled", HEAD, 1),
                run(1, GATE, "success", EARLIER, 2),
            ],
            2,
            0,
        ),
        (
            "a newer run that replaces a cancelled one",
            vec![
                run(2, GATE, "in_progress", HEAD, 1),
                run(1, GATE, "cancelled", EARLIER, 2),
            ],
            2,
            0,
        ),
        (
            "equal states",
            vec![
                run(3, PACKAGE, "failure", HEAD, 1),
                run(2, NIGHT, "success", HEAD, 1),
                run(1, GATE, "failure", HEAD, 2),
            ],
            3,
            1,
        ),
        (
            "equal states created in the same second, the higher number listed later",
            vec![
                run(17, PACKAGE, "success", HEAD, 1),
                run(1688, GATE, "success", HEAD, 1),
            ],
            17,
            1,
        ),
        (
            "the newest commit among runs created in the same second",
            vec![
                run(17, PACKAGE, "success", HEAD, two_weeks + 1),
                run(1688, GATE, "failure", EARLIER, two_weeks + 1),
            ],
            17,
            0,
        ),
        (
            "a red run of the newest commit older than 14 days",
            vec![
                run(2, NIGHT, "success", HEAD, two_weeks + 1),
                run(1, GATE, "failure", HEAD, two_weeks + 2),
            ],
            1,
            0,
        ),
        (
            "a red run of an older commit older than 14 days",
            vec![
                run(2, NIGHT, "success", HEAD, 1),
                run(1, GATE, "failure", EARLIER, two_weeks + 1),
            ],
            2,
            0,
        ),
        (
            "a red run of an older commit exactly 14 days old",
            vec![
                run(2, NIGHT, "success", HEAD, 1),
                run(1, GATE, "failure", EARLIER, two_weeks),
            ],
            1,
            0,
        ),
        (
            "a manual run after a red one of the same workflow",
            vec![
                manual(run(2, GATE, "success", HEAD, 1)),
                run(1, GATE, "failure", HEAD, 2),
            ],
            1,
            0,
        ),
        (
            "a manual run of a newer commit after an old red one",
            vec![
                manual(run(2, NIGHT, "success", HEAD, 1)),
                run(1, GATE, "failure", EARLIER, two_weeks + 1),
            ],
            1,
            0,
        ),
        (
            "only manual runs",
            vec![
                manual(run(2, NIGHT, "success", HEAD, 1)),
                manual(run(1, GATE, "failure", HEAD, 2)),
            ],
            2,
            0,
        ),
        (
            "a renamed workflow",
            vec![renamed, run(1, GATE, "failure", HEAD, 2)],
            2,
            0,
        ),
        (
            "two workflows with the same name",
            vec![same_name, run(1, GATE, "failure", HEAD, 2)],
            1,
            0,
        ),
        (
            "an earlier run repeated later",
            vec![run(2, GATE, "success", HEAD, 1), repeated],
            2,
            0,
        ),
    ] {
        let shown = overview(&runs);
        assert_eq!(shown.len(), runs.len(), "{name}");
        assert_eq!(shown[0].number, number, "{name}");
        assert_eq!(shown[0].headline, Some(CiHeadline { same_state }), "{name}");
        let jobs = shown[0].jobs.as_ref().expect(name);
        assert_eq!(jobs[0].name, format!("job of {number}"), "{name}");
        assert!(
            shown[1..]
                .iter()
                .all(|run| run.headline.is_none() && run.jobs.is_none()),
            "{name}"
        );
    }
}

#[test]
fn ci_list_marks_manual_and_old_runs_and_keeps_the_latest_of_each_workflow() {
    // Seven night runs fill the newest five; the gate and the package stay.
    let mut runs: Vec<_> = (0..7_u64)
        .map(|index| run(20 - index, NIGHT, "success", HEAD, 1 + index as i64))
        .collect();
    runs.push(manual(run(3, GATE, "success", HEAD, 8)));
    runs.push(run(2, GATE, "failure", EARLIER, 24));
    runs.push(run(1, PACKAGE, "failure", EARLIER, 24 * 30));

    let shown = overview(&runs);
    let numbers: Vec<_> = shown.iter().map(|run| run.number).collect();
    assert_eq!(numbers, [2, 20, 19, 18, 17, 16, 1]);
    let old: Vec<_> = shown.iter().filter(|run| run.old).collect();
    assert_eq!(old.len(), 1);
    assert_eq!(old[0].number, 1);

    let shown = overview(&[
        run(2, GATE, "success", HEAD, 2),
        manual(run(3, GATE, "failure", HEAD, 1)),
    ]);
    assert_eq!(
        shown
            .iter()
            .map(|run| (run.number, run.manual))
            .collect::<Vec<_>>(),
        [(2, false), (3, true)]
    );
}

#[test]
fn ci_leaves_out_runs_from_forks() {
    let fork = |head_repository: Value| {
        with(
            run(2, NIGHT, "failure", HEAD, 1),
            "head_repository",
            head_repository,
        )
    };
    for head_repository in [json!({"id": 8}), json!({"id": null}), Value::Null] {
        let shown = overview(&[
            fork(head_repository.clone()),
            run(1, GATE, "success", HEAD, 2),
        ]);
        assert_eq!(shown.len(), 1, "{head_repository}");
        assert_eq!(shown[0].number, 1);
        assert!(overview(&[fork(head_repository)]).is_empty());
    }
    assert!(overview(&[]).is_empty());
}

#[test]
fn ci_is_unavailable_when_the_run_list_fails_or_is_odd_or_too_large() {
    // `gh` ends with an error when the filter does.
    assert_eq!(read(Vec::new()), ProjectCi::Unavailable);
    for answer in ["", "null", "{}", r#"{"workflow_runs":[{"id":1}]}"#] {
        assert_eq!(
            read(runs_answer(answer.into())),
            ProjectCi::Unavailable,
            "{answer}"
        );
    }

    let body = json!({ "workflow_runs": [run(1, GATE, "success", HEAD, 1)] }).to_string();
    let limit = usize::try_from(test_support::RUNS_LIMIT).unwrap();
    let padded = |size: usize| format!("{body}{}", " ".repeat(size - body.len()));
    assert!(matches!(
        read(runs_answer(padded(limit))),
        ProjectCi::Ready { .. }
    ));
    assert_eq!(read(runs_answer(padded(limit + 1))), ProjectCi::Unavailable);
}

#[test]
fn ci_headline_comes_from_the_first_branch_with_runs() {
    let host_run = |number: u64, status: CiStatus| HostRun {
        id: None,
        workflow_id: number.to_string(),
        created_at: now(),
        summary: CiRun {
            number,
            workflow: "Gate".into(),
            branch: "feature".into(),
            head_sha: HEAD.into(),
            status,
            started_at: "2026-03-20T12:00:00Z".into(),
            duration_seconds: None,
            manual: false,
            old: false,
            headline: None,
            jobs: None,
        },
    };
    let runs = || vec![host_run(2, CiStatus::Passed), host_run(1, CiStatus::Failed)];
    let headlines = |shown: Vec<HostRun>| {
        shown
            .iter()
            .filter(|run| run.summary.headline.is_some())
            .map(|run| run.summary.number)
            .collect::<Vec<_>>()
    };
    assert_eq!(headlines(branch_runs(runs(), true, now())), [1]);
    assert!(headlines(branch_runs(runs(), false, now())).is_empty());
    assert!(branch_runs(Vec::new(), true, now()).is_empty());
}
