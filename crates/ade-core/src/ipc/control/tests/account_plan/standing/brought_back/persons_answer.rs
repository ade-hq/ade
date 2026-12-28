//! The person answers the agent's own question while its letters would wait (docs/contracts/tasks.md
//! 3.3). Where the client does not say who is signed in, the answer goes alone if the person had read
//! that beside the button. Everywhere else it is stored, says why it waits, and comes once.
use super::{
    changed_payer::{later, some_looks},
    changed_wait::{at_rest_as, in_time, queued, still_open, waits, waits_on},
    extra_charges::{Asks, PAGES, answers, asks_the_person, is_the_answer, line_of, with_pages},
    lifted::{press, tab},
    *,
};

/// What the person answers.
#[derive(Clone, Copy, Debug)]
enum Asked {
    Proposal,
    /// A question in the mail.
    Question,
}

const WAYS: [Asked; 2] = [Asked::Proposal, Asked::Question];

/// The window of a build that says beside the button what is not known.
async fn window(core: &Core) -> Client {
    let features = [FEATURES, &[PAGES, "letters_held"]].concat();
    core.hello(core.owner_pid, None, &features).await.0
}

/// A PM that has asked the person, and the open wait in which it hears the answer.
struct Open {
    asks: Asks,
    question: Value,
    wait: Client,
}

impl Open {
    async fn of(core: &Core, owner: &mut Client, pair: &Pair) -> Self {
        let asks = asks_the_person(core, owner, pair).await;
        let question = asks_by_mail(core, pair, &asks.role).await;
        let agent = with_pages(core, &asks.role).await;
        let wait = waits_on(core, &asks.role, agent, 60_000).await;
        Self {
            asks,
            question,
            wait,
        }
    }

    /// The wait has brought this answer, and nothing else.
    async fn brings(&mut self, asked: Asked, what: &str) {
        let answer = in_time(&mut self.wait, what).await;
        match asked {
            Asked::Proposal => is_the_answer(&answer, &self.asks.proposal, what),
            Asked::Question => {
                let messages = ok(&answer)["messages"].as_array().unwrap();
                assert_eq!(messages.len(), 1, "{what}: {answer}");
                assert_eq!(messages[0]["reply_to"], self.question, "{what}: {answer}");
            }
        }
    }

    /// The agent listens again, as after its turn.
    async fn listens(&mut self, core: &Core) {
        let agent = with_pages(core, &self.asks.role).await;
        self.wait = waits_on(core, &self.asks.role, agent, 60_000).await;
    }
}

async fn asks_by_mail(core: &Core, pair: &Pair, role: &Role) -> Value {
    let question = json!({
        "project_id": pair.project, "to": {"kind": "owner"}, "kind": "question",
        "text": "Which table?",
    });
    let (mut agent, _) = core.capability(&role.launch).await;
    let sent = agent.mutation("mail.send", question, Uuid::now_v7()).await;
    ok(&sent)["message"]["id"].clone()
}

/// The person answers. `shown` is the line that stood beside the button, `null` without one.
async fn gives(core: &Core, pair: &Pair, asked: Asked, open: &Open, shown: &Value) -> Value {
    let (op, mut args) = match asked {
        Asked::Proposal => (
            "proposal.verdict",
            json!({
                "project_id": pair.project, "proposal_id": open.asks.proposal, "round": 1,
                "expected_verdict_revision": 0, "option_id": "approve", "words": "Use it",
            }),
        ),
        Asked::Question => (
            "mail.send",
            answer_to(pair, &open.asks.role, &open.question),
        ),
    };
    if !shown.is_null() {
        args["held_shown"] = shown.clone();
    }
    let given = window(core).await.mutation(op, args, Uuid::now_v7()).await;
    ok(&given).clone()
}

fn answer_to(pair: &Pair, role: &Role, question: &Value) -> Value {
    json!({
        "project_id": pair.project, "to": {"kind": "role", "role_id": role.id},
        "kind": "answer", "reply_to": question, "text": "The second one",
    })
}

/// Why the answer waits, as the person's window hears it.
fn kept(asked: Asked, given: &Value) -> Value {
    match asked {
        Asked::Proposal => given["kept"].clone(),
        Asked::Question => given["message"]["delivery"]["kept"].clone(),
    }
}

/// It stays with adehq while the core looks at the tab again and again.
async fn waits_there(core: &Core, open: &Open, letters: i64, what: &str) {
    some_looks().await;
    let role = &open.asks.role;
    assert!(still_open(core, role), "{what}: the wait ended");
    assert_eq!(queued(core, role), letters, "{what}: something was taken");
}

/// Events: the client does not say who is signed in, and a letter waits. The person reads that beside
/// the button and answers: the open wait brings the answer alone, once. The letter waits on until the
/// client names the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_given_beside_the_line_goes_alone() {
    for asked in WAYS {
        let (core, vendor, mut owner, pair) = fixture().await;
        let mut open = Open::of(&core, &mut owner, &pair).await;
        answers(&vendor, Some("silent"));
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &open.asks.role);
        let line = line_of(&core, &open.asks.role).await;
        let shown = tab(&core, &open.asks.role).await["payer_unanswered"].clone();
        assert_eq!(
            shown, line["id"],
            "{asked:?}: one silence has one id: {line}"
        );
        assert!(shown.is_string(), "{asked:?}: the scene: {line}");

        let given = gives(&core, &pair, asked, &open, &shown).await;
        assert_eq!(kept(asked, &given), Value::Null, "{asked:?}: {given}");
        open.brings(asked, &format!("{asked:?}: the answer beside the line"))
            .await;
        open.listens(&core).await;
        waits_there(&core, &open, 1, &format!("{asked:?}: the letter")).await;

        answers(&vendor, None);
        later(&core, 2 * MINUTE);
        let answer = in_time(&mut open.wait, "the letter once the plan is named").await;
        let messages = ok(&answer)["messages"].as_array().unwrap();
        assert_eq!(
            messages.len(),
            1,
            "{asked:?}: the answer came twice: {answer}"
        );
        assert_eq!(
            messages[0]["text"], "ALPHA-1 is ready",
            "{asked:?}: {answer}"
        );
    }
}

/// Event: the client is silent for another agent on the same account, and nothing waits for the one that
/// asks. Its tab says nothing of waiting letters, but the page can tell the person before they answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_silence_is_known_also_where_nothing_waits() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let worker = at_rest_as(&core, &mut owner, &pair, "dev").await;
    let mut open = Open::of(&core, &mut owner, &pair).await;
    let before = tab(&core, &open.asks.role).await["payer_unanswered"].clone();
    assert_eq!(before, Value::Null, "while the plan pays");
    let _listens = waits(&core, &worker, 60_000).await;
    answers(&vendor, Some("silent"));
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &worker);
    let line = line_of(&core, &worker).await;
    assert!(line["id"].is_string(), "the scene: {line}");

    let asks = tab(&core, &open.asks.role).await;
    assert_eq!(asks["letters_held"], Value::Null, "nothing waits: {asks}");
    let shown = &asks["payer_unanswered"];
    assert!(shown.is_string(), "a quiet tab says nothing of it: {asks}");
    let given = gives(&core, &pair, Asked::Proposal, &open, shown).await;
    assert_eq!(given["kept"], Value::Null, "{given}");
    open.brings(Asked::Proposal, "the answer to a quiet agent")
        .await;
    assert_eq!(queued(&core, &worker), 1, "the letter of the other agent");
}

/// Events: the line was not on the screen, since the page is an old one or the client fell silent under
/// the press, or the line was that of an earlier silence. The answer is stored, says why it waits, and
/// comes once when the client names the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_without_that_line_waits_and_comes_once() {
    for asked in WAYS {
        for shown in [Value::Null, json!("payer_unanswered:1:1")] {
            let what = format!("{asked:?}, shown {shown}");
            let (core, vendor, mut owner, pair) = fixture().await;
            let mut open = Open::of(&core, &mut owner, &pair).await;
            answers(&vendor, Some("silent"));
            later(&core, 2 * MINUTE);
            let given = gives(&core, &pair, asked, &open, &shown).await;
            let why = kept(asked, &given);
            assert!(
                why == "unknown" || why == "asking",
                "{what}: the person hears nothing of the wait: {given}"
            );
            let line = line_of(&core, &open.asks.role).await;
            assert!(
                line["id"].is_string(),
                "{what}: held without a line: {line}"
            );
            waits_there(&core, &open, 1, &format!("{what}: the answer")).await;

            answers(&vendor, None);
            later(&core, 2 * MINUTE);
            open.brings(asked, &format!("{what}: the answer after the wait"))
                .await;
            open.listens(&core).await;
            waits_there(&core, &open, 0, &format!("{what}: once")).await;
        }
    }
}

/// Events: another payer is known, or nobody is signed in any more, and the person answers. No line
/// beside the button lets that through, also not the tab's own. The answer says why it waits, and the
/// button of the tab, or the new sign-in, brings it once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_waits_where_more_than_a_silence_is_known() {
    for asked in WAYS {
        for (method, why) in [
            ("api_key", "key"),
            (NOBODY, "unknown"),
            (EXPIRED, "unknown"),
        ] {
            let what = format!("{asked:?}, {method}");
            let (core, vendor, mut owner, pair) = fixture().await;
            let mut open = Open::of(&core, &mut owner, &pair).await;
            answers(&vendor, Some(method));
            later(&core, 2 * MINUTE);
            letter(&core, &pair, &open.asks.role);
            let line = line_of(&core, &open.asks.role).await;
            let quiet = tab(&core, &open.asks.role).await["payer_unanswered"].clone();
            assert_eq!(quiet, Value::Null, "{what}: more than a silence is known");
            // The letter has shown the line. It is no part of the case.
            let gone = "UPDATE messages SET state = 'acked' WHERE to_role_id = ?1";
            core.db()
                .execute(gone, [open.asks.role.id.as_str()])
                .unwrap();

            let given = gives(&core, &pair, asked, &open, &line["id"]).await;
            assert_eq!(kept(asked, &given), why, "{what}: {given}");
            let says = &given["letters_held"];
            assert_eq!(says["id"], line["id"], "{what}: what the tab says: {given}");
            waits_there(&core, &open, 1, &format!("{what}: the answer")).await;

            if method == "api_key" {
                ok(&press(&core, &open.asks.role, &line).await);
            } else {
                answers(&vendor, None);
                later(&core, 2 * MINUTE);
            }
            open.brings(asked, &format!("{what}: the answer after the wait"))
                .await;
            open.listens(&core).await;
            waits_there(&core, &open, 0, &format!("{what}: once")).await;
        }
    }
}

/// A PM in the dialogue, which may ask the person.
async fn pm_in_dialogue(core: &Core, owner: &mut Client, pair: &Pair, dialogue: &Dialogue) -> Role {
    let args = json!({
        "project_id": pair.project, "client": "claude_code", "managed": true,
        "role": {"key": "pm", "title": "pm"}, "cwd": {"kind": "project"},
        "control": {"set": "pm"}, "account_id": pair.first.id,
    });
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let launch = dialogue.launch();
    let started = ok(&response);
    let terminal = started["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    }
}

/// The same for an agent in the dialogue: only the answer that was given beside the line begins a turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialogue_hears_only_of_the_answer_given_beside_the_line() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = pm_in_dialogue(&core, &mut owner, &pair, &dialogue).await;
    let first = asks_by_mail(&core, &pair, &role).await;
    let second = asks_by_mail(&core, &pair, &role).await;
    answers(&vendor, Some("silent"));
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    let line = line_of(&core, &role).await;
    let mut window = window(&core).await;
    let without = answer_to(&pair, &role, &first);
    ok(&window.mutation("mail.send", without, Uuid::now_v7()).await);
    some_looks().await;
    assert_eq!(
        dialogue.told(),
        0,
        "an answer without the line began a turn"
    );

    let mut beside = answer_to(&pair, &role, &second);
    beside["held_shown"] = line["id"].clone();
    ok(&window.mutation("mail.send", beside, Uuid::now_v7()).await);
    is_told(&dialogue, 1).await;
    some_looks().await;
    assert_eq!(dialogue.told(), 1, "more than the one answer went");

    answers(&vendor, None);
    later(&core, 2 * MINUTE);
    is_told(&dialogue, 3).await;
    some_looks().await;
    assert_eq!(dialogue.told(), 3, "something came twice");
}

/// Events: a window has only brought its agent back, on an account whose settings name another payer. The
/// person answers what the agent had asked before. The answer waits, and no line on the tab says so:
/// what they write to the agent brings it, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_only_brought_back_reads_the_answer_once_the_person_writes() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    Names::Address.written(&core, &pair.first);
    let mut role = pm_in_dialogue(&core, &mut owner, &pair, &dialogue).await;
    let question = asks_by_mail(&core, &pair, &role).await;
    only_brought_back(&core, &role.terminal);
    let answer = answer_to(&pair, &role, &question);
    let given = (window(&core).await)
        .mutation("mail.send", answer, Uuid::now_v7())
        .await;
    let given = ok(&given);
    let why = &given["message"]["delivery"]["kept"];
    assert!(why == "key" || why == "unknown", "it waits: {given}");
    assert_eq!(given["letters_held"], Value::Null, "{given}");
    some_looks().await;
    assert_eq!(dialogue.told(), 0, "the answer began a turn: {given}");

    let message = json!({"kind": "submit", "id": "8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e02",
        "text": "Go on"});
    let args = json!({"terminal_id": role.terminal["id"],
        "expect_generation": role.terminal["generation"], "action": message});
    ok(&owner.req("dialogue.turn", args).await);
    is_told(&dialogue, 2).await;
    assert_eq!(said(&dialogue, 0), "Go on");
    let prompt = json!({"prompt": "Go on"});
    role.reports("UserPromptSubmit", prompt).await;
    some_looks().await;
    assert_eq!(dialogue.told(), 2, "the answer came twice");
}
