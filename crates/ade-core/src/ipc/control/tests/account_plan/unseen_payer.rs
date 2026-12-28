//! Antigravity never shows who pays for a session, whatever the person has said of extra charges, so
//! no plan takes it, and a start that names nobody goes as before that answer (accounts.md 3.4).
use super::{
    all_accounts::{can_charge, unchecked, works_on_all},
    failed_answers::agy,
    *,
};
use crate::store::account_plan::AccountPlanMode;

async fn says(owner: &mut Client, account: &Account, overage: &str) {
    let answer = json!({"account_id":account.id, "overage":overage});
    ok(&owner.req("account.update", answer).await);
}

/// A start of one more worker that names the program at most.
fn unnamed(project: &str, key: &str, client: &str) -> Value {
    json!({"project_id":project, "role":{"key":key,"title":key}, "client":client,
        "cwd":{"kind":"project"}, "control":{"set":"worker"}, "prompt":"Count the rows"})
}

/// Event: a new person has Antigravity alone, answers that nothing extra can be charged there, and
/// presses Start: in the form, for the first agent of a new project, or in the roster.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_starts_on_the_only_antigravity_account_whatever_they_said_of_charges() {
    let mut came = Vec::new();
    let mut expected = Vec::new();
    for overage in ["unknown", "none"] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let (only, _, launches) = agy(&core, &mut owner).await;
        says(&mut owner, &only, overage).await;
        works_on_all(&core, &project);

        let mut window = directory_test_picker(&core).await;
        let form = json!({"project_id":project, "target":"new_agent", "client":"antigravity"});
        let form = window.req("account.plan.preview", form).await;
        println!("{overage}, the form: {form}");
        came.push((overage, "the form", ok(&form)["next"]["account_id"].clone()));

        let pm = json!({"key":"pm", "title":"PM", "client":"antigravity", "start":"now"});
        let args = json!({"args":{"name":"Shop", "key":"shop", "code":{"kind":"new"},
            "agent_mode":"team", "roles":[pm]}});
        let wizard = owner.req("project.plan", args).await;
        println!("{overage}, the wizard: {wizard}");
        let first = ok(&wizard)["plan"]["roles"][0]["account_id"].clone();
        came.push((overage, "the wizard", first));

        let mut args = unnamed(&project, "worker", "antigravity");
        args["payment_terms"] = shown_terms(&mut owner, &only).await;
        let pressed = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        println!("{overage}, the press: {pressed}");
        if pressed["ok"] == true {
            assert_account(ok(&pressed), &only);
            launches.recv_timeout(BOUND).unwrap();
            came.push((overage, "the press", json!(only.id)));
        } else {
            came.push((overage, "the press", pressed["error"]["code"].clone()));
        }
        for place in ["the form", "the wizard", "the press"] {
            expected.push((overage, place, json!(only.id)));
        }
    }
    assert_eq!(came, expected, "the answer, the place, the account");
}

/// Event: a PM starts a worker in that project. Nobody can tell adehq who pays there, so the person
/// is asked, with their answer on extra charges and without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_starts_on_antigravity_only_after_the_person_was_asked() {
    let mut came = Vec::new();
    for overage in ["unknown", "none"] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let (only, _, launches) = agy(&core, &mut owner).await;
        says(&mut owner, &only, overage).await;
        // The PM works on an account that starts nobody without its name.
        let seat = unchecked(&core, &mut owner, "seat").await;
        can_charge(&mut owner, &seat).await;
        works_on_all(&core, &project);
        let (_, process) = core
            .launch(&mut owner, &project, &seat.id, "pm", "pm")
            .await;
        let (mut pm, _) = core.capability(&process).await;

        let args = unnamed(&project, "worker", "antigravity");
        let asked = pm
            .mutation("agent.start", args.clone(), Uuid::now_v7())
            .await;
        println!("{overage}, an agent: {asked}");
        let error = &asked["error"];
        let said = (error["code"].clone(), error["details"]["reasons"].clone());
        came.push((overage, said.0, said.1, launches.try_recv().is_ok()));
        let Some(approval) = error["details"]["approval_id"].as_str() else {
            continue;
        };
        let yes = json!({"approval_id":approval, "decision":"approve"});
        ok(&owner.req("control.approval.decide", yes).await);
        pm.id += 1;
        pm.send(
            &json!({"t":"req", "id":pm.id, "op":"agent.start", "op_id":Uuid::now_v7(),
            "approval":{"approval_id":approval}, "args":args}),
        )
        .await;
        assert_account(ok(&pm.read().await), &only);
        launches.recv_timeout(BOUND).unwrap();
    }
    let question = |overage, reasons| (overage, json!("approval_required"), reasons, false);
    let expected = [
        question("unknown", json!(["overage_account", "payer_unknown"])),
        question("none", json!(["payer_unknown"])),
    ];
    assert_eq!(
        came, expected,
        "the answer, the code, why, whether it started"
    );
}

/// A project on all accounts with Antigravity, of whose extra charges nobody knows, and its PM, who
/// works on an account that starts nobody without its name.
async fn beside_a_pm(
    core: &Core,
    owner: &mut Client,
) -> (String, Account, mpsc::Receiver<u32>, Client) {
    a_team(core, owner, "unknown", true).await
}

/// The same with this answer on extra charges, in a project on all accounts or in one that never
/// chose its accounts.
async fn a_team(
    core: &Core,
    owner: &mut Client,
    overage: &str,
    on_all: bool,
) -> (String, Account, mpsc::Receiver<u32>, Client) {
    let project = core.project("team");
    let (only, _, launches) = agy(core, owner).await;
    says(owner, &only, overage).await;
    let seat = unchecked(core, owner, "seat").await;
    can_charge(owner, &seat).await;
    if on_all {
        works_on_all(core, &project);
    }
    let (_, process) = core.launch(owner, &project, &seat.id, "pm", "pm").await;
    let (pm, _) = core.capability(&process).await;
    (project, only, launches, pm)
}

async fn consents(owner: &mut Client, project: &str, account: &Account) {
    let consent = json!({"project_id":project, "account_id":account.id, "allowed":true});
    let given = owner.req("control.overage.set", consent).await;
    assert_eq!(ok(&given)["consents"][0]["in_force"], true, "{given}");
}

/// The person says yes, and the agent sends the same request again.
async fn after_a_yes(
    owner: &mut Client,
    agent: &mut Client,
    (asked, args): (&Value, &Value),
) -> Value {
    let approval = &asked["error"]["details"]["approval_id"];
    let yes = json!({"approval_id":approval, "decision":"approve"});
    ok(&owner.req("control.approval.decide", yes).await);
    agent.id += 1;
    let again = json!({"t":"req", "id":agent.id, "op":"agent.start", "op_id":Uuid::now_v7(),
        "approval":{"approval_id":approval}, "args":args});
    agent.send(&again).await;
    agent.read().await
}

/// Event: a person has allowed the project paid work after the limit on Antigravity, and at night a
/// PM starts two workers there without naming an account. The consent is about extra charges and not
/// about who pays, so each start asks. It counts where the PM names the account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_consent_to_extra_charges_ends_no_question_of_an_unnamed_start_on_antigravity() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, only, launches, mut pm) = beside_a_pm(&core, &mut owner).await;
    let mut named = unnamed(&project, "named", "antigravity");
    named["account_id"] = json!(only.id);
    let asked = pm
        .mutation("agent.start", named.clone(), Uuid::now_v7())
        .await;
    println!("named, no consent: {asked}");
    let error = &asked["error"];
    assert_eq!(error["code"], "approval_required", "{asked}");
    assert_eq!(error["details"]["reasons"], json!(["overage_account"]));

    consents(&mut owner, &project, &only).await;
    for key in ["first", "second"] {
        let args = unnamed(&project, key, "antigravity");
        let asked = pm
            .mutation("agent.start", args.clone(), Uuid::now_v7())
            .await;
        println!("{key}, a consent: {asked}");
        let error = &asked["error"];
        assert_eq!(error["code"], "approval_required", "{key}: {asked}");
        assert_eq!(error["details"]["reasons"], json!(["payer_unknown"]));
        assert!(launches.try_recv().is_err(), "{key} started unasked");
        let started = after_a_yes(&mut owner, &mut pm, (&asked, &args)).await;
        println!("{key}, after the yes: {started}");
        assert_account(ok(&started), &only);
        launches.recv_timeout(BOUND).unwrap();
    }

    let started = pm.mutation("agent.start", named, Uuid::now_v7()).await;
    println!("named, a consent: {started}");
    assert_account(ok(&started), &only);
    launches.recv_timeout(BOUND).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_antigravity_account_that_can_charge_starts_after_approval() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, account, launches, mut pm) = a_team(&core, &mut owner, "possible", true).await;
    let mut args = unnamed(&project, "named", "antigravity");
    args["account_id"] = json!(account.id);

    let asked = pm
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
    assert!(
        asked["error"]["details"]["reasons"]
            .as_array()
            .is_some_and(|reasons| reasons.contains(&json!("overage_account"))),
        "{asked}"
    );
    assert!(launches.try_recv().is_err(), "started before approval");

    let started = after_a_yes(&mut owner, &mut pm, (&asked, &args)).await;
    assert_account(ok(&started), &account);
    launches.recv_timeout(BOUND).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_antigravity_account_that_can_now_charge_needs_a_new_approval() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, account, launches, mut pm) = beside_a_pm(&core, &mut owner).await;
    let mut args = unnamed(&project, "named", "antigravity");
    args["account_id"] = json!(account.id);

    let asked = pm
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
    assert_eq!(
        asked["error"]["details"]["reasons"],
        json!(["overage_account"])
    );
    let approval = &asked["error"]["details"]["approval_id"];
    let yes = json!({"approval_id": approval, "decision": "approve"});
    ok(&owner.req("control.approval.decide", yes).await);
    says(&mut owner, &account, "possible").await;

    pm.id += 1;
    pm.send(
        &json!({"t":"req", "id":pm.id, "op":"agent.start", "op_id":Uuid::now_v7(),
            "approval":{"approval_id":approval}, "args":args}),
    )
    .await;
    let refused = pm.read().await;
    assert_eq!(refused["error"]["code"], "approval_invalid", "{refused}");
    assert_eq!(
        refused["error"]["details"]["reason"], "terms_changed",
        "{refused}"
    );
    assert!(
        refused["error"]["details"]["changed"]
            .as_array()
            .is_some_and(|fields| fields.contains(&json!("overage"))),
        "{refused}"
    );
    assert!(launches.try_recv().is_err(), "started on the old approval");

    let asked_again = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(
        asked_again["error"]["code"], "approval_required",
        "{asked_again}"
    );
    assert_ne!(
        asked_again["error"]["details"]["approval_id"], *approval,
        "{asked_again}"
    );
    assert!(
        asked_again["error"]["details"]["reasons"]
            .as_array()
            .is_some_and(|reasons| reasons.contains(&json!("overage_account"))),
        "{asked_again}"
    );
    assert!(
        launches.try_recv().is_err(),
        "started before the new approval"
    );
}

/// Event: while such a request waits, the person allows paid work after the limit for the account at
/// another request of the project, and then says yes to this one. Who pays was asked from the start,
/// so the consent brings no new question and the yes still holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_consent_given_while_the_request_waits_leaves_its_yes_good() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, only, launches, mut pm) = beside_a_pm(&core, &mut owner).await;
    let args = unnamed(&project, "worker", "antigravity");
    let asked = pm
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
    consents(&mut owner, &project, &only).await;
    assert!(launches.try_recv().is_err());
    let started = after_a_yes(&mut owner, &mut pm, (&asked, &args)).await;
    println!("a consent while it waited: {started}");
    assert_eq!(started["ok"], true, "{started}");
    assert_account(ok(&started), &only);
    launches.recv_timeout(BOUND).unwrap();
}

/// Event: a person has answered about extra charges for Antigravity alone, and starts a worker of
/// Claude Code. The plan cannot take Antigravity, so it keeps nobody from the account of Claude Code
/// that nobody has answered for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_without_extra_charges_hides_no_unchecked_account() {
    let mut came = Vec::new();
    let mut expected = Vec::new();
    // The accounts stand in the plan as they were connected, so each of the two is once the first.
    for antigravity_first in [true, false] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let (free, open, launches) = if antigravity_first {
            let (free, _, launches) = agy(&core, &mut owner).await;
            (free, unchecked(&core, &mut owner, "open").await, launches)
        } else {
            let open = unchecked(&core, &mut owner, "open").await;
            let (free, _, launches) = agy(&core, &mut owner).await;
            (free, open, launches)
        };
        says(&mut owner, &free, "none").await;
        let seat = unchecked(&core, &mut owner, "seat").await;
        can_charge(&mut owner, &seat).await;
        works_on_all(&core, &project);
        let (_, process) = core
            .launch(&mut owner, &project, &seat.id, "pm", "pm")
            .await;
        let (mut pm, _) = core.capability(&process).await;

        let args = unnamed(&project, "worker", "claude_code");
        let pressed = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        println!("Antigravity first {antigravity_first}, a person: {pressed}");
        if pressed["ok"] == true {
            assert_account(ok(&pressed), &open);
            assert_home(&last_launch(&core), &open);
            came.push((antigravity_first, "a person", json!(open.id)));
        } else {
            let code = pressed["error"]["code"].clone();
            came.push((antigravity_first, "a person", code));
        }
        let args = unnamed(&project, "other", "claude_code");
        let asked = pm.mutation("agent.start", args, Uuid::now_v7()).await;
        println!("Antigravity first {antigravity_first}, an agent: {asked}");
        let code = asked["error"]["code"].clone();
        came.push((antigravity_first, "an agent", code));
        assert_no_launch(&core);
        assert!(launches.try_recv().is_err());
        expected.extend([
            (antigravity_first, "a person", json!(open.id)),
            (antigravity_first, "an agent", json!("approval_required")),
        ]);
    }
    assert_eq!(came, expected, "who asks, the open account or the refusal");
}

/// Event: the only account that a plan may take is used up, Antigravity beside it has room and no
/// extra charges, and a person or an agent starts a worker without naming a program. The plan has
/// models of Antigravity for such work, and leaves it out because nobody can tell who pays there.
/// adehq reads no list of its models yet, which would hold it too, so the reason is looked at.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_that_has_no_room_brings_nobody_to_antigravity() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (free, _, launches) = agy(&core, &mut owner).await;
    says(&mut owner, &free, "none").await;
    let checked = unchecked(&core, &mut owner, "checked").await;
    says(&mut owner, &checked, "none").await;
    // The PM works on an account that starts nobody without its name.
    let seat = unchecked(&core, &mut owner, "seat").await;
    can_charge(&mut owner, &seat).await;
    works_on_all(&core, &project);
    let (_, process) = core
        .launch(&mut owner, &project, &seat.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    let by_plan = |key: &str| {
        json!({"project_id":project, "role":{"key":key,"title":key}, "cwd":{"kind":"project"},
            "control":{"set":"worker"}, "prompt":"Count the rows"})
    };

    checked.reading(&core, 100, now() + 3_600_000);
    let mut came = Vec::new();
    for (asker, key, caller) in [
        ("a person", "first", &mut owner),
        ("an agent", "second", &mut pm),
    ] {
        let args = by_plan(key);
        let answer = caller.mutation("agent.start", args, Uuid::now_v7()).await;
        println!("the plan, {asker}: {answer}");
        let candidates = answer["error"]["details"]["candidates"].as_array();
        let mut there = (candidates.into_iter().flatten())
            .filter(|row| row["account_id"] == json!(free.id))
            .peekable();
        let unpaid = json!("billing_unverified");
        let by_payer = there.peek().is_some()
            && there.all(|row| row["reasons"].as_array().unwrap().contains(&unpaid));
        let code = answer["error"]["code"].clone();
        came.push((asker, code, by_payer, launches.try_recv().is_ok()));
    }
    let left_out = |asker| (asker, json!("no_account"), true, false);
    assert_eq!(
        came,
        [left_out("a person"), left_out("an agent")],
        "who asks, the code, whether the payer keeps Antigravity out, whether it started"
    );
    assert_no_launch(&core);

    // With room on the other account the same press goes there.
    checked.reading(&core, 20, now() + 3_600_000);
    let args = by_plan("worker");
    let taken = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_account(ok(&taken), &checked);
    assert_home(&last_launch(&core), &checked);
}

/// A PM starts a worker there without naming an account: the person is asked who pays, nothing
/// starts before the answer, and the yes starts it.
async fn asks_who_pays(
    core: &Core,
    owner: &mut Client,
    (project, only): (&str, &Account),
    (launches, pm): (&mpsc::Receiver<u32>, &mut Client),
) {
    let service = core.service();
    let store = service.store_handle().unwrap();
    let saved = store.lock().unwrap().project_account_plan(project).unwrap();
    assert_ne!(
        saved.mode,
        AccountPlanMode::Managed,
        "it chose its accounts"
    );
    let args = unnamed(project, "worker", "antigravity");
    let asked = pm
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    println!("no chosen accounts, an agent: {asked}");
    let error = &asked["error"];
    let came = (
        error["code"].clone(),
        error["details"]["reasons"].clone(),
        launches.try_recv().is_ok(),
    );
    let question = (json!("approval_required"), json!(["payer_unknown"]), false);
    assert_eq!(came, question, "the code, why, whether it started");
    let started = after_a_yes(owner, pm, (&asked, &args)).await;
    assert_account(ok(&started), only);
    launches.recv_timeout(BOUND).unwrap();
}

/// Event: a project from before the choice of accounts, or one where the person never made it. They
/// allowed it paid work after the limit on Antigravity, and at night a PM starts a worker there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_consent_ends_no_question_in_a_project_that_never_chose_its_accounts() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, only, launches, mut pm) = a_team(&core, &mut owner, "unknown", false).await;
    consents(&mut owner, &project, &only).await;
    let there = (&*project, &only);
    asks_who_pays(&core, &mut owner, there, (&launches, &mut pm)).await;
}

/// Event: the same project, whose person said that nothing extra can be charged on Antigravity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_extra_charges_end_no_question_in_a_project_that_never_chose_its_accounts() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, only, launches, mut pm) = a_team(&core, &mut owner, "none", false).await;
    let there = (&*project, &only);
    asks_who_pays(&core, &mut owner, there, (&launches, &mut pm)).await;
}

/// The person starts a worker on Antigravity, by the account's name or without it, and is not asked.
pub(super) async fn the_person_starts(
    owner: &mut Client,
    project: &str,
    launches: &mpsc::Receiver<u32>,
    (only, named): (&Account, bool),
) -> Value {
    let mut args = unnamed(project, "worker", "antigravity");
    if named {
        args["account_id"] = json!(only.id);
    }
    args["payment_terms"] = shown_terms(owner, only).await;
    let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    println!("the person, by name {named}: {started}");
    assert_account(ok(&started), only);
    launches.recv_timeout(BOUND).unwrap();
    ok(&started).clone()
}

pub(super) async fn shown_terms(owner: &mut Client, account: &Account) -> Value {
    let listed = owner.req("account.list", json!({})).await;
    ok(&listed)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == account.id)
        .expect("the account is in the registry")["payment_terms"]
        .clone()
}

async fn restarts(agent: &mut Client, started: &Value, generation: u64, session: &str) -> Value {
    let args = json!({"role_id":started["role"]["id"], "expect_generation":generation,
        "session":session, "grace_ms":0});
    let answer = agent.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    println!("generation {generation}, {session}: {answer}");
    answer
}

/// The agent's session is proven and has its record, so it can go on.
pub(super) async fn has_a_session(core: &Core, account: &Account, terminal: &Value) -> String {
    let session = Uuid::now_v7().to_string();
    let logs = (account.home.join("brain").join(&session)).join(".system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(logs.join("transcript.jsonl"), "").unwrap();
    let payload = json!({"conversationId":session, "rootConversationId":session});
    let report = serde_json::from_value(json!({
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"antigravity_hook", "event":"SessionStart",
        "payload_bytes":payload.to_string().len(), "payload":payload, "truncated":false
    }))
    .unwrap();
    let service = core.service();
    let outcome = service.pty.adapter_report(&service, &report, None);
    assert!(matches!(outcome, crate::agents::ReportOutcome::Accepted));
    wait("a session that can go on", || {
        (adapter(core, terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    session
}

async fn assert_nobody_is_asked(owner: &mut Client, project: &str) {
    let args = json!({"project_id":project});
    let asked = owner.req("control.approval.list", args).await;
    assert_eq!(ok(&asked)["approvals"], json!([]), "{asked}");
}

/// How the generation began, and with which session.
fn began(core: &Core, started: &Value, generation: u64) -> (Value, Value) {
    let terminal = json!({"id":started["terminal"]["id"], "generation":generation});
    let binding = adapter(core, &terminal).unwrap()["binding"].clone();
    let id = binding["session"]["id"].clone();
    (binding["session_mode"].clone(), id)
}

/// Event: a person chose Antigravity for this very role, and later the PM starts it afresh. The
/// choice names the account, in a project that never chose its accounts as in any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_the_person_chose_for_the_role_is_not_asked_about() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, only, launches, mut pm) = a_team(&core, &mut owner, "none", false).await;
    let started = the_person_starts(&mut owner, &project, &launches, (&only, true)).await;
    let afresh = restarts(&mut pm, &started, 1, "new").await;
    assert_eq!(afresh["ok"], true, "the person's choice was asked about");
    assert_account(ok(&afresh), &only);
    launches.recv_timeout(BOUND).unwrap();
    assert_nobody_is_asked(&mut owner, &project).await;
}

/// Event: a person starts a worker and leaves the account to adehq, and the PM restarts it twice.
/// With its session the agent goes on where it already works. A new session is a new start, and
/// nobody has named an account for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_goes_on_with_a_session_unasked_and_asks_for_a_new_one() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, only, launches, mut pm) = a_team(&core, &mut owner, "none", false).await;
    let started = the_person_starts(&mut owner, &project, &launches, (&only, false)).await;
    let session = has_a_session(&core, &only, &started["terminal"]).await;

    let resumed = restarts(&mut pm, &started, 1, "resume").await;
    assert_eq!(
        resumed["ok"], true,
        "a session that goes on was asked about"
    );
    assert_account(ok(&resumed), &only);
    launches.recv_timeout(BOUND).unwrap();
    let same = (json!("resume"), json!(session));
    assert_eq!(began(&core, &started, 2), same);
    assert_nobody_is_asked(&mut owner, &project).await;

    let asked = restarts(&mut pm, &started, 2, "new").await;
    let error = &asked["error"];
    assert_eq!(error["code"], "approval_required", "{asked}");
    assert_eq!(error["details"]["reasons"], json!(["payer_unknown"]));
    assert!(launches.try_recv().is_err(), "it started unasked");
}

/// Event: the PM brings an agent back, and once more before it has said a word there. The client has
/// not named the session yet, and the agent still goes on where it worked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_has_said_nothing_since_its_return_goes_on_unasked() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, only, launches, mut pm) = a_team(&core, &mut owner, "none", false).await;
    let started = the_person_starts(&mut owner, &project, &launches, (&only, false)).await;
    let session = has_a_session(&core, &only, &started["terminal"]).await;
    let same = (json!("resume"), json!(session));
    for generation in [1, 2] {
        let resumed = restarts(&mut pm, &started, generation, "resume").await;
        assert_eq!(
            resumed["ok"], true,
            "generation {generation} was asked about"
        );
        assert_account(ok(&resumed), &only);
        launches.recv_timeout(BOUND).unwrap();
        assert_eq!(began(&core, &started, generation + 1), same);
        let terminal = json!({"id":started["terminal"]["id"], "generation":generation + 1});
        let binding = &adapter(&core, &terminal).unwrap()["binding"];
        assert_eq!(binding["session"]["verification"], "pending", "it spoke");
    }
    assert_nobody_is_asked(&mut owner, &project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pristine_antigravity_resume_checks_credits_again() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, account, launches, mut pm) = a_team(&core, &mut owner, "none", false).await;
    let started = the_person_starts(&mut owner, &project, &launches, (&account, false)).await;
    has_a_session(&core, &account, &started["terminal"]).await;
    let resumed = restarts(&mut pm, &started, 1, "resume").await;
    let idle = ok(&resumed);
    launches.recv_timeout(BOUND).unwrap();
    let binding = adapter(&core, &idle["terminal"]).unwrap();
    assert_eq!(binding["binding"]["session"]["verification"], "pending");

    fs::write(
        account.home.join("settings.json"),
        r#"{"useG1Credits":true}"#,
    )
    .unwrap();
    let asked = restarts(&mut pm, &started, 2, "resume").await;

    assert_asking_about_antigravity(&mut owner, &project, &account, &asked).await;
    assert!(launches.try_recv().is_err());
    assert!(terminal_generation(&core, &started["terminal"], 3).is_none());
}

async fn assert_asking_about_antigravity(
    owner: &mut Client,
    project: &str,
    account: &Account,
    reply: &Value,
) -> Value {
    let error = &reply["error"];
    assert_eq!(error["code"], "approval_required", "{reply}");
    assert!(
        error["details"]["reasons"]
            .as_array()
            .is_some_and(|reasons| reasons.contains(&json!("payer_unknown"))),
        "{reply}"
    );
    let cards = owner
        .req("control.approval.list", json!({"project_id":project}))
        .await;
    let card = ok(&cards)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["id"] == error["details"]["approval_id"] && card["state"] == "pending")
        .unwrap_or_else(|| panic!("the request is missing from Waiting for you: {cards}"));
    assert_eq!(card["subject"]["terms"]["account_id"], account.id);
    card.clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_antigravity_account_needs_current_proof_for_a_start_and_a_new_session() {
    for google_cloud in [false, true] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let (project, account, launches, mut pm) = a_team(&core, &mut owner, "none", false).await;
        let first = the_person_starts(&mut owner, &project, &launches, (&account, true)).await;
        says(&mut owner, &account, "possible").await;
        consents(&mut owner, &project, &account).await;
        if google_cloud {
            let directory = core.service().platform.paths.home().join(".gemini/config");
            fs::create_dir_all(&directory).unwrap();
            fs::write(
                directory.join("config.json"),
                r#"{"userSettings":{"enableAdc":true}}"#,
            )
            .unwrap();
        } else {
            fs::write(
                account.home.join("settings.json"),
                r#"{"useG1Credits":true}"#,
            )
            .unwrap();
        }

        let asked = restarts(&mut pm, &first, 1, "new").await;
        let card = assert_asking_about_antigravity(&mut owner, &project, &account, &asked).await;
        if google_cloud {
            assert_eq!(
                card["subject"]["terms"]["paid_elsewhere"]["path"],
                "~/.gemini/config/config.json"
            );
        }
        assert!(terminal_generation(&core, &first["terminal"], 1).is_some());
        assert!(launches.try_recv().is_err());

        let stopped = owner
            .mutation("agent.stop", stop(&first), Uuid::now_v7())
            .await;
        ok(&stopped);
        let r = pm
            .mutation(
                "agent.start",
                unnamed(&project, "worker", "antigravity"),
                Uuid::now_v7(),
            )
            .await;
        assert_asking_about_antigravity(&mut owner, &project, &account, &r).await;
        assert!(launches.try_recv().is_err());
        assert!(terminal_generation(&core, &first["terminal"], 2).is_none());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_antigravity_account_starts_unasked_with_credits_pinned_off() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, account, launches, mut pm) = a_team(&core, &mut owner, "none", false).await;
    let first = the_person_starts(&mut owner, &project, &launches, (&account, true)).await;
    let stopped = owner
        .mutation("agent.stop", stop(&first), Uuid::now_v7())
        .await;
    ok(&stopped);
    let (sent, settings) = mpsc::channel();
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"1.5.32\n").unwrap();
            } else if args == ["usage", "--json"] {
                ctx.write_out(&super::failed_answers::agy_usage()).unwrap();
            } else {
                let path = &args
                    .windows(2)
                    .find(|pair| pair[0] == "--settings")
                    .unwrap()[1];
                let config: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
                sent.send(config).unwrap();
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, BOUND)
                {}
            }
        }),
    );

    let started = pm
        .mutation(
            "agent.start",
            unnamed(&project, "worker", "antigravity"),
            Uuid::now_v7(),
        )
        .await;
    assert_account(ok(&started), &account);
    assert_eq!(settings.recv_timeout(BOUND).unwrap()["useG1Credits"], false);
    assert_nobody_is_asked(&mut owner, &project).await;
}

/// The worker waits for its person, on a client that was too old for adehq when it started.
fn waits_on_an_old_client(core: &Core, terminal: &Value) {
    let shared = core.service().store_handle().unwrap();
    let _store = shared.lock().unwrap();
    let change = "UPDATE generations SET launch = json_set(launch,
          '$.adapter.binding.state', 'waiting_input',
          '$.adapter.binding.notes', json('[\"unsupported_version\"]'))
        WHERE terminal_id = ?1 AND n = 1";
    let changed = core.db().execute(change, [terminal["id"].as_str()]);
    assert_eq!(changed.unwrap(), 1);
}

/// Event: Antigravity was too old for adehq when a worker started there. The person updates it,
/// closes adehq with a stop of all agents and opens it again. adehq cannot go on with that session,
/// so it opens a new one itself on the same account. No agent asked for that start: it asks nobody
/// and leaves nobody out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_session_that_adehq_opens_after_a_restart_asks_nobody() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (only, _, launches) = agy(&core, &mut owner).await;
    let started = the_person_starts(&mut owner, &project, &launches, (&only, false)).await;
    waits_on_an_old_client(&core, &started["terminal"]);
    let closed = owner
        .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
        .await;
    assert_eq!(ok(&closed)["failures"], json!([]), "{closed}");
    assert_eq!(ok(&closed)["stopped"][0]["interrupted"], false, "{closed}");
    core.restart();
    let mut owner = core.owner().await;
    let status = owner.req("core.status", json!({})).await;
    let back = &ok(&status)["restore_summary"];
    println!("after the restart: {back}");
    assert_eq!(back[0]["state"], "started_new", "{back}");
    launches
        .recv_timeout(BOUND)
        .expect("the worker is left lying");
    assert_eq!(began(&core, &started, 2).0, "new");
    let account: String = core
        .db()
        .query_row(
            "SELECT json_extract(launch, '$.account_id') FROM generations
             WHERE terminal_id = ?1 AND n = 2",
            [started["terminal"]["id"].as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(account, only.id);
    assert_nobody_is_asked(&mut owner, &project).await;
}

async fn reopen_antigravity_without_subscription_proof(kind: crate::wire::accounts::AccountKind) {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, replies, launches) =
        super::failed_answers::agy_with_kind(&core, &mut owner, kind).await;
    let started = the_person_starts(&mut owner, &project, &launches, (&account, true)).await;
    waits_on_an_old_client(&core, &started["terminal"]);
    let closed = owner
        .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
        .await;
    assert_eq!(ok(&closed)["failures"], json!([]), "{closed}");
    replies.store(1, Ordering::Release);

    core.restart();
    let mut owner = core.owner().await;
    let status = owner.req("core.status", json!({})).await;
    let back = &ok(&status)["restore_summary"];
    assert_eq!(
        back[0]["state"], "started_new",
        "reopening the window must bring the agent back on {kind:?}: {back}"
    );
    launches.recv_timeout(BOUND).unwrap();
    assert_eq!(began(&core, &started, 2).0, "new");
    assert_eq!(
        replies.load(Ordering::Acquire),
        1,
        "reopening the window must not ask for subscription proof"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reopening_the_window_brings_back_antigravity_on_a_key() {
    reopen_antigravity_without_subscription_proof(crate::wire::accounts::AccountKind::ApiKey).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reopening_the_window_brings_back_antigravity_without_a_quota_reply() {
    reopen_antigravity_without_subscription_proof(crate::wire::accounts::AccountKind::Subscription)
        .await;
}

/// Event: the computer restarts while a worker works on Antigravity and is to come back by itself.
/// A recovery takes no account there, whatever was said of it. It asks nobody and starts nothing, and
/// the person sees at the role that it was not brought back and why, and is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_on_antigravity_asks_nobody() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let (project, only, launches, _pm) = a_team(&core, &mut owner, "none", false).await;
    let started = the_person_starts(&mut owner, &project, &launches, (&only, false)).await;
    has_a_session(&core, &only, &started["terminal"]).await;
    // The person enables Google Cloud after starting the conversation.
    let home = core.service().platform.paths.home().join(".gemini/config");
    fs::create_dir_all(&home).unwrap();
    fs::write(
        home.join("config.json"),
        r#"{"userSettings":{"enableAdc":true}}"#,
    )
    .unwrap();
    reboot_policy(&mut owner, &started).await;
    core.restart();
    let mut owner = core.owner().await;
    let last = wait_recovery(&mut owner, &project, &started, "failed").await;
    let shown = (&last["cause"], &last["reason"]);
    assert_eq!(shown, (&json!("reboot"), &json!("billing_route")), "{last}");
    let args = json!({"role_id":started["role"]["id"]});
    let history = owner.req("role.recovery.history", args).await;
    let told = (ok(&history)["entries"].as_array().unwrap().iter())
        .filter(|entry| entry["kind"] == "owner_notice" && entry["reason"] == "billing_route")
        .count();
    assert_eq!(told, 1, "{history}");
    assert_nobody_is_asked(&mut owner, &project).await;
    assert!(launches.try_recv().is_err());
    assert!(terminal_generation(&core, &started["terminal"], 2).is_none());
}

/// A reboot can restore a verified Antigravity conversation on its original subscription.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reboot_recovers_antigravity_when_the_subscription_is_proved() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let (project, account, launches, _pm) = a_team(&core, &mut owner, "none", false).await;
    fs::write(
        account.home.join("settings.json"),
        r#"{"useG1Credits":false}"#,
    )
    .unwrap();
    let started = the_person_starts(&mut owner, &project, &launches, (&account, true)).await;
    let session = has_a_session(&core, &account, &started["terminal"]).await;
    reboot_policy(&mut owner, &started).await;

    core.restart();
    let mut owner = core.owner().await;
    let deadline = Instant::now() + BOUND;
    let launched = loop {
        let response = owner.req("role.list", json!({"project_id":project})).await;
        let roles = ok(&response)["roles"].as_array().unwrap();
        let role = roles
            .iter()
            .find(|role| role["id"] == started["role"]["id"])
            .unwrap();
        let last = &role["recovery"]["last"];
        let resumed = terminal_generation(&core, &started["terminal"], 2).is_some();
        if resumed || last["outcome"] == "failed" || Instant::now() >= deadline {
            break (resumed, last["reason"].clone());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(
        launched,
        (true, Value::Null),
        "the proved subscription should resume"
    );
    launches.recv_timeout(BOUND).unwrap();
    assert_eq!(began(&core, &started, 2), (json!("resume"), json!(session)));
    assert_nobody_is_asked(&mut owner, &project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reboot_does_not_start_an_antigravity_account_with_an_open_charge_answer() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let (project, account, launches, _pm) = a_team(&core, &mut owner, "unknown", false).await;
    let started = the_person_starts(&mut owner, &project, &launches, (&account, true)).await;
    has_a_session(&core, &account, &started["terminal"]).await;
    reboot_policy(&mut owner, &started).await;

    core.restart();
    let mut owner = core.owner().await;
    let last = wait_recovery(&mut owner, &project, &started, "failed").await;
    assert_eq!(last["reason"], "extra_charges_unchecked", "{last}");
    assert!(launches.try_recv().is_err());
    assert!(terminal_generation(&core, &started["terminal"], 2).is_none());
    assert_nobody_is_asked(&mut owner, &project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_retries_after_antigravity_does_not_confirm_the_subscription() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, replies, launches) = agy(&core, &mut owner).await;
    let started = the_person_starts(&mut owner, &project, &launches, (&account, true)).await;
    let session = has_a_session(&core, &account, &started["terminal"]).await;
    reboot_policy(&mut owner, &started).await;
    replies.store(1, Ordering::Release);
    core.restart();

    let mut owner = core.owner().await;
    let deadline = Instant::now() + BOUND;
    let waiting = loop {
        let response = owner.req("role.list", json!({"project_id":project})).await;
        let roles = ok(&response)["roles"].as_array().unwrap();
        let role = roles
            .iter()
            .find(|role| role["id"] == started["role"]["id"])
            .unwrap();
        let recovery = &role["recovery"];
        let reason = &recovery["waiting"];
        if !reason.is_null()
            || recovery["last"]["outcome"] == "failed"
            || Instant::now() >= deadline
        {
            break recovery.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(
        waiting["waiting"], "antigravity_subscription_unverified",
        "the stopped tab needs the wait reason that promises a retry: {waiting}"
    );
    assert!(launches.try_recv().is_err());

    let due: i64 = core
        .db()
        .query_row(
            "SELECT due_at FROM recovery_episodes WHERE role_id = ?1 AND state = 'waiting'",
            [started["role"]["id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        due > now() + BOUND.as_millis() as i64,
        "the next scheduled try must be later"
    );

    replies.store(0, Ordering::Release);
    let checked = owner
        .req("account.check_sign_in", json!({"account_id": account.id}))
        .await;
    assert_eq!(ok(&checked)["account"]["sign_in"]["state"], "signed_in");
    let deadline = Instant::now() + BOUND;
    while terminal_generation(&core, &started["terminal"], 2).is_none() && Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        terminal_generation(&core, &started["terminal"], 2).is_some(),
        "the successful sign-in check should wake recovery before the next scheduled try"
    );
    launches.recv_timeout(BOUND).unwrap();
    assert_eq!(began(&core, &started, 2), (json!("resume"), json!(session)));
    assert_nobody_is_asked(&mut owner, &project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approving_a_promotion_does_not_approve_new_antigravity_charges() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, account, launches, mut pm) = a_team(&core, &mut owner, "none", false).await;
    let started = the_person_starts(&mut owner, &project, &launches, (&account, true)).await;
    has_a_session(&core, &account, &started["terminal"]).await;
    ok(&owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await);

    let args = json!({
        "project_id":project,"role":{"key":started["role"]["key"]},"control":{"set":"lead"}
    });
    let first = pm
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(first["error"]["code"], "approval_required", "{first}");
    assert_eq!(
        first["error"]["details"]["reasons"],
        json!(["standing_role"]),
        "{first}"
    );
    fs::write(
        account.home.join("settings.json"),
        r#"{"useG1Credits":true}"#,
    )
    .unwrap();
    let refused = after_a_yes(&mut owner, &mut pm, (&first, &args)).await;
    assert_eq!(
        refused["error"]["details"]["reason"], "terms_changed",
        "{refused}"
    );

    let asked = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    let card = assert_asking_about_antigravity(&mut owner, &project, &account, &asked).await;
    assert!(
        card["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("standing_role")),
        "{card}"
    );
    assert!(launches.try_recv().is_err());
    assert!(terminal_generation(&core, &started["terminal"], 2).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_request_discloses_google_cloud_and_cannot_reuse_the_yes_for_credits() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (project, account, launches, mut pm) = a_team(&core, &mut owner, "none", false).await;
    let directory = core.service().platform.paths.home().join(".gemini/config");
    fs::create_dir_all(&directory).unwrap();
    let config = directory.join("config.json");
    fs::write(&config, r#"{"userSettings":{"enableAdc":true}}"#).unwrap();
    let mut args = unnamed(&project, "cloud", "antigravity");
    args["account_id"] = json!(account.id);
    let asked = pm
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    let card = assert_asking_about_antigravity(&mut owner, &project, &account, &asked).await;
    assert_eq!(
        card["subject"]["terms"]["paid_elsewhere"]["path"], "~/.gemini/config/config.json",
        "{card}"
    );
    let started = after_a_yes(&mut owner, &mut pm, (&asked, &args)).await;
    assert_account(ok(&started), &account);
    launches.recv_timeout(BOUND).unwrap();

    fs::write(config, r#"{"userSettings":{"enableAdc":false}}"#).unwrap();
    fs::write(
        account.home.join("settings.json"),
        r#"{"useG1Credits":true}"#,
    )
    .unwrap();
    let asked = restarts(&mut pm, ok(&started), 1, "new").await;
    let card = assert_asking_about_antigravity(&mut owner, &project, &account, &asked).await;
    assert_eq!(
        card["reasons"],
        json!(["overage_account", "payer_unknown"]),
        "{card}"
    );
    assert_eq!(
        card["subject"]["terms"]["paid_elsewhere"],
        json!({"kind":"way"}),
        "{card}"
    );
    assert!(launches.try_recv().is_err());
}
