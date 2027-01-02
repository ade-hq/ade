//! CI that stands still, waits for a person or ends red, and who hears of it
//! (tasks.md 5.3). No case waits: the times GitHub gives lie in the past.

use std::cell::RefCell;

use super::*;
use crate::{
    ci::Cache,
    pty::Manager,
    tasks::ci_receipts::standing::{CommitReading, RunReading, Suite, evaluate},
    wire::tasks::{TaskCiStanding, TaskCiStandingState as Standstill},
};

const GATE: &str = ".github/workflows/gate.yml";
const QUICK: &str = ".github/workflows/quick.yml";
const LEAD: &str = "lead-fixture";
const AUTHOR: &str = "author-role";
const PM: &str = "pm-role";

fn ago(minutes: i64) -> Value {
    json!(timestamp(now() - minutes * 60_000))
}

/// A check of a run that started or was queued `minutes` ago.
fn open(mut row: Value, status: &str, minutes: i64) -> Value {
    row["check"]["status"] = json!(status);
    row["check"]["conclusion"] = Value::Null;
    row["check"]["started_at"] = ago(minutes);
    row["check"]["check_suite"] = json!({"id": 500});
    row["job"]["created_at"] = ago(minutes);
    row["run"]["status"] = json!(if status == "in_progress" {
        status
    } else {
        "queued"
    });
    row
}

fn finished(mut row: Value, conclusion: &str, started: i64, completed: i64) -> Value {
    row["check"]["conclusion"] = json!(conclusion);
    row["check"]["started_at"] = ago(started);
    row["check"]["completed_at"] = ago(completed);
    row["check"]["check_suite"] = json!({"id": 500});
    row
}

/// A run as GitHub lists it for the commit.
fn listed(id: u64, workflow: &str, status: &str, minutes: i64) -> Value {
    json!({
        "id": id, "run_attempt": 1, "status": status, "conclusion": null, "head_sha": HEAD,
        "path": workflow, "event": "push", "check_suite_id": id * 100,
        "created_at": ago(minutes), "run_started_at": ago(minutes)
    })
}

fn run_url(id: u64) -> String {
    format!("https://github.com/{REPOSITORY}/actions/runs/{id}")
}

struct Fixture {
    service: RefCell<Arc<Service>>,
    answers: Arc<Mutex<HashMap<String, String>>>,
    asked: Arc<Mutex<Vec<String>>>,
    task: String,
    // After the service, which goes before its core stops or its folder does.
    core: Option<RunningCore>,
    _root: Option<tempfile::TempDir>,
}

impl Fixture {
    /// A task of a session lead whose author has returned the work.
    fn new(checks: TaskCiChecks) -> Self {
        Self::authored_by(checks, AUTHOR)
    }

    /// A service with its store and nothing that runs beside it.
    fn authored_by(checks: TaskCiChecks, author: &str) -> Self {
        let fake = FakeGh::new([]);
        let paths = fake.platform.paths.as_ref();
        let guard = fake.platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(paths, &guard).unwrap();
        let projects = paths.canonicalize(paths.home()).unwrap();
        let service = Service::new(
            fake.platform,
            guard,
            projects,
            crate::ipc::default_limits(),
            Manager::new(4096, 10, Duration::from_secs(1)),
        )
        .unwrap();
        // Finds Git, as the core does when it opens its store.
        service.reload_environment(false).unwrap();
        *service.store.write().unwrap() = Some(Arc::new(Mutex::new(store)));
        Self {
            service: RefCell::new(Arc::new(service)),
            answers: fake.answers,
            asked: fake.asked,
            task: String::new(),
            core: None,
            _root: Some(fake._root),
        }
        .seeded(checks, author)
    }

    /// The same in a whole core, which keeps its readings of GitHub apart.
    fn running(checks: TaskCiChecks) -> Self {
        let core = RunningCore::start(FakeGh::new([]));
        Self {
            service: RefCell::new(core.service.clone()),
            answers: core.answers.clone(),
            asked: core.asked.clone(),
            task: String::new(),
            core: Some(core),
            _root: None,
        }
        .seeded(checks, AUTHOR)
    }

    fn seeded(mut self, checks: TaskCiChecks, author: &str) -> Self {
        let service = self.service.get_mut();
        let paths = service.platform.paths.as_ref();
        let store = service.store_handle().unwrap();
        let task = seed_task(&mut store.lock().unwrap(), paths, &task_policy(checks));
        let db = open_db(paths);
        for (role, seat) in [(AUTHOR, "worker"), (PM, "pm")] {
            db.execute(
                "INSERT INTO roles (id, project_id, key, title, client, state, created_at,
                                    updated_at, seat)
                 VALUES (?1, ?2, ?1, ?1, 'codex', 'never_started', 1, 1, ?3)",
                params![role, PROJECT, seat],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO task_assignments (id, task_id, parent_id, role_id, purpose, attempt,
                                           by_actor, started_at, ended_at)
             SELECT ?1, task_id, id, ?2, 'work', 1, by_actor, started_at, started_at
             FROM task_assignments WHERE task_id = ?3",
            params![Uuid::now_v7().to_string(), author, task],
        )
        .unwrap();
        self.task = task;
        self
    }

    /// What GitHub answers from now on, and one reading of it.
    fn read(&self, rows: &[Value], runs: &[Value]) -> State {
        self.read_with(rows, runs, &[])
    }

    fn read_with(&self, rows: &[Value], runs: &[Value], more: &[(&str, Value)]) -> State {
        let mut answers: HashMap<_, _> = api_fixture(rows).into_iter().collect();
        answers.insert(
            format!("repos/{REPOSITORY}/actions/runs?head_sha={HEAD}&per_page=100"),
            json!({"workflow_runs": runs}).to_string(),
        );
        for (endpoint, answer) in more {
            answers.insert(format!("repos/{REPOSITORY}{endpoint}"), answer.to_string());
        }
        *self.answers.lock().unwrap() = answers;
        self.refresh()
    }

    fn refresh(&self) -> State {
        // The core keeps its readings seconds apart for GitHub's sake. Nobody
        // else reads through a service of its own, so none waits there.
        if self.core.is_none() {
            Arc::get_mut(&mut self.service.borrow_mut())
                .expect("only the fixture holds the service")
                .ci = Cache::default();
        }
        let target = Target::new(PROJECT, HEAD, TaskWaitForChecks::Merge);
        refresh(&self.service.borrow(), &target, true)
            .unwrap()
            .state
    }

    /// The reader forgets everything, as in a new process.
    fn restart(&self) {
        let service = self.service.borrow();
        service.ci_receipts.observed.lock().unwrap().clear();
        service.ci_receipts.standing.lock().unwrap().clear();
    }

    fn summary(&self) -> TaskSummary {
        let service = self.service.borrow();
        let store = service.store_handle().unwrap();
        let store = store.lock().unwrap();
        let task_id = self.task.clone();
        let mut task = store.task(&TaskRef::Id { task_id }).unwrap().unwrap();
        let reader = &service.ci_receipts;
        reader.task_state(&store, &mut task.summary).unwrap();
        task.summary
    }

    fn shown(&self) -> Option<TaskCiStanding> {
        self.summary().ci_standing
    }

    fn db(&self) -> rusqlite::Connection {
        open_db(self.service.borrow().platform.paths.as_ref())
    }

    /// Recipient and text of the notices about CI, the oldest first.
    fn notices(&self, event: &str) -> Vec<(String, String)> {
        let db = self.db();
        let mut statement = db
            .prepare(
                "SELECT coalesce(to_role_id, to_session), text FROM messages
                 WHERE kind = 'notice' AND json_extract(notice, '$.event') = ?1 ORDER BY rowid",
            )
            .unwrap();
        statement
            .query_map([event], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn stalls(&self) -> Vec<(String, String)> {
        self.notices("ci_stalled")
    }

    /// What was sent and asked for becomes this much older.
    fn pass(&self, minutes: i64) {
        let service = self.service.borrow();
        for seen in service.ci_receipts.standing.lock().unwrap().values_mut() {
            seen.asked -= minutes * 60_000;
        }
        self.db()
            .execute(
                "UPDATE messages SET sent_at = sent_at - ?1",
                [minutes * 60_000],
            )
            .unwrap();
    }
}

fn to_all(text: &str) -> Vec<(String, String)> {
    [LEAD, AUTHOR, PM]
        .map(|to| (to.to_owned(), text.to_owned()))
        .to_vec()
}

#[test]
fn red_reaches_the_lead_the_author_and_the_pm_once_per_attempt() {
    let fixture = Fixture::new(required());
    let text = format!("CI failed: gate. {}", run_url(5));
    let first = failing_gate();
    assert_eq!(
        fixture.read(std::slice::from_ref(&first), &[]),
        State::Failed
    );
    assert_eq!(fixture.notices("ci_final"), to_all(&text));
    fixture.refresh();
    fixture.restart();
    fixture.refresh();
    assert_eq!(fixture.notices("ci_final"), to_all(&text));

    let mut second = rerun(2, 5, 2, "push");
    second["check"]["conclusion"] = json!("failure");
    fixture.read(&[first.clone(), second.clone()], &[]);
    assert_eq!(
        fixture.notices("ci_final"),
        [
            to_all(&text),
            to_all(&format!("CI failed: gate (attempt 2). {}", run_url(5)))
        ]
        .concat()
    );

    // A pass goes to the lead alone.
    let third = rerun(3, 5, 3, "push");
    assert_eq!(fixture.read(&[first, second, third], &[]), State::Passed);
    let notices = fixture.notices("ci_final");
    assert_eq!(
        notices[6..],
        [(
            LEAD.to_owned(),
            format!("CI passed (attempt 3). {}", run_url(5))
        )]
    );
}

#[test]
fn late_attempt_one_after_attempt_two_started_names_both_attempts_once_each() {
    let fixture = Fixture::new(required());
    let mut first = failing_gate();
    first["run"]["run_attempt"] = json!(2);
    first["run"]["status"] = json!("in_progress");
    let first_text = format!("CI failed: gate (attempt 1). {}", run_url(5));
    assert_eq!(
        fixture.read(std::slice::from_ref(&first), &[]),
        State::Failed
    );
    assert_eq!(fixture.notices("ci_final"), to_all(&first_text));
    fixture.refresh();
    fixture.restart();
    fixture.refresh();
    assert_eq!(fixture.notices("ci_final"), to_all(&first_text));

    let second = rerun(2, 5, 2, "push");
    let second_text = format!("CI passed (attempt 2). {}", run_url(5));
    assert_eq!(fixture.read(&[first, second], &[]), State::Passed);
    assert_eq!(
        fixture.notices("ci_final"),
        [to_all(&first_text), vec![(LEAD.to_owned(), second_text)]].concat()
    );
    fixture.refresh();
    fixture.restart();
    fixture.refresh();
    assert_eq!(fixture.notices("ci_final").len(), 4);
}

#[test]
fn attempt_one_names_attempt_when_attempt_two_receipt_exists_in_history() {
    let fixture = Fixture::new(required());
    let mut prior = fetch(
        &FakeGh::new(api_fixture(&[workflow_job(2, 5, 2, "unit", "success")])),
        &TaskCiChecks::All,
    )
    .unwrap();
    prior[0].workflow = None;
    {
        let service = fixture.service.borrow();
        let store = service.store_handle().unwrap();
        let mut store = store.lock().unwrap();
        store
            .save_ci(PROJECT, HEAD, &TaskCiChecks::All, &mut prior, now(), None)
            .unwrap();
    }

    let first = failing_gate();
    assert_eq!(
        fixture.read(std::slice::from_ref(&first), &[]),
        State::Failed
    );
    let text = format!("CI failed: gate (attempt 1). {}", run_url(5));
    assert_eq!(fixture.notices("ci_final"), to_all(&text));
}

#[test]
fn distinct_single_attempt_runs_do_not_add_attempt_suffix() {
    let fixture = Fixture::new(required());
    let first = failing_gate();
    let first_text = format!("CI failed: gate. {}", run_url(5));
    assert_eq!(
        fixture.read(std::slice::from_ref(&first), &[]),
        State::Failed
    );
    assert_eq!(fixture.notices("ci_final"), to_all(&first_text));

    let mut second = rerun(2, 6, 1, "push");
    second["check"]["conclusion"] = json!("failure");
    let second_text = format!("CI failed: gate. {}", run_url(6));
    assert_eq!(
        fixture.read(&[first.clone(), second.clone()], &[]),
        State::Failed
    );
    assert_eq!(
        fixture.notices("ci_final"),
        [to_all(&first_text), to_all(&second_text)].concat()
    );

    let third = rerun(3, 7, 1, "push");
    assert_eq!(fixture.read(&[first, second, third], &[]), State::Passed);
    let notices = fixture.notices("ci_final");
    assert_eq!(notices[6..], [(LEAD.to_owned(), "CI passed.".to_owned())]);
}

#[test]
fn no_run_final_notices_keep_existing_text() {
    let fixture = Fixture::new(TaskCiChecks::All);
    let external = |id: u64, conclusion: &str| {
        let mut row = gate();
        row["check"]["id"] = json!(id);
        row["check"]["name"] = json!("external");
        row["check"]["conclusion"] = json!(conclusion);
        row["check"]["app"]["slug"] = json!("external-ci");
        row["job"] = Value::Null;
        row["run"] = Value::Null;
        row
    };

    let first = external(1, "failure");
    assert_eq!(
        fixture.read(std::slice::from_ref(&first), &[]),
        State::Failed
    );
    assert_eq!(fixture.notices("ci_final"), to_all("CI failed: external."));
    fixture.refresh();
    fixture.restart();
    fixture.refresh();
    assert_eq!(fixture.notices("ci_final"), to_all("CI failed: external."));

    let second = external(2, "success");
    assert_eq!(fixture.read(&[first, second], &[]), State::Passed);
    assert_eq!(
        fixture.notices("ci_final"),
        [
            to_all("CI failed: external."),
            vec![(LEAD.to_owned(), "CI passed.".to_owned())]
        ]
        .concat()
    );
    fixture.refresh();
    fixture.restart();
    fixture.refresh();
    assert_eq!(fixture.notices("ci_final").len(), 4);
}

#[test]
fn a_role_that_is_both_the_author_and_the_pm_hears_once() {
    let fixture = Fixture::authored_by(required(), PM);
    fixture.read(&[failing_gate()], &[]);
    let told: Vec<_> = fixture
        .notices("ci_final")
        .into_iter()
        .map(|(to, _)| to)
        .collect();
    assert_eq!(told, [LEAD, PM]);
}

#[test]
fn the_text_says_whether_a_machine_has_taken_the_check() {
    for (status, state, words) in [
        ("queued", Standstill::NotStarted, " has not started for"),
        ("in_progress", Standstill::NoChange, ": no change for"),
    ] {
        // A whole core, so that the way through one stays proven. It reads
        // once, and only a second reading would wait.
        let fixture = Fixture::running(required());
        let row = open(gate(), status, 90);
        let runs = [listed(5, GATE, status, 95)];
        // Counted from GitHub's time: this is the first reading of the commit.
        assert_eq!(fixture.read(&[row], &runs), State::Running);
        let text = format!("CI check gate{words} 90 minutes. {}", run_url(5));
        assert_eq!(fixture.stalls(), to_all(&text));
        let shown = fixture.shown().unwrap();
        assert_eq!((shown.state, shown.check.as_str()), (state, "gate"));
        assert_eq!((shown.url, shown.can_approve), (run_url(5), None));
        // Nothing failed and nothing is blocked by it.
        assert_eq!(fixture.summary().ci, State::Running);
        assert!(fixture.notices("ci_final").is_empty());
    }
}

#[test]
fn a_change_ends_a_stall_and_a_second_one_in_the_attempt_is_told_again() {
    let fixture = Fixture::new(required());
    let read = |status: &str, minutes| {
        let runs = [listed(5, GATE, status, 300)];
        fixture.read(&[open(gate(), status, minutes)], &runs);
    };
    read("queued", 61);
    assert_eq!(fixture.stalls().len(), 3);
    fixture.refresh();
    assert_eq!(fixture.stalls().len(), 3, "one notice per stall");

    read("in_progress", 0);
    assert!(fixture.shown().is_none(), "a machine took the check");
    fixture.pass(120);
    read("in_progress", 59);
    assert!(fixture.shown().is_none());
    assert_eq!(fixture.stalls().len(), 3);
    read("in_progress", 61);
    assert_eq!(fixture.shown().unwrap().state, Standstill::NoChange);
    assert_eq!(fixture.stalls().len(), 6);
}

#[test]
fn a_restart_neither_restarts_the_count_nor_repeats_the_notice() {
    let fixture = Fixture::new(required());
    let runs = [listed(5, GATE, "in_progress", 300)];
    fixture.read(&[open(gate(), "in_progress", 40)], &runs);
    assert!(fixture.stalls().is_empty());
    fixture.restart();
    fixture.read(&[open(gate(), "in_progress", 61)], &runs);
    assert_eq!(fixture.stalls().len(), 3);
    fixture.restart();
    fixture.refresh();
    assert!(fixture.shown().is_some(), "shown again");
    assert_eq!(fixture.stalls().len(), 3, "and not told again");
}

#[test]
fn the_earlier_results_of_a_long_check_give_it_twice_their_time() {
    let fixture = Fixture::new(required());
    let earlier = finished(failing_gate(), "failure", 900, 780);
    fixture.read(std::slice::from_ref(&earlier), &[]);
    for (minutes, stalled) in [(230, false), (241, true)] {
        let next = open(rerun(2, 5, 2, "push"), "in_progress", minutes);
        let mut run = listed(5, GATE, "in_progress", minutes);
        run["run_attempt"] = json!(2);
        assert_eq!(
            fixture.read(&[earlier.clone(), next], &[run]),
            State::Running
        );
        assert_eq!(fixture.shown().is_some(), stalled, "{minutes}");
    }
}

#[test]
fn receipts_without_times_count_as_no_earlier_result() {
    let fixture = Fixture::new(required());
    let earlier = failing_gate();
    fixture.read(std::slice::from_ref(&earlier), &[]);
    let next = open(rerun(2, 5, 2, "push"), "in_progress", 61);
    fixture.read(&[earlier, next], &[listed(5, GATE, "in_progress", 61)]);
    assert!(fixture.shown().is_some());

    // And a check without a time starts no count of its own.
    let fixture = Fixture::new(required());
    let mut row = open(gate(), "queued", 61);
    row["check"]["started_at"] = Value::Null;
    row["job"]["created_at"] = Value::Null;
    let mut run = listed(5, GATE, "queued", 61);
    run["created_at"] = Value::Null;
    run["run_started_at"] = Value::Null;
    fixture.read(&[row], &[run]);
    assert!(fixture.shown().is_none());
    assert!(fixture.stalls().is_empty());
}

#[test]
fn a_check_that_has_not_appeared_waits_for_the_longest_job_of_its_run() {
    let mut earlier = fetch(
        &FakeGh::new(api_fixture(&[finished(gate(), "success", 902, 900)])),
        &required(),
    )
    .unwrap();
    earlier[0].times.as_mut().unwrap().run_longest_ms = Some(120 * 60_000);
    let at = now();
    let stands = |minutes: i64| {
        let reading = CommitReading {
            receipts: Vec::new(),
            suites: vec![Suite {
                id: Some(600),
                changed: Some(at - minutes * 60_000),
                ..Suite::default()
            }],
        };
        let run = RunReading {
            id: 6,
            attempt: 1,
            suite: Some(600),
            workflow: GATE.into(),
            event: "push".into(),
            started: Some(at - 900 * 60_000),
            url: run_url(6),
            held: None,
        };
        let history = |_: &str| earlier.clone();
        evaluate(&required(), &reading, &[run], &history, &|_| None, at).len()
    };
    assert_eq!((stands(239), stands(241)), (0, 1));
}

#[test]
fn no_answer_starts_no_count_and_keeps_an_earlier_stall() {
    let fixture = Fixture::new(required());
    let runs = format!("repos/{REPOSITORY}/actions/runs?head_sha={HEAD}&per_page=100");
    let answers: HashMap<_, _> = api_fixture(&[open(gate(), "queued", 90)])
        .into_iter()
        .collect();
    // The checks are read and the runs are not: nothing is claimed.
    *fixture.answers.lock().unwrap() = answers.clone();
    assert_eq!(fixture.refresh(), State::Running);
    assert!(fixture.shown().is_none());
    fixture.answers.lock().unwrap().clear();
    assert_eq!(fixture.refresh(), State::Unavailable);
    assert!(fixture.stalls().is_empty());

    fixture.pass(10);
    let list = json!({"workflow_runs": [listed(5, GATE, "queued", 90)]});
    *fixture.answers.lock().unwrap() = answers;
    let known = fixture.answers.clone();
    known.lock().unwrap().insert(runs, list.to_string());
    fixture.refresh();
    let stall = fixture.shown();
    assert!(stall.is_some());
    // The checks are read and the runs are not.
    known
        .lock()
        .unwrap()
        .retain(|endpoint, _| !endpoint.contains("head_sha="));
    fixture.pass(10);
    assert_eq!(fixture.refresh(), State::Running);
    assert_eq!(fixture.shown(), stall);
    known.lock().unwrap().clear();
    for _ in 0..4 {
        fixture.refresh();
    }
    assert_eq!(fixture.summary().ci, State::Unavailable);
    assert_eq!(fixture.shown(), stall);
    assert_eq!(fixture.stalls().len(), 3);
}

#[test]
fn a_run_held_by_its_environment_waits_for_approval() {
    let pending = "/actions/runs/5/pending_deployments";
    let person = |can: bool| {
        json!([{"environment": {"name": "production"}, "wait_timer": 0,
                "current_user_can_approve": can, "reviewers": [{"type": "User"}]}])
    };
    let timer = json!([{"environment": {"name": "production"}, "wait_timer": 600,
                        "current_user_can_approve": true, "reviewers": []}]);
    for (answer, shown) in [
        (person(true), Some(Some(true))),
        (person(false), Some(Some(false))),
        (timer, None),
    ] {
        let fixture = Fixture::new(required());
        let row = open(gate(), "waiting", 90);
        let runs = [listed(5, GATE, "waiting", 95)];
        fixture.read_with(&[row], &runs, &[(pending, answer)]);
        let standing = fixture.shown();
        assert_eq!(standing.as_ref().map(|s| s.can_approve), shown);
        if let Some(standing) = standing {
            assert_eq!(standing.state, Standstill::Approval);
            assert_eq!(standing.url, run_url(5));
        }
        assert!(fixture.stalls().is_empty(), "held is not stalled");
    }
}

#[test]
fn a_refused_answer_is_not_asked_for_again_for_ten_minutes() {
    let fixture = Fixture::new(required());
    let asked = |part: &str| {
        let asked = fixture.asked.lock().unwrap();
        asked
            .iter()
            .filter(|endpoint| endpoint.contains(part))
            .count()
    };
    let counted = || (asked("?head_sha="), asked("/pending_deployments"));
    // GitHub lists the run and refuses to say what it waits for.
    let runs = [listed(5, GATE, "waiting", 95)];
    fixture.read(&[open(gate(), "waiting", 90)], &runs);
    for _ in 0..3 {
        fixture.refresh();
    }
    assert_eq!(counted(), (1, 1));
    assert!(fixture.shown().is_none());
    assert!(fixture.stalls().is_empty());
    fixture.pass(10);
    fixture.refresh();
    fixture.refresh();
    assert_eq!(counted(), (2, 2));
}

#[test]
fn the_task_names_the_author_and_the_pm_who_were_told() {
    let fixture = Fixture::new(required());
    let told = || fixture.summary().ci_told;
    let run = |status| [listed(5, GATE, status, 95)];
    fixture.read(&[open(gate(), "in_progress", 10)], &run("in_progress"));
    assert_eq!(told(), None, "nothing failed and nothing stands still");
    fixture.read(&[open(gate(), "in_progress", 90)], &run("in_progress"));
    assert_eq!(told().unwrap(), [AUTHOR, PM]);

    // The PM the author's recovery policy names comes before the project's.
    let db = fixture.db();
    db.execute(
        "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at, seat)
         VALUES ('policy-pm', ?1, 'pm-2', 'PM', 'codex', 'never_started', 1, 1, 'pm')",
        [PROJECT],
    )
    .unwrap();
    db.execute(
        "INSERT INTO role_recovery (role_id, on_reboot, on_reset, on_crash, armed_at, pm_role_id,
                                    authority, revision, updated_at)
         VALUES (?1, 0, 0, 0, 1, 'policy-pm', 'none', 0, 1)",
        [AUTHOR],
    )
    .unwrap();
    let red = finished(gate(), "failure", 95, 1);
    fixture.read(std::slice::from_ref(&red), &[]);
    assert_eq!(told().unwrap(), [AUTHOR, "policy-pm"]);
    let notices = fixture.notices("ci_final").into_iter();
    let recipients: Vec<_> = notices.map(|(to, _)| to).collect();
    assert_eq!(recipients, [LEAD, AUTHOR, "policy-pm"]);

    fixture.read(&[red, rerun(2, 5, 2, "push")], &[]);
    assert_eq!(told(), None, "the cause is gone");
}

#[test]
fn a_first_contribution_waits_for_approval_without_a_check_run() {
    // Who may approve is GitHub's word, and without it nothing is claimed.
    for (permissions, can_approve) in [
        (Some(json!({"push": true})), Some(true)),
        (Some(json!({"push": false})), Some(false)),
        (None, None),
    ] {
        let fixture = Fixture::new(TaskCiChecks::All);
        let mut run = listed(7, QUICK, "completed", 90);
        run["conclusion"] = json!("action_required");
        run["event"] = json!("pull_request");
        let more: Vec<_> = permissions
            .map(|permissions| ("", json!({"permissions": permissions})))
            .into_iter()
            .collect();
        assert_eq!(fixture.read_with(&[], &[run], &more), State::Missing);
        let standing = fixture.shown().unwrap();
        assert_eq!(standing.state, Standstill::Approval);
        assert_eq!(
            (standing.check.as_str(), standing.can_approve),
            (QUICK, can_approve)
        );
        assert!(fixture.stalls().is_empty());
    }
}

#[test]
fn a_missing_check_is_stalled_only_when_its_own_run_is_unfinished() {
    let two = |workflow: Value| -> TaskCiChecks {
        let mut gate = json!({"check": "gate"});
        if !workflow.is_null() {
            gate["workflow"] = workflow;
        }
        serde_json::from_value(json!({"mode": "required", "required": [
            {"check": "quick", "workflow": QUICK}, gate
        ]}))
        .unwrap()
    };
    let mut quick = finished(gate(), "success", 200, 190);
    quick["check"]["name"] = json!("quick");
    quick["run"]["path"] = json!(QUICK);
    let gate_run = listed(6, GATE, "queued", 90);

    // No required check at all, and a second run that nobody has started.
    let fixture = Fixture::new(two(json!(GATE)));
    assert_eq!(fixture.read(&[], &[]), State::Missing);
    assert!(fixture.shown().is_none());
    assert_eq!(
        fixture.read(std::slice::from_ref(&quick), &[]),
        State::Missing
    );
    assert!(fixture.shown().is_none());
    assert!(fixture.stalls().is_empty());

    // The same with the second run listed as unfinished.
    let fixture = Fixture::new(two(json!(GATE)));
    let runs = std::slice::from_ref(&gate_run);
    assert_eq!(
        fixture.read(std::slice::from_ref(&quick), runs),
        State::Missing
    );
    let text = format!(
        "CI check gate has not started for 90 minutes. {}",
        run_url(6)
    );
    assert_eq!(fixture.stalls(), to_all(&text));

    // A check that nothing ties to a run stays missing.
    let fixture = Fixture::new(two(Value::Null));
    assert_eq!(fixture.read(&[quick], runs), State::Missing);
    assert!(fixture.shown().is_none());
    assert!(fixture.stalls().is_empty());
}

#[test]
fn a_run_of_an_event_the_rule_does_not_take_is_not_the_checks_run() {
    // `gate` is required from a push.
    for (event, stalled) in [("workflow_dispatch", false), ("push", true)] {
        let fixture = Fixture::new(required());
        let mut run = listed(6, GATE, "queued", 90);
        run["event"] = json!(event);
        assert_eq!(fixture.read(&[], &[run]), State::Missing);
        assert_eq!(fixture.shown().is_some(), stalled, "{event}");
        assert_eq!(fixture.stalls().is_empty(), !stalled, "{event}");
    }
}

#[test]
fn a_new_attempt_and_a_newer_commit_end_a_stall() {
    let fixture = Fixture::new(required());
    let first = open(gate(), "in_progress", 90);
    let runs = [listed(5, GATE, "in_progress", 95)];
    fixture.read(std::slice::from_ref(&first), &runs);
    let mut task = fixture.summary();
    assert!(task.ci_standing.is_some());

    task.head = Some(OTHER.into());
    {
        let service = fixture.service.borrow();
        let store = service.store_handle().unwrap();
        let reader = &service.ci_receipts;
        reader.show_ci(&store.lock().unwrap(), &mut task).unwrap();
    }
    assert!(task.ci_standing.is_none(), "a newer commit");

    let mut cancelled = finished(first, "cancelled", 90, 2);
    cancelled["check"]["status"] = json!("completed");
    let next = open(rerun(2, 5, 2, "push"), "queued", 1);
    let mut run = listed(5, GATE, "queued", 1);
    run["run_attempt"] = json!(2);
    assert_eq!(fixture.read(&[cancelled, next], &[run]), State::Running);
    assert!(fixture.shown().is_none(), "a new attempt");
    assert_eq!(fixture.stalls().len(), 3);
}
