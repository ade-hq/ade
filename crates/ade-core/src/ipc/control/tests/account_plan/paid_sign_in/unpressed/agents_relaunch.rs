//! An agent asks to start an idle worker again: a PM makes it the lead, which a person approves, or
//! sends it on. Neither is a yes to money: at a limit nothing starts, and the worker stays as it is.
use super::*;

mod refused_starts;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asks {
    Promotion,
    Relaunch,
}

/// What stands against the approved start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Limit {
    /// adehq knows it before the start.
    UsedUp,
    /// The account can be asked, and no answer says anything of it.
    Unknown,
    /// Only the question who pays, right before the start, brings it.
    UsedUpSince,
}

async fn a_refused_start_leaves_the_worker_as_it_is(asks: Asks, limit: Limit) {
    refuses(asks, limit, true).await;
}

/// The task that the promotion hands over, and the start, which a person has approved if it needs that.
async fn asked_for(
    case: &mut Case,
    pm: &mut Client,
    worker: &Working,
    asks: Asks,
) -> (Value, Uuid, Value) {
    let create = json!({"project_id":case.project, "kind":"routine",
        "title":"Coordinate the next task"});
    let created = pm.mutation("task.create", create, Uuid::now_v7()).await;
    let task = ok(&created)["task"]["id"].clone();
    let op_id = Uuid::now_v7();
    let request = if asks == Asks::Promotion {
        let args = json!({"project_id":case.project, "role":{"key":"worker"},
            "control":{"set":"lead"}, "task":{"task_id":task, "purpose":"lead"}});
        let asked = pm.mutation("agent.start", args.clone(), op_id).await;
        assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
        let approval = &asked["error"]["details"]["approval_id"];
        let yes = json!({"approval_id":approval, "decision":"approve"});
        ok(&case.owner.req("control.approval.decide", yes).await);
        json!({"op":"agent.start", "approval":{"approval_id":approval}, "args":args})
    } else {
        let named = json!({"session":"resume", "client":"claude_code", "account_id":case.own.id});
        json!({"op":"agent.relaunch", "args":worker.args(1, named)})
    };
    (task, op_id, request)
}

/// `planned`: the project has a plan of accounts.
async fn refuses(asks: Asks, limit: Limit, planned: bool) {
    let (mut case, mut pm, worker) = Case::with_an_agent(AccountClient::ClaudeCode).await;
    if !planned {
        leave_the_plan(&mut case, Road::InNoPlanResumed).await;
    }
    let (task, op_id, mut request) = asked_for(&mut case, &mut pm, &worker, asks).await;

    let mut reason = "vendor_limit_reached";
    match limit {
        Limit::UsedUp => case.own.reading(&case.core, 100, now() + HOUR),
        Limit::Unknown => {
            reason = "vendor_limit_unknown";
            *case.answer.lock().unwrap() = Some(NO_LIMITS);
            let handle = store(&case.core);
            let _held = handle.lock().unwrap();
            let forget = "DELETE FROM account_readings WHERE account_id = ?1";
            case.core.db().execute(forget, [&case.own.id]).unwrap();
        }
        Limit::UsedUpSince => {
            // The answer from before no longer proves who is signed in, and its room still counts.
            case.core.service().accounts.proofs.age(2 * MINUTE);
            (case.own).reading_at(&case.core, 20, now() + HOUR, now() - 2 * MINUTE);
            *case.answer.lock().unwrap() = Some(USED_UP);
        }
    }
    let questions = asked_limits(&case.own);
    pm.id += 1;
    request["t"] = json!("req");
    request["id"] = json!(pm.id);
    request["op_id"] = json!(op_id);
    pm.send(&request).await;
    let refused = pm.read().await;
    println!("ADE1108 {asks:?} by an agent, {limit:?}, a plan {planned}: {refused}");
    let asked = asked_limits(&case.own) - questions;
    if limit == Limit::Unknown {
        assert_eq!(asked, 1, "{asks:?}: the unknown account is askable");
    } else {
        assert_eq!(asked > 0, limit == Limit::UsedUpSince, "{limit:?}");
    }

    // Nobody has started and the worker still runs. The agent that asked is told why.
    assert_eq!(refused["ok"], false, "{limit:?} started: {refused}");
    case.nobody_launched();
    assert!(
        terminal_generation(&case.core, worker.terminal(), 1).is_some(),
        "the old agent is gone, {asks:?}, {limit:?}: {refused}"
    );
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], reason, "{refused}");
    assert_eq!(details["account_id"], case.own.id, "{refused}");
    if limit != Limit::Unknown {
        assert!(details["resets_at"].is_string(), "{refused}");
    }
    let list = json!({"project_id":case.project});
    let roles = case.owner.req("role.list", list).await;
    let roles = ok(&roles)["roles"].as_array().unwrap();
    let role = (roles.iter()).find(|role| role["id"] == worker.started["role"]["id"]);
    assert_eq!(role.unwrap()["control"]["set"], "worker", "{limit:?}");
    let get = json!({"task":{"task_id":task}});
    let kept = case.owner.req("task.get", get).await;
    let assignments = ok(&kept)["task"]["assignments"].as_array().unwrap();
    assert!(
        assignments.iter().all(|row| row["purpose"] != "lead"),
        "{limit:?} handed the task over: {kept}"
    );

    // The person's own press gets the usual question, and the worker still runs.
    let press = worker.args(1, json!({"session":"resume"}));
    let press = (case.owner)
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;
    println!("ADE1108 the person's press after it, {limit:?}: {press}");
    let question = if limit == Limit::Unknown {
        "confirm_unknown_limit"
    } else {
        "confirm_full_limit"
    };
    assert!(press["error"]["details"][question].is_object(), "{press}");
    case.nobody_launched();
    assert!(terminal_generation(&case.core, worker.terminal(), 1).is_some());

    // An answer with room ends the refusal by itself.
    *case.answer.lock().unwrap() = Some("claude.ai");
    case.own.reading(&case.core, 20, now() + HOUR);
    let named = json!({"session":"resume", "client":"claude_code", "account_id":case.own.id});
    let again = worker.relaunch(&mut pm, 1, named).await;
    ok(&again);
    assert_resume(&case.launched(), &case.own, &worker.launch);
}

const ASKS: [Asks; 2] = [Asks::Promotion, Asks::Relaunch];

/// adehq knows of the used-up limit before the start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_of_an_agent_at_a_used_up_limit_leaves_the_worker_as_it_is() {
    for asks in ASKS {
        a_refused_start_leaves_the_worker_as_it_is(asks, Limit::UsedUp).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_of_an_agent_at_an_unknown_limit_leaves_the_worker_as_it_is() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // Nobody can ask the account there, and such an unknown limit holds no start of an agent.
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    for asks in ASKS {
        a_refused_start_leaves_the_worker_as_it_is(asks, Limit::Unknown).await;
    }
}

/// Event: a person approves, and by then the last answer is two minutes old. The client is asked who
/// pays and says that the limit is used up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_promotion_that_learns_of_the_used_up_limit_leaves_the_worker_as_it_is() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // Nobody asks for the limits there.
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    a_refused_start_leaves_the_worker_as_it_is(Asks::Promotion, Limit::UsedUpSince).await;
}

/// The same where an agent sends the worker on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relaunch_that_learns_of_the_used_up_limit_leaves_the_worker_as_it_is() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // Nobody asks for the limits there.
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    a_refused_start_leaves_the_worker_as_it_is(Asks::Relaunch, Limit::UsedUpSince).await;
}

/// The same in a project without a plan of accounts. An answer with room ends the refusal by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_plan_a_used_up_limit_holds_a_start_of_an_agent_too() {
    for asks in ASKS {
        refuses(asks, Limit::UsedUp, false).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_plan_a_relaunch_that_learns_of_the_used_up_limit_leaves_the_worker_too() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // Nobody asks for the limits there.
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    for asks in ASKS {
        refuses(asks, Limit::UsedUpSince, false).await;
    }
}

/// What became of the project's consent to paid work on the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Consent {
    InForce,
    Withdrawn,
    /// The account has no extra charges any more, so nothing can be paid past its limit.
    NothingToPay,
    InAPlan,
}

/// The person has allowed paid work after the limit on this account in this project. That is a yes to
/// a start of an agent past a used-up limit, as long as it holds and such work is possible.
async fn past_the_limit(asks: Asks, consent: Consent) {
    let (mut case, mut pm, worker) = Case::with_an_agent(AccountClient::ClaudeCode).await;
    if consent != Consent::InAPlan {
        leave_the_plan(&mut case, Road::InNoPlanResumed).await;
    }
    let (by_plan, _) = methods(AccountClient::ClaudeCode);
    let charges = |overage| ("subscription", overage, Some(by_plan));
    stands(&case.core, &case.own, charges("possible"));
    let args = |allowed: bool| json!({"project_id":case.project, "account_id":case.own.id, "allowed":allowed});
    let given = case.owner.req("control.overage.set", args(true)).await;
    assert_eq!(ok(&given)["consents"][0]["in_force"], true, "{given}");
    match consent {
        Consent::InForce | Consent::InAPlan => {}
        Consent::Withdrawn => {
            let taken = case.owner.req("control.overage.set", args(false)).await;
            assert_eq!(ok(&taken)["consents"], json!([]), "{taken}");
        }
        Consent::NothingToPay => stands(&case.core, &case.own, charges("none")),
    }
    let (_, op_id, mut request) = asked_for(&mut case, &mut pm, &worker, asks).await;
    let reset = now() + HOUR;
    case.own.reading(&case.core, 100, reset);
    pm.id += 1;
    request["t"] = json!("req");
    request["id"] = json!(pm.id);
    request["op_id"] = json!(op_id);
    pm.send(&request).await;
    let answer = pm.read().await;
    println!("ADE1108 {asks:?} by an agent at a used-up limit, the consent {consent:?}: {answer}");
    if consent == Consent::InForce {
        let started = ok(&answer);
        assert_account(started, &case.own);
        assert_eq!(started["terminal"]["generation"], 2, "{answer}");
        assert_resume(&case.launched(), &case.own, &worker.launch);
        case.nobody_launched();
        return;
    }
    assert_eq!(answer["ok"], false, "{consent:?} started: {answer}");
    case.nobody_launched();
    assert!(
        terminal_generation(&case.core, worker.terminal(), 1).is_some(),
        "the old agent is gone, {asks:?}, {consent:?}: {answer}"
    );
    if consent != Consent::InAPlan {
        let details = &answer["error"]["details"];
        assert_eq!(details["reason"], "vendor_limit_reached", "{answer}");
        assert_eq!(details["account_id"], case.own.id, "{answer}");
        assert_eq!(details["resets_at"], timestamp(reset), "{answer}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_consent_to_paid_work_lets_an_agents_start_past_a_used_up_limit() {
    for asks in ASKS {
        past_the_limit(asks, Consent::InForce).await;
    }
}

/// Event: the person takes the consent back, and the agent asks after that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_withdrawn_consent_lets_no_agents_start_past_a_used_up_limit() {
    for asks in ASKS {
        past_the_limit(asks, Consent::Withdrawn).await;
    }
}

/// Event: the person has turned extra charges off at the vendor since. The agent would only stop again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_consent_with_nothing_to_pay_lets_no_agents_start_past_a_used_up_limit() {
    for asks in ASKS {
        past_the_limit(asks, Consent::NothingToPay).await;
    }
}

/// A plan of accounts keeps the vendor's limit, whatever the project allows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_a_plan_a_consent_lets_no_agents_start_past_a_used_up_limit() {
    past_the_limit(Asks::Relaunch, Consent::InAPlan).await;
}

/// Event: the limit is used up between the last check of an agent's start and the end of the old agent.
/// The start is refused all the same, and the role stands with its session for the person's press.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_refused_after_the_stop_leaves_the_session_to_the_persons_press() {
    for planned in [true, false] {
        let (mut case, mut pm, worker) = Case::with_an_agent(AccountClient::ClaudeCode).await;
        if !planned {
            leave_the_plan(&mut case, Road::InNoPlanResumed).await;
        }
        let id = worker.terminal()["id"].as_str().unwrap();
        let gate = case.core.service().pty.park_restart_of(id);
        let named = json!({"session":"resume", "client":"claude_code", "account_id":case.own.id});
        let asked = worker.relaunch(&mut pm, 1, named);
        let meanwhile = async {
            let parks = gate.clone();
            let parked = tokio::task::spawn_blocking(move || parks.parks_within(BOUND)).await;
            case.own.reading(&case.core, 100, now() + HOUR);
            gate.open();
            parked.unwrap()
        };
        let (refused, parked) = tokio::join!(asked, meanwhile);
        println!("ADE1108 refused after the stop, a plan {planned}: {refused}");
        assert!(parked, "the old agent was not stopped: {refused}");
        let error = &refused["error"];
        assert_eq!(error["admitted"], true, "{refused}");
        assert_eq!(
            error["details"]["reason"], "vendor_limit_reached",
            "{refused}"
        );
        assert_eq!(error["details"]["account_id"], case.own.id, "{refused}");
        case.nobody_launched();

        let list = json!({"project_id":case.project});
        let roles = case.owner.req("role.list", list).await;
        let roles = ok(&roles)["roles"].as_array().unwrap();
        let role = (roles.iter()).find(|role| role["id"] == worker.started["role"]["id"]);
        let role = role.expect("the role is gone");
        assert_eq!(role["control"]["set"], "worker", "{role}");
        assert_eq!(role["session"]["id"], worker.launch.session, "{role}");

        // The person gets the usual question, and their yes brings the same session back.
        let press = json!({"session":"resume"});
        let question = worker.relaunch(&mut case.owner, 1, press).await;
        let offer = &question["error"]["details"]["confirm_full_limit"];
        assert!(offer["read_at"].is_string(), "{question}");
        case.nobody_launched();
        let mut yes = json!({"session":"resume", "expect_account_id":case.own.id,
            "confirm_full_limit":{"read_at":offer["read_at"]}});
        if offer["may_charge_extra"] == true {
            yes["confirm_full_limit"]["confirm_extra_charge"] = json!(true);
        }
        let back = worker.relaunch(&mut case.owner, 1, yes).await;
        println!("ADE1108 the person's yes after it, a plan {planned}: {back}");
        assert_account(ok(&back), &case.own);
        assert_resume(&case.launched(), &case.own, &worker.launch);
        case.nobody_launched();
    }
}
