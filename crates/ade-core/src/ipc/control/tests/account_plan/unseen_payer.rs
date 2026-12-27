//! Antigravity never shows who pays for a session, whatever the person has said of extra charges, so
//! no plan takes it, and a start that names nobody goes as before that answer (accounts.md 3.4).
use super::{
    all_accounts::{can_charge, unchecked, works_on_all},
    failed_answers::agy,
    *,
};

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

        let args = unnamed(&project, "worker", "antigravity");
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
    let project = core.project("team");
    let (only, _, launches) = agy(core, owner).await;
    says(owner, &only, "unknown").await;
    let seat = unchecked(core, owner, "seat").await;
    can_charge(owner, &seat).await;
    works_on_all(core, &project);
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
