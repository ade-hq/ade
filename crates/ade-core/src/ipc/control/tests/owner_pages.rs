use super::{Client, Core, FEATURES, Launch, ok, read_proof, reason};
use crate::{store::Change, wire::agents::AdapterAgentMode};
use ade_platform::{Stage, fake::FakeContainment};
use serde_json::{Value, json};
use uuid::Uuid;

async fn connect(core: &Core, launch: Option<&Launch>) -> Client {
    let mut features = FEATURES.to_vec();
    features.push("owner_pages");
    let (pid, auth) = launch.map_or((core.owner_pid, None), |launch| {
        (
            launch.pid,
            Some(json!({"scheme":"role-capability","proof":read_proof(launch)})),
        )
    });
    let (client, welcome) = core.hello(pid, auth, &features).await;
    assert_eq!(welcome["t"], "welcome");
    assert_eq!(
        welcome["principal"]["kind"],
        if launch.is_some() { "role" } else { "owner" }
    );
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("owner_pages"))
    );
    client
}

async fn write(client: &mut Client, op: &str, args: Value) -> Value {
    client.mutation(op, args, Uuid::now_v7()).await
}

fn proposal(project: &str) -> Value {
    json!({
        "project_id": project,
        "title": "Release checklist",
        "area": "release",
        "description": "Use the checklist in each release.",
        "options": [
            {"id": "approve", "label": "Approve", "action": "yes"},
            {"id": "revise", "label": "Revise", "action": "rework"}
        ],
        "links": []
    })
}

fn decision(project: &str) -> Value {
    json!({
        "project_id": project, "topics": ["release"], "title": "Choose a checklist",
        "words": "Use one shared checklist.", "date": "2026-01-10", "links": []
    })
}

fn withdraw(project: &str, target: &Value) -> Value {
    json!({
        "project_id": project, "decision_id": target, "words": "Revisit this at the next release.",
        "date": "2026-01-12", "links": []
    })
}

fn conflict(response: &Value, expected: &str) {
    assert_eq!(response["error"]["code"], "conflict", "{response}");
    assert_eq!(
        response["error"]["details"]["reason"], expected,
        "{response}"
    );
    assert_eq!(response["error"]["admitted"], false, "{response}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_answers_and_only_the_asking_role_resubmits() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut desktop = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut desktop).await;
    let (_, pm) = core
        .launch(&mut desktop, &project, &account, "pm", "pm")
        .await;
    let (_, worker) = core
        .launch(&mut desktop, &project, &account, "worker", "worker")
        .await;
    let (_, lead) = core
        .launch(&mut desktop, &project, &account, "lead", "lead")
        .await;
    drop(desktop);
    let mut desktop = connect(&core, None).await;
    let mut pm = connect(&core, Some(&pm)).await;
    let mut worker = connect(&core, Some(&worker)).await;
    let mut lead = connect(&core, Some(&lead)).await;

    reason(
        &write(&mut worker, "proposal.submit", proposal(&project)).await,
        "not_in_set",
    );
    let submitted = write(&mut pm, "proposal.submit", proposal(&project)).await;
    let id = &ok(&submitted)["proposal"]["id"];
    let answer = json!({
        "project_id":project,"proposal_id":id,"round":1,
        "expected_verdict_revision":0,"option_id":"approve","words":"Use the checklist"
    });
    reason(
        &write(&mut pm, "proposal.verdict", answer.clone()).await,
        "owner_only",
    );
    ok(&write(&mut desktop, "proposal.verdict", answer).await);

    let mut next = proposal(&project);
    next.as_object_mut().unwrap().remove("title");
    next.as_object_mut().unwrap().remove("area");
    next["proposal_id"] = id.clone();
    next["expected_round"] = json!(1);
    next["expected_verdict_revision"] = json!(1);
    reason(
        &write(&mut lead, "proposal.submit", next.clone()).await,
        "outside_scope",
    );
    let result = write(&mut pm, "proposal.submit", next).await;
    assert_eq!(ok(&result)["proposal"]["current_round"]["number"], 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_proposal_round_is_announced_once_in_the_chosen_language() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut desktop = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut desktop).await;
    let (_, pm) = core
        .launch(&mut desktop, &project, &account, "pm", "pm")
        .await;
    drop(desktop);
    let mut desktop = connect(&core, None).await;
    let mut pm = connect(&core, Some(&pm)).await;
    let announced = || {
        let trace = core.trace.0.lock().unwrap();
        trace
            .iter()
            .filter(|event| event.stage == Stage::Core("notifications.owner_proposal"))
            .count()
    };

    let request = Uuid::now_v7();
    let submitted = pm
        .mutation("proposal.submit", proposal(&project), request)
        .await;
    let id = ok(&submitted)["proposal"]["id"].clone();
    assert_eq!(announced(), 1);
    // The answer was lost on the way and the same request comes again.
    let repeated = pm
        .mutation("proposal.submit", proposal(&project), request)
        .await;
    assert_eq!(ok(&repeated)["proposal"]["id"], id);
    assert_eq!(announced(), 1);

    let answer = json!({
        "project_id":project,"proposal_id":id,"round":1,
        "expected_verdict_revision":0,"option_id":"revise","words":"Shorten it"
    });
    ok(&write(&mut desktop, "proposal.verdict", answer).await);
    assert_eq!(announced(), 1);
    let mut next = proposal(&project);
    next.as_object_mut().unwrap().remove("title");
    next.as_object_mut().unwrap().remove("area");
    next["proposal_id"] = id;
    next["expected_round"] = json!(1);
    next["expected_verdict_revision"] = json!(1);
    ok(&write(&mut pm, "proposal.submit", next).await);
    assert_eq!(announced(), 2);

    // The core learns the language from the setting the window saves.
    let service = core.service();
    assert_eq!(service.chosen_language(), None);
    for (value, chosen) in [("ru", Some("ru")), ("system", None)] {
        let args = json!({"id":"language","value":value});
        ok(&desktop.req("settings.set", args).await);
        assert_eq!(service.chosen_language().as_deref(), chosen);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_capability_can_read_but_cannot_write_owner_pages_in_either_mode() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut desktop = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut desktop).await;
    let store = core.service().store_handle().unwrap();
    let set_mode = |mode| {
        store
            .lock()
            .unwrap()
            .apply(&[Change::SetAgentMode {
                project: &project,
                mode,
            }])
            .unwrap();
    };
    set_mode(AdapterAgentMode::Single);
    let (_, agent) = core
        .launch(&mut desktop, &project, &account, "agent", "agent")
        .await;
    let mut agent = connect(&core, Some(&agent)).await;
    let decision_id = json!(Uuid::now_v7());
    for mode in [AdapterAgentMode::Team, AdapterAgentMode::Single] {
        set_mode(mode);
        for (op, args) in [
            ("proposal.submit", proposal(&project)),
            ("decision.add", decision(&project)),
            ("decision.withdraw", withdraw(&project, &decision_id)),
        ] {
            reason(&write(&mut agent, op, args).await, "not_in_set");
        }
        let response = agent
            .req("decision.list", json!({"project_id":project}))
            .await;
        assert_eq!(ok(&response)["decisions"], json!([]));
        let response = agent
            .req(
                "proposal.list",
                json!({"project_id":project,"state":"open"}),
            )
            .await;
        assert_eq!(ok(&response)["proposals"], json!([]));
    }
}

/// The list a role gets at connection names the writes the core takes from it and no others.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_pm_and_the_lead_are_told_that_they_may_write_owner_pages() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut desktop = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut desktop).await;
    let mut features = FEATURES.to_vec();
    features.push("owner_pages");
    let writes = ["proposal.submit", "decision.add", "decision.withdraw"];
    for (mode, key, writer) in [
        (AdapterAgentMode::Single, "agent", false),
        (AdapterAgentMode::Team, "pm", true),
        (AdapterAgentMode::Team, "lead", true),
    ] {
        core.service()
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .apply(&[Change::SetAgentMode {
                project: &project,
                mode,
            }])
            .unwrap();
        let (_, launch) = core
            .launch(&mut desktop, &project, &account, key, key)
            .await;
        let auth = json!({"scheme": "role-capability", "proof": read_proof(&launch)});
        let (_client, welcome) = core.hello(launch.pid, Some(auth), &features).await;
        let told: Vec<&str> = welcome["grants"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|grant| grant["ops"].as_array().unwrap())
            .filter_map(Value::as_str)
            .collect();
        assert!(told.contains(&"proposal.list"), "{key}: {told:?}");
        for op in writes {
            assert_eq!(told.contains(&op), writer, "{key} {op}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn decision_writes_refuse_stale_predecessors_and_a_second_withdrawal() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut desktop = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut desktop).await;
    let (_, pm) = core
        .launch(&mut desktop, &project, &account, "pm", "pm")
        .await;
    let mut pm = connect(&core, Some(&pm)).await;
    let first = write(&mut pm, "decision.add", decision(&project)).await;
    let first_id = &ok(&first)["decision"]["id"];

    let mut replacement = decision(&project);
    replacement["replaces"] = first_id.clone();
    let second = write(&mut pm, "decision.add", replacement.clone()).await;
    let second_id = &ok(&second)["decision"]["id"];
    conflict(
        &write(&mut pm, "decision.add", replacement).await,
        "decision_not_head",
    );
    conflict(
        &write(&mut pm, "decision.withdraw", withdraw(&project, first_id)).await,
        "decision_not_head",
    );
    let withdrawn = write(&mut pm, "decision.withdraw", withdraw(&project, second_id)).await;
    let withdrawn_id = &ok(&withdrawn)["decision"]["id"];
    conflict(
        &write(
            &mut pm,
            "decision.withdraw",
            withdraw(&project, withdrawn_id),
        )
        .await,
        "decision_withdrawn",
    );
}
