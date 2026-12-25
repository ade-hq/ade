//! What whoever gave out the work hears about a worker that runs but looks wrong
//! (docs/contracts/tasks.md 2.4, the warnings). The core looks at every tab by itself too, by the
//! real clock: it hides a silence that a case has looked ahead to, so what stands is read again.

use super::*;
use crate::{
    agents::turn_end::Left,
    tasks::warnings::{REFUSED_IN_A_ROW, REFUSED_IN_ALL, REPEATED},
};

impl Agent {
    /// Its last sign of life, once it has used a tool.
    fn works(&self, core: &Core) -> i64 {
        self.reports(core, "PostToolUse", json!({"tool_name": "Bash"}));
        self.last_sign(core)
    }

    fn last_sign(&self, core: &Core) -> i64 {
        let shown = json!(self.adapter(core).binding.state_since);
        self.looks(core, now()).max(millis(&shown))
    }

    /// What the last look at the tab's processes found.
    fn left(&self, core: &Core) -> Option<Left> {
        let tab = (self.terminal(), self.generation());
        core.service().warnings.seen(tab).1
    }

    /// The client writes a call of a tool into its record.
    fn calls(&self, id: &str, tool: &str, input: Value) {
        let call = json!({"type": "tool_use", "id": id, "name": tool, "input": input});
        self.records(json!({"type": "assistant", "uuid": Uuid::now_v7(),
            "message": {"role": "assistant", "content": [call]}}));
    }

    /// Looks `times` for the same missing file, up to when the core has read all of it.
    async fn repeats(&self, core: &Core, file: &str, times: u64) {
        for _ in 0..times {
            self.calls("again", "Read", json!({"file_path": file}));
        }
        self.calls("last", "Bash", json!({"command": Uuid::now_v7()}));
        let tab = (self.terminal(), self.generation());
        let command = || core.service().warnings.command_since(tab);
        until("the calls", || command().is_some()).await;
        let result = json!({"type": "tool_result", "tool_use_id": "last", "content": "none"});
        self.records(json!({"type": "user", "uuid": Uuid::now_v7(),
            "message": {"role": "user", "content": [result]}}));
        until("the result", || command().is_none()).await;
    }

    /// Asks for something that no worker may do.
    async fn is_refused(&self, client: &mut Client) {
        let args = stop(&self.started);
        let answer = client.mutation("agent.stop", args, Uuid::now_v7()).await;
        reason(&answer, "not_in_set");
    }
}

/// The warning that a window reads with the task, null when none stands.
async fn shown(reads: &mut Client, work: &Work) -> Value {
    let task = json!({"task": {"task_id": work.task}});
    let read = reads.req("task.get", task).await;
    let assignments = ok(&read)["task"]["assignments"].as_array().unwrap();
    let given = assignments
        .iter()
        .find(|given| given["id"] == work.assignment.as_str());
    given.expect("the worker's assignment")["worker_warning"].clone()
}

fn silent(since: i64) -> Value {
    json!({"kind": "silent", "since": timestamp(since), "at": timestamp(since + SILENT)})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silence_is_told_once_and_shown_until_the_next_sign_of_life() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let first = worker.works(&core);
    let (mut window, _) = core.hello(core.owner_pid, None, FEATURES).await;
    let topics = json!({"topics": ["tasks"]});
    ok(&window.req("events.subscribe", topics).await);
    held_back(&core, &work).await;
    worker.looks(&core, first + SILENT - 1);
    assert!(work.warnings(&core).is_empty());
    worker.looks(&core, first + SILENT);
    // The row reaches the windows, and so does the end of the case, which has none.
    let mut changes = Vec::new();
    while changes.len() < 2 {
        let event = window.read().await;
        if event["name"] == "task.updated" && event["data"]["task"]["id"] == work.task.as_str() {
            changes.push(event["data"]["event"].clone());
        }
    }
    assert_eq!(changes[0]["kind"], "worker_warned");
    assert_eq!(changes[0]["data"]["worker_warning"], silent(first));
    assert_eq!(changes[1], Value::Null);
    drop(window);

    // The same silence stands again and is told to nobody.
    let stands = tokio::time::timeout(BOUND, async {
        loop {
            worker.looks(&core, first + SILENT);
            let warning = shown(&mut team.owner, &work).await;
            if !warning.is_null() {
                return warning;
            }
        }
    });
    assert_eq!(stands.await.expect("the warning"), silent(first));
    let what = "no sign of work from worker for 30 minutes. It may still be working.";
    let notice = work.warning("worker", what, first, first + SILENT);
    work.warned_once(&core, &silent(first), &notice);

    passed(first).await;
    let next = worker.works(&core);
    worker.looks(&core, next + SILENT - 1);
    assert_eq!(shown(&mut team.owner, &work).await, Value::Null);
    assert_eq!(work.warnings(&core).len(), 1, "it has worked since");
    worker.looks(&core, next + SILENT);
    assert_eq!(work.warnings(&core), [silent(first), silent(next)]);
    assert_eq!(work.notices(&core, "worker_warning").len(), 2);
    assert_eq!(work.ended(&core), Value::Null);
    assert!(work.rows(&core).is_empty(), "nothing has ended");
}

/// A client that writes its record works, also when no hook comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_record_of_the_session_is_a_sign_of_life() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, _work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let last = worker.works(&core);
    passed(last).await;
    let tab = (worker.terminal(), worker.generation());
    until("the sign in the record", || {
        worker.records(json!({"type": "assistant", "uuid": Uuid::now_v7(),
            "message": {"role": "assistant", "content": []}}));
        core.service().warnings.seen(tab).0 > Some(last)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_command_is_called_a_command_and_a_wake_up_is_waited_for() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let command = json!({"id": "b1", "type": "shell", "status": "running", "command": "npm test"});
    let still = json!({"background_tasks": [command], "session_crons": []});
    worker.reports(&core, "Stop", still.clone());
    let named = worker.adapter(&core).turn.command_since().unwrap();
    passed(named).await;
    worker.begins(&core, "How is it going?");
    worker.reports(&core, "Stop", still);
    let last = worker.last_sign(&core);
    assert!(last > named);
    let due = last + SILENT;
    worker.looks(&core, due - 1);
    assert!(work.warnings(&core).is_empty());
    worker.looks(&core, due);
    let mut record = silent(last);
    record["command_since"] = json!(timestamp(named));
    let what = "one command of worker has been running for 30 minutes.";
    work.warned_once(&core, &record, &work.warning("worker", what, named, due));

    let (sleeper, work) = at_work(&core, &mut team, &mut lead, "sleeper").await;
    let wake = now() + 120 * MINUTE;
    let cron = json!({"id": "c1", "next_fire_at": wake});
    let sleeps = json!({"background_tasks": [], "session_crons": [cron]});
    sleeper.reports(&core, "Stop", sleeps);
    sleeper.looks(&core, wake + SILENT - 1);
    assert!(work.warnings(&core).is_empty(), "it said when it wakes up");
    sleeper.looks(&core, wake + SILENT);
    assert_eq!(work.warnings(&core), [silent(wake)]);
}

/// While somebody hears of the tab in another way. What was held back is told once that is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_told_while_the_tab_waits_stands_at_a_limit_or_has_a_question_or_a_wait_open() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    for key in ["permission", "limit", "question", "wait"] {
        let (worker, work) = at_work(&core, &mut team, &mut lead, key).await;
        let (mut client, _) = core.capability(&worker.launch).await;
        let to = |role: &Value| json!({"kind": "role", "role_id": role});
        let mut asked = Value::Null;
        let mut waits = None;
        match key {
            "permission" => {
                let ask = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});
                worker.reports(&core, "PermissionRequest", ask);
            }
            "limit" => {
                worker.reports(&core, "StopFailure", json!({"error": "rate_limit"}));
                worker.shows_limit(&core, now() / 1000 + 3 * 3600);
            }
            "question" => {
                let question = json!({"project_id": team.project, "to": to(&json!(lead.role)),
                    "kind": "question", "task_id": work.task, "text": "Which table?"});
                let sent = client.mutation("mail.send", question, Uuid::now_v7()).await;
                asked = ok(&sent)["message"]["id"].clone();
            }
            _ => {
                let (mut wait, _) = core.capability(&worker.launch).await;
                let on_the_task = json!([{"kind": "task", "task_id": work.task}]);
                let args = |ms: u64| json!({"for": on_the_task, "wait_ms": ms});
                // The notice of the task itself lies there and ends the first wait.
                let first = wait.req("event.wait", args(1_000)).await;
                let brought = ok(&first)["messages"].as_array().unwrap();
                assert_eq!(brought.len(), 1, "{brought:?}");
                let args = args(60_000);
                wait.send(&json!({"t": "req", "id": 100, "op": "event.wait", "args": args}))
                    .await;
                let service = core.service();
                let calls = || service.mail.waits.calls(worker.terminal(), 1);
                until("the open wait", || !calls().is_empty()).await;
                waits = Some(wait);
            }
        }
        for _ in 0..REFUSED_IN_A_ROW {
            worker.is_refused(&mut client).await;
        }
        // A limit has ended the turn, and a loop would have ended with it.
        let mut held = vec!["repeating", "refusals"];
        if key == "limit" {
            held.remove(0);
        } else {
            worker.repeats(&core, "plan.md", REPEATED).await;
        }
        worker.looks(&core, now() + 60 * MINUTE);
        assert!(work.warnings(&core).is_empty(), "{key}");

        match key {
            "permission" => {
                worker.works(&core);
            }
            "limit" => worker.begins(&core, "Go on"),
            "question" => {
                let answer = json!({"project_id": team.project,
                    "to": to(&worker.started["role"]["id"]),
                    "kind": "answer", "reply_to": asked, "text": "The second one."});
                lead.does("mail.send", answer).await;
            }
            _ => drop(waits),
        }
        until("what was held back", || {
            work.warnings(&core).len() == held.len()
        })
        .await;
        let told = work.warnings(&core);
        let kinds: Vec<_> = told.iter().map(|warning| &warning["kind"]).collect();
        assert_eq!(kinds, held, "{key}");
    }
}

/// A role keeps this one open whether it works or not, so nobody would ever hear of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_for_mail_alone_holds_no_warning_back() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let (mut client, _) = core.capability(&worker.launch).await;
    let mail = json!([{"kind": "mail"}]);
    let _wait = worker.hears(&core, worker.launch.pid, &mail).await;
    for _ in 0..REFUSED_IN_A_ROW {
        worker.is_refused(&mut client).await;
    }
    worker.looks(&core, now());
    worker.repeats(&core, "plan.md", REPEATED).await;
    worker.looks(&core, now());
    worker.looks(&core, now() + 60 * MINUTE);
    let told = work.warnings(&core);
    let kinds: Vec<_> = told.iter().map(|warning| &warning["kind"]).collect();
    assert_eq!(kinds, ["refusals", "repeating", "silent"]);
}

/// `ade event wait` asks again every minute, also beside an agent that hangs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_for_mail_that_is_renewed_is_no_sign_of_life_and_every_other_request_is() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let last = worker.works(&core);
    let (mut client, _) = core.capability(&worker.launch).await;
    for _ in 0..2 {
        passed(now()).await;
        let mail = json!({"for": [{"kind": "mail"}], "wait_ms": 0});
        ok(&client.req("event.wait", mail).await);
    }
    worker.looks(&core, last + SILENT);
    assert_eq!(work.warnings(&core), [silent(last)]);

    let tab = (worker.terminal(), worker.generation());
    let on_the_task = json!([{"kind": "task", "task_id": work.task}]);
    let mut before = Some(last);
    for (op, args) in [
        ("mail.inbox", json!({})),
        ("event.wait", json!({"for": on_the_task, "wait_ms": 0})),
    ] {
        passed(now()).await;
        ok(&client.req(op, args).await);
        let sign = core.service().warnings.seen(tab).0;
        assert!(sign > before, "{op}");
        before = sign;
    }
}

/// The client's own word that its turn is over needs no thirty minutes, and says more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_that_the_client_reported_is_told_at_once_and_no_silence_after_it() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    worker.stops(&core);
    let since = worker.since(&core);
    let due = since + MINUTE;
    for at in [due, due + SILENT, due + 60 * MINUTE] {
        worker.looks(&core, at);
    }
    let record = json!({"reason": "turn_ended", "evidence": "turn_report", "at": timestamp(due)});
    let what = "It ended its turn and did not hand in the task.";
    let notice = work.notice("worker", what, since, None, due);
    work.told_once(&core, &record, &notice);
    assert!(work.warnings(&core).is_empty());
}

/// As on macOS, where the list of a tab's processes is never whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_that_is_not_whole_shows_a_build_and_without_one_the_reported_end_is_told() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mortal = Mortal::install(&mut core);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    core.machine
        .set_faults(|faults| faults.members_check_hangs = true);
    let quiet = core.service().worker_ended_quiet_ms;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    worker.types(&core, "build");
    until("the build", || mortal.builds.load(Ordering::Acquire)).await;
    worker.reports(&core, "Stop", json!({}));
    until("the build in the list", || {
        worker.left(&core) == Some(Left::Work)
    })
    .await;
    worker.looks(&core, now() + quiet);
    assert!(work.rows(&core).is_empty(), "the build goes on");
    assert!(work.warnings(&core).is_empty());

    mortal.built.store(true, Ordering::Release);
    until("the list without the build", || {
        worker.left(&core) == Some(Left::NoneSeen)
    })
    .await;
    let (since, at) = (worker.since(&core), now() + quiet);
    worker.looks(&core, since + quiet - 1);
    assert!(work.rows(&core).is_empty());
    worker.looks(&core, at);
    let record = json!({"reason": "turn_ended", "evidence": "turn_report", "at": timestamp(at)});
    let what = "It ended its turn and did not hand in the task.";
    let notice = work.notice("worker", what, since, None, at);
    work.told_once(&core, &record, &notice);
    assert!(work.warnings(&core).is_empty());
}

/// The first report of the tab came from inside a turn, so nothing says what was there before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tab_that_could_not_be_looked_at_gets_one_warning_and_no_end() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let worker = team.worker(&core, "worker").await;
    let work = lead.gives(&worker.started).await;
    worker.works(&core);
    worker.reports(&core, "Stop", json!({}));
    until("the failed look", || {
        worker.left(&core) == Some(Left::Unread)
    })
    .await;
    let last = worker.last_sign(&core);
    worker.looks(&core, last + core.service().worker_ended_quiet_ms);
    worker.looks(&core, last + SILENT - 1);
    assert!(work.warnings(&core).is_empty());
    for at in [SILENT, SILENT + 60 * MINUTE] {
        worker.looks(&core, last + at);
    }
    assert_eq!(work.warnings(&core), [silent(last)]);
    assert_eq!(work.notices(&core, "worker_warning").len(), 1);
    assert!(work.rows(&core).is_empty() && work.told(&core).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_are_told_once_by_their_row_or_their_number_and_end_with_the_agent() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    for (key, count, often) in [
        ("row", REFUSED_IN_A_ROW, "in a row"),
        ("number", REFUSED_IN_ALL, "in this session"),
    ] {
        let (worker, work) = at_work(&core, &mut team, &mut lead, key).await;
        let (mut client, _) = core.capability(&worker.launch).await;
        let mut begins = now();
        for n in 1..count {
            // An accepted order ends the row, so only the whole number can reach a bound.
            if key == "number" || n == 2 {
                let note = json!({"project_id": team.project, "kind": "note",
                    "to": {"kind": "role", "role_id": lead.role}, "text": "Still counting"});
                ok(&client.mutation("mail.send", note, Uuid::now_v7()).await);
                if key == "row" {
                    begins = now();
                    passed(begins).await;
                    worker.is_refused(&mut client).await;
                }
            }
            worker.is_refused(&mut client).await;
            // The `ade` command looks a name up before each order.
            let task = json!({"task": {"task_id": work.task}});
            ok(&client.req("task.get", task).await);
        }
        worker.looks(&core, now());
        assert!(work.warnings(&core).is_empty(), "{key}: one is missing");
        worker.is_refused(&mut client).await;
        until("the warning", || !work.warnings(&core).is_empty()).await;
        for _ in 0..REFUSED_IN_A_ROW {
            worker.is_refused(&mut client).await;
        }
        worker.looks(&core, now());
        let record = work.warnings(&core)[0].clone();
        let (since, at) = (millis(&record["since"]), millis(&record["at"]));
        assert!(since >= begins, "{key}: {since} is before {begins}");
        let expected = json!({"kind": "refusals", "count": count,
            "since": timestamp(since), "at": timestamp(at)});
        let what = format!(
            "{key} keeps asking for what it is not allowed to do: adehq refused agent.stop \
             {count} times {often} (not_in_set)."
        );
        work.warned_once(&core, &expected, &work.warning(key, &what, since, at));
        assert_eq!(shown(&mut team.owner, &work).await, expected);

        let args = stop(&worker.started);
        ok(&team
            .owner
            .mutation("agent.stop", args, Uuid::now_v7())
            .await);
        until("the end of the agent", || {
            let service = core.service();
            service.warnings.standing(&work.assignment).is_none()
        })
        .await;
        assert_eq!(shown(&mut team.owner, &work).await, Value::Null, "{key}");
    }
}

/// An agent asks for the same missing file for an hour.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_is_told_once_in_its_turn_and_shown_until_the_turn_ends() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let begins = now();
    worker.repeats(&core, "plan.md", REPEATED - 1).await;
    worker.looks(&core, now());
    assert!(work.warnings(&core).is_empty(), "one is missing");
    worker.repeats(&core, "plan.md", 1).await;
    until("the warning", || !work.warnings(&core).is_empty()).await;
    worker.repeats(&core, "plan.md", REPEATED).await;
    worker.repeats(&core, "rules.md", REPEATED).await;
    worker.looks(&core, now());
    let record = work.warnings(&core)[0].clone();
    let (since, at) = (millis(&record["since"]), millis(&record["at"]));
    assert!((begins..=at).contains(&since), "{begins} {since} {at}");
    let expected = json!({"kind": "repeating", "count": REPEATED,
        "since": timestamp(since), "at": timestamp(at)});
    let what = "worker keeps repeating the same action: 20 calls of one tool with the same input \
                in this turn.";
    let notice = work.warning("worker", what, since, at);
    work.warned_once(&core, &expected, &notice);
    assert_eq!(shown(&mut team.owner, &work).await, expected);
    assert!(work.rows(&core).is_empty(), "nothing has ended");

    worker.stops(&core);
    worker.looks(&core, now());
    assert_eq!(shown(&mut team.owner, &work).await, Value::Null);
    worker.begins(&core, "Go on");
    worker.repeats(&core, "plan.md", REPEATED).await;
    until("the next turn's own", || work.warnings(&core).len() == 2).await;
}

/// The command stands in the record without a result, and no list of the client names it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_in_front_that_gives_no_result_is_called_a_command() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    worker.calls("one", "Bash", json!({"command": "npm test"}));
    let tab = (worker.terminal(), worker.generation());
    let command = || core.service().warnings.command_since(tab);
    until("the command", || command().is_some()).await;
    let began = command().unwrap();
    passed(began).await;
    let last = worker.works(&core);
    worker.looks(&core, last + SILENT);
    let mut record = silent(last);
    record["command_since"] = json!(timestamp(began));
    let what = "one command of worker has been running for 30 minutes.";
    let notice = work.warning("worker", what, began, last + SILENT);
    work.warned_once(&core, &record, &notice);
}

/// The journal row of the next message that a window gets about this task, null when it has none.
async fn next_row(window: &mut Client, work: &Work) -> Value {
    loop {
        let event = window.read().await;
        if event["name"] == "task.updated" && event["data"]["task"]["id"] == work.task.as_str() {
            return event["data"]["event"].clone();
        }
    }
}

/// A changed status that the core holds back, by its own way, and that leaves once the window has
/// subscribed.
async fn held_back(core: &Core, work: &Work) {
    let service = core.service();
    {
        let handle = service.store_handle().unwrap();
        let store = handle.lock().unwrap();
        let find = "SELECT id FROM terminals";
        let ids: Vec<String> = {
            let db = core.db();
            let mut all = db.prepare(find).unwrap();
            let rows = all.query_map([], |row| row.get(0)).unwrap();
            rows.map(Result::unwrap).collect()
        };
        service.task_status.remove(&work.task);
        service.task_status.observe(&work.task, now());
        let last = &service.task_status_last;
        last.lock().unwrap().remove(&work.task);
        for id in ids {
            let row = store.terminal(&id).unwrap().unwrap();
            crate::tasks::status::terminal_changed(&service, &store, &row);
        }
    }
    tokio::time::sleep(Duration::from_millis(1_200)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_752_the_changed_case_with_a_status_held_back() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let first = worker.works(&core);
    let (mut window, _) = core.hello(core.owner_pid, None, FEATURES).await;
    let topics = json!({"topics": ["tasks"]});
    ok(&window.req("events.subscribe", topics).await);
    held_back(&core, &work).await;
    worker.looks(&core, first + SILENT - 1);
    assert!(work.warnings(&core).is_empty());
    worker.looks(&core, first + SILENT);

    // The row reaches the windows, and so does the end of the case, which has none. Neither has a
    // new status of the task, which the core can hold back for a second (tasks.md 7.4).
    let warned = tokio::time::timeout(BOUND, async {
        loop {
            let row = next_row(&mut window, &work).await;
            if !row.is_null() {
                return row;
            }
        }
    });
    let warned = warned.await.expect("the warning in the window");
    assert_eq!(warned["kind"], "worker_warned");
    assert_eq!(warned["data"]["worker_warning"], silent(first));
    let ended = tokio::time::timeout(BOUND, async {
        loop {
            assert_eq!(next_row(&mut window, &work).await, Value::Null);
            if shown(&mut team.owner, &work).await.is_null() {
                return;
            }
        }
    });
    ended.await.expect("the end of the warning in the window");
    drop(window);

    // The same silence stands again and is told to nobody.
    let stands = tokio::time::timeout(BOUND, async {
        loop {
            worker.looks(&core, first + SILENT);
            let warning = shown(&mut team.owner, &work).await;
            if !warning.is_null() {
                return warning;
            }
        }
    });
    assert_eq!(stands.await.expect("the warning"), silent(first));
    let what = "no sign of work from worker for 30 minutes. It may still be working.";
    let notice = work.warning("worker", what, first, first + SILENT);
    work.warned_once(&core, &silent(first), &notice);

    passed(first).await;
    let next = worker.works(&core);
    worker.looks(&core, next + SILENT - 1);
    assert_eq!(shown(&mut team.owner, &work).await, Value::Null);
    assert_eq!(work.warnings(&core).len(), 1, "it has worked since");
    worker.looks(&core, next + SILENT);
    assert_eq!(work.warnings(&core), [silent(first), silent(next)]);
    assert_eq!(work.notices(&core, "worker_warning").len(), 2);
    assert_eq!(work.ended(&core), Value::Null);
    assert!(work.rows(&core).is_empty(), "nothing has ended");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_752_the_old_case_that_only_waits_after_it_subscribed() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let first = worker.works(&core);
    let (mut window, _) = core.hello(core.owner_pid, None, FEATURES).await;
    let topics = json!({"topics": ["tasks"]});
    ok(&window.req("events.subscribe", topics).await);
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    worker.looks(&core, first + SILENT - 1);
    assert!(work.warnings(&core).is_empty());
    worker.looks(&core, first + SILENT);

    // The row reaches the windows, and so does the end of the case, which has none.
    let mut changes = Vec::new();
    while changes.len() < 2 {
        let event = window.read().await;
        if event["name"] == "task.updated" && event["data"]["task"]["id"] == work.task.as_str() {
            changes.push(event["data"]["event"].clone());
        }
    }
    assert_eq!(changes[0]["kind"], "worker_warned");
    assert_eq!(changes[0]["data"]["worker_warning"], silent(first));
    assert_eq!(changes[1], Value::Null);
    drop(window);

    // The same silence stands again and is told to nobody.
    let stands = tokio::time::timeout(BOUND, async {
        loop {
            worker.looks(&core, first + SILENT);
            let warning = shown(&mut team.owner, &work).await;
            if !warning.is_null() {
                return warning;
            }
        }
    });
    assert_eq!(stands.await.expect("the warning"), silent(first));
    let what = "no sign of work from worker for 30 minutes. It may still be working.";
    let notice = work.warning("worker", what, first, first + SILENT);
    work.warned_once(&core, &silent(first), &notice);

    passed(first).await;
    let next = worker.works(&core);
    worker.looks(&core, next + SILENT - 1);
    assert_eq!(shown(&mut team.owner, &work).await, Value::Null);
    assert_eq!(work.warnings(&core).len(), 1, "it has worked since");
    worker.looks(&core, next + SILENT);
    assert_eq!(work.warnings(&core), [silent(first), silent(next)]);
    assert_eq!(work.notices(&core, "worker_warning").len(), 2);
    assert_eq!(work.ended(&core), Value::Null);
    assert!(work.rows(&core).is_empty(), "nothing has ended");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_752_the_changed_case_that_only_waits_after_it_subscribed() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let first = worker.works(&core);
    let (mut window, _) = core.hello(core.owner_pid, None, FEATURES).await;
    let topics = json!({"topics": ["tasks"]});
    ok(&window.req("events.subscribe", topics).await);
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    worker.looks(&core, first + SILENT - 1);
    assert!(work.warnings(&core).is_empty());
    worker.looks(&core, first + SILENT);

    // The row reaches the windows, and so does the end of the case, which has none. Neither has a
    // new status of the task, which the core can hold back for a second (tasks.md 7.4).
    let warned = tokio::time::timeout(BOUND, async {
        loop {
            let row = next_row(&mut window, &work).await;
            if !row.is_null() {
                return row;
            }
        }
    });
    let warned = warned.await.expect("the warning in the window");
    assert_eq!(warned["kind"], "worker_warned");
    assert_eq!(warned["data"]["worker_warning"], silent(first));
    let ended = tokio::time::timeout(BOUND, async {
        loop {
            assert_eq!(next_row(&mut window, &work).await, Value::Null);
            if shown(&mut team.owner, &work).await.is_null() {
                return;
            }
        }
    });
    ended.await.expect("the end of the warning in the window");
    drop(window);

    // The same silence stands again and is told to nobody.
    let stands = tokio::time::timeout(BOUND, async {
        loop {
            worker.looks(&core, first + SILENT);
            let warning = shown(&mut team.owner, &work).await;
            if !warning.is_null() {
                return warning;
            }
        }
    });
    assert_eq!(stands.await.expect("the warning"), silent(first));
    let what = "no sign of work from worker for 30 minutes. It may still be working.";
    let notice = work.warning("worker", what, first, first + SILENT);
    work.warned_once(&core, &silent(first), &notice);

    passed(first).await;
    let next = worker.works(&core);
    worker.looks(&core, next + SILENT - 1);
    assert_eq!(shown(&mut team.owner, &work).await, Value::Null);
    assert_eq!(work.warnings(&core).len(), 1, "it has worked since");
    worker.looks(&core, next + SILENT);
    assert_eq!(work.warnings(&core), [silent(first), silent(next)]);
    assert_eq!(work.notices(&core, "worker_warning").len(), 2);
    assert_eq!(work.ended(&core), Value::Null);
    assert!(work.rows(&core).is_empty(), "nothing has ended");
}
