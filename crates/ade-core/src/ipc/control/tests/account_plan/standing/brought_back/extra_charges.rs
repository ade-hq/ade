//! Whether an account can charge extra says nothing of who pays there now: the agent was started under
//! exactly that. So its client is asked as on any other account, and whatever keeps it from naming the
//! plan is a silence that the tab says (docs/contracts/accounts.md 1.7).
use super::{
    changed_payer::{later, some_looks, starts},
    changed_wait::{at_rest, in_time, last_slice, queued, still_open, waits, waits_on},
    lifted::held,
    long_silence::{TOLD, row_that},
    *,
};

/// What adehq knows of the extra charges of the account: nothing yet, that they are on, or off.
const CHARGES: [&str; 3] = ["unknown", "possible", "none"];

/// The account of the agent as it is when the agent starts there.
async fn extra_charges(vendor: &Vendor, owner: &mut Client, pair: &Pair, overage: &str) {
    if overage == "possible" {
        // The client says the same each time it is asked for the limits.
        let mut said = vendor.extra_usage.lock().unwrap();
        said.insert(pair.first.home.clone(), true);
    }
    let args = json!({"account_id": pair.first.id, "overage": overage});
    let saved = owner.req("account.update", args).await;
    let known = &ok(&saved)["account"]["overage"];
    assert_eq!(known, overage, "the scene: {saved}");
}

pub(super) fn answers(vendor: &Vendor, method: Option<&'static str>) {
    *vendor.method.lock().unwrap() = method;
}

/// Whether it is so within the time that a case waits.
async fn soon(is: impl Fn() -> bool) -> bool {
    let until = Instant::now() + BOUND;
    while !is() {
        if Instant::now() > until {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    true
}

/// Why the tab says that something waits, once it does.
pub(super) async fn line_of(core: &Core, role: &Role) -> Value {
    let mut line = Value::Null;
    for _ in 0..40 {
        line = held(core, role).await;
        if !line.is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    line
}

/// The tab says that it is not known who pays, and names nobody. Its line has the button.
async fn says_silence(core: &Core, role: &Role, what: &str) {
    let line = line_of(core, role).await;
    let id = line["id"].as_str().unwrap_or_default();
    assert!(
        id.starts_with("payer_unanswered:"),
        "{what}: held without a line, the tab says {line}"
    );
    assert_eq!(line["paid_elsewhere"], Value::Null, "{what}: {line}");
}

/// Event: a letter comes for an agent in the dialogue, whatever adehq knows of the extra charges there.
/// Its client is asked, names the plan, and the letter begins a turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_comes_whatever_the_account_charges_extra() {
    for overage in CHARGES {
        let (core, vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        extra_charges(&vendor, &mut owner, &pair, overage).await;
        let role = starts(&core, &mut owner, &pair, &dialogue).await;
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        let came = soon(|| dialogue.told() == 1).await;
        assert!(came, "{overage}: the letter began no turn");
    }
}

/// The same for an agent that hears its letters in an open wait. A wait with nothing to bring ends too
/// once the client has named the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_wait_ends_whatever_the_account_charges_extra() {
    for overage in CHARGES {
        let (core, vendor, mut owner, pair) = fixture().await;
        extra_charges(&vendor, &mut owner, &pair, overage).await;
        let role = at_rest(&core, &mut owner, &pair).await;
        later(&core, 2 * MINUTE);
        let mut open = waits(&core, &role, 20_000).await;
        letter(&core, &pair, &role);
        let what = format!("the letter in the open wait, extra charges {overage}");
        let answer = in_time(&mut open, &what).await;
        assert_eq!(ok(&answer)["state"], "met", "{overage}: {answer}");

        later(&core, 2 * MINUTE);
        let mut last = last_slice(&core, &role, 20_000, 0).await;
        let what = format!("the end of the wait itself, extra charges {overage}");
        let answer = in_time(&mut last, &what).await;
        assert_eq!(ok(&answer)["state"], "timeout", "{overage}: {answer}");
        assert_eq!(ok(&answer)["held"], Value::Null, "{overage}: {answer}");
    }
}

/// Event: somebody signs in with a key or with a sign-in that may be billed by use, and a letter comes.
/// That is another payer whatever the account charges extra: the letter waits and the tab names it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_payer_holds_whatever_the_account_charges_extra() {
    for overage in CHARGES {
        for (method, kind) in [("api_key", "key"), ("oauth_token", "way")] {
            let (core, vendor, mut owner, pair) = fixture().await;
            extra_charges(&vendor, &mut owner, &pair, overage).await;
            let role = at_rest(&core, &mut owner, &pair).await;
            answers(&vendor, Some(method));
            later(&core, 2 * MINUTE);
            let _open = waits(&core, &role, 20_000).await;
            letter(&core, &pair, &role);
            let line = line_of(&core, &role).await;
            let what = format!("{method}, extra charges {overage}");
            assert_eq!(line["paid_elsewhere"]["kind"], kind, "{what}: {line}");
            some_looks().await;
            assert!(still_open(&core, &role), "{what}: the wait ended");
            assert_eq!(queued(&core, &role), 1, "{what}: the letter was taken");
        }
    }
}

/// A PM that has asked the person something and waits for the answer.
pub(super) struct Asks {
    pub(super) role: Role,
    pub(super) proposal: Value,
}

pub(super) const PAGES: &str = "owner_pages";

pub(super) async fn asks_the_person(core: &Core, owner: &mut Client, pair: &Pair) -> Asks {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(core, &terminal, &launch, false).await;
    idle(core, &mut peer, &terminal, &launch).await;
    let role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    let args = json!({
        "project_id": pair.project, "title": "Release checklist", "area": "release",
        "description": "Use the checklist in each release.", "links": [],
        "options": [{"id": "approve", "label": "Approve", "action": "yes"},
                    {"id": "revise", "label": "Revise", "action": "rework"}],
    });
    let mut agent = with_pages(core, &role).await;
    let sent = agent
        .mutation("proposal.submit", args, Uuid::now_v7())
        .await;
    let proposal = ok(&sent)["proposal"]["id"].clone();
    Asks { role, proposal }
}

/// The agent's own command, which knows the pages of the person.
pub(super) async fn with_pages(core: &Core, role: &Role) -> Client {
    let features = [FEATURES, &[PAGES]].concat();
    let auth = json!({"scheme": "role-capability", "proof": read_proof(&role.launch)});
    core.hello(role.launch.pid, Some(auth), &features).await.0
}

/// The person answers in the window.
async fn the_person_answers(core: &Core, pair: &Pair, proposal: &Value) {
    let features = [FEATURES, &[PAGES]].concat();
    let (mut window, _) = core.hello(core.owner_pid, None, &features).await;
    let args = json!({
        "project_id": pair.project, "proposal_id": proposal, "round": 1,
        "expected_verdict_revision": 0, "option_id": "approve", "words": "Use the checklist",
    });
    let given = window
        .mutation("proposal.verdict", args, Uuid::now_v7())
        .await;
    ok(&given);
}

/// The open wait has brought the person's answer to this proposal, and nothing else.
pub(super) fn is_the_answer(answer: &Value, proposal: &Value, what: &str) {
    let met = ok(answer);
    assert_eq!(met["state"], "met", "{what}: {answer}");
    let messages = met["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{what}: {answer}");
    let verdict = &messages[0]["proposal_verdict"];
    assert_eq!(&verdict["proposal_id"], proposal, "{what}: {answer}");
    assert_eq!(verdict["option_id"], "approve", "{what}: {answer}");
}

/// Event: a PM keeps its wait open for the answer to its proposal, and the person gives it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_answer_of_the_person_comes_whatever_the_account_charges_extra() {
    for overage in CHARGES {
        let (core, vendor, mut owner, pair) = fixture().await;
        extra_charges(&vendor, &mut owner, &pair, overage).await;
        let Asks { role, proposal } = asks_the_person(&core, &mut owner, &pair).await;
        later(&core, 2 * MINUTE);
        let agent = with_pages(&core, &role).await;
        let mut open = waits_on(&core, &role, agent, 20_000).await;
        the_person_answers(&core, &pair, &proposal).await;
        let what = format!("the answer of the person, extra charges {overage}");
        let answer = in_time(&mut open, &what).await;
        is_the_answer(&answer, &proposal, overage);
    }
}

/// Event: the same letter in the dialogue, and the client does not say who is signed in. The letter
/// waits and the tab says why. Once the client names the plan it begins a turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_client_there_holds_a_letter_with_its_line() {
    for overage in CHARGES {
        let (core, vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        extra_charges(&vendor, &mut owner, &pair, overage).await;
        let role = starts(&core, &mut owner, &pair, &dialogue).await;
        answers(&vendor, Some("silent"));
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        says_silence(&core, &role, overage).await;
        assert_eq!(dialogue.told(), 0, "{overage}: a turn began on silence");

        answers(&vendor, None);
        later(&core, 2 * MINUTE);
        let came = soon(|| dialogue.told() == 1).await;
        assert!(came, "{overage}: the letter began no turn after the answer");
    }
}

/// The same for the open wait of an agent and for the answer of the person.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_client_there_holds_an_open_wait_with_its_line() {
    for overage in CHARGES {
        let (core, vendor, mut owner, pair) = fixture().await;
        extra_charges(&vendor, &mut owner, &pair, overage).await;
        let worker = at_rest(&core, &mut owner, &pair).await;
        let Asks { role: pm, proposal } = asks_the_person(&core, &mut owner, &pair).await;
        answers(&vendor, Some("silent"));
        later(&core, 2 * MINUTE);
        let mut hears = waits(&core, &worker, 60_000).await;
        let agent = with_pages(&core, &pm).await;
        let mut asked = waits_on(&core, &pm, agent, 60_000).await;
        letter(&core, &pair, &worker);
        the_person_answers(&core, &pair, &proposal).await;
        says_silence(&core, &worker, &format!("{overage}, a letter")).await;
        says_silence(&core, &pm, &format!("{overage}, the answer of the person")).await;
        for role in [&worker, &pm] {
            assert_eq!(queued(&core, role), 1, "{overage}: taken on silence");
        }

        answers(&vendor, None);
        later(&core, 2 * MINUTE);
        let answer = in_time(&mut hears, "the letter after the answer of the client").await;
        assert_eq!(ok(&answer)["state"], "met", "{overage}: {answer}");
        let answer = in_time(&mut asked, "the person after the answer of the client").await;
        is_the_answer(&answer, &proposal, overage);
    }
}

/// Why a client names no plan and no other payer either.
#[derive(Clone, Copy, Debug)]
enum Unnamed {
    /// It says that nobody is signed in.
    Nobody,
    /// Its folder is gone, so it is not asked at all.
    NoFolder,
}

/// Events: nobody is signed in any more, or the folder of the account is gone, and a letter comes. In
/// the first case the client has said so: the tab says that nobody is signed in and leads to the
/// sign-in. In the second it is not asked, and the tab says that the program does not answer. Neither
/// names another payer. Half an hour later the person gets the row and is told once. Once the plan is
/// there again the letter comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_names_no_payer_is_a_silence_that_is_told() {
    for names in [Unnamed::Nobody, Unnamed::NoFolder] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        let mut open = waits(&core, &role, 60_000).await;
        let home = pair.first.home.clone();
        let away = home.with_file_name("first-is-away");
        match names {
            Unnamed::Nobody => answers(&vendor, Some(NOBODY)),
            Unnamed::NoFolder => fs::rename(&home, &away).unwrap(),
        }
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        says_silence(&core, &role, &format!("{names:?}")).await;
        assert_eq!(traced(&core, TOLD), 0, "{names:?}: told at once");

        core.service().pty.age_silence(30 * MINUTE, 0);
        let row = row_that(&core, &role, true).await;
        assert_eq!(row["reason"], "payer_changed", "{names:?}: no row: {row}");
        assert_eq!(row["paid_elsewhere"], Value::Null, "{names:?}: {row}");
        some_looks().await;
        assert_eq!(traced(&core, TOLD), 1, "{names:?}: the person is not told");
        assert_eq!(queued(&core, &role), 1, "{names:?}: the letter was taken");

        match names {
            Unnamed::Nobody => answers(&vendor, None),
            Unnamed::NoFolder => fs::rename(&away, &home).unwrap(),
        }
        later(&core, 2 * MINUTE);
        let what = format!("the letter once the plan is there again, {names:?}");
        let answer = in_time(&mut open, &what).await;
        assert_eq!(ok(&answer)["state"], "met", "{names:?}: {answer}");
    }
}

/// Event: adehq has stored that nobody is signed in, and the person has signed in since, outside adehq.
/// The client is asked in spite of what is stored, names the plan, and the letter comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_sign_out_does_not_stand_in_for_the_client() {
    for state in ["signed_out", "expired"] {
        let (core, _vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        let stored = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', ?1) WHERE id = ?2";
        let changed = core.db().execute(stored, params![state, pair.first.id]);
        assert_eq!(changed.unwrap(), 1, "the scene");
        later(&core, 2 * MINUTE);
        let mut open = waits(&core, &role, 20_000).await;
        letter(&core, &pair, &role);
        let answer = in_time(&mut open, &format!("the letter after a stored {state}")).await;
        assert_eq!(ok(&answer)["state"], "met", "{state}: {answer}");
    }
}
