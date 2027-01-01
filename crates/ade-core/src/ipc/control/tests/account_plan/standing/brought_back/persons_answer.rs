//! The person answers the agent's own question while its letters would wait (docs/contracts/tasks.md
//! 3.3). Where the client does not say who is signed in, the answer goes alone if the person had read
//! that beside the button. Everywhere else it is stored, says why it waits, and comes once.
use super::{
    changed_payer::{asked_who, later, some_looks},
    changed_wait::{at_rest_as, in_time, noted, queued, still_open, waits, waits_on},
    extra_charges::{Asks, PAGES, answers, asks_the_person, is_the_answer, line_of, with_pages},
    lifted::{held, press, signs_in_anew, tab, takes_long},
    signed_out::{OVER, names_a_payer, says_next},
    signed_out_limits::{known_by_the_client, says_only_who_is_signed_in},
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
        let mut open = Self::not_yet(core, owner, pair).await;
        open.listens(core).await;
        open
    }

    /// It has asked, and hears nothing before it listens.
    async fn not_yet(core: &Core, owner: &mut Client, pair: &Pair) -> Self {
        let asks = asks_the_person(core, owner, pair).await;
        let question = asks_by_mail(core, pair, &asks.role).await;
        let wait = with_pages(core, &asks.role).await;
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

    /// The agent begins to listen. What may go already can end that wait before anybody sees it open.
    async fn begins_to_listen(&mut self, core: &Core) {
        self.wait = with_pages(core, &self.asks.role).await;
        let args = json!({"for": [{"kind": "mail"}], "wait_ms": 60_000});
        let request = json!({"t": "req", "id": 1, "op": "event.wait", "args": args});
        self.wait.send(&request).await;
    }

    /// The agent listens for the first time, and nothing that is there already ends that wait.
    async fn listens_in_vain(&mut self, core: &Core, what: &str) {
        self.begins_to_listen(core).await;
        let role = &self.asks.role;
        tokio::select! {
            answer = self.wait.read() => panic!("{what}: the wait ended: {answer}"),
            () = wait("the open wait", || still_open(core, role).then_some(())) => {}
        }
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

/// A letter comes for another agent on the account, and the client does not say who is signed in. Gives
/// the line that the page of the agent that asks has for that.
async fn falls_silent(
    (core, vendor, pair): (&Core, &Vendor, &Pair),
    worker: &Role,
    asks: &Role,
) -> Value {
    answers(vendor, Some("silent"));
    later(core, 2 * MINUTE);
    letter(core, pair, worker);
    let line = line_of(core, worker).await;
    let shown = tab(core, asks).await["payer_unanswered"].clone();
    assert!(shown.is_string(), "the scene: {line}");
    assert_eq!(shown, line["id"], "the scene: one silence has one id");
    shown
}

/// The line of a silence that is over, and that of the one there is now.
async fn two_silences(
    scene: (&Core, &Vendor, &Pair),
    (worker, mut listens): (&Role, Client),
    asks: &Role,
) -> (Value, Value, Client) {
    let (core, vendor, _) = scene;
    let earlier = falls_silent(scene, worker, asks).await;
    answers(vendor, None);
    later(core, 2 * MINUTE);
    ok(&in_time(&mut listens, "the letter between the silences").await);
    noted(core, worker).await;
    let listens = waits(core, worker, 60_000).await;
    let present = falls_silent(scene, worker, asks).await;
    assert_ne!(earlier, present, "the scene: two silences");
    (earlier, present, listens)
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
/// the press. The answer is stored, says why it waits, and comes once when the client names the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_without_that_line_waits_and_comes_once() {
    for asked in WAYS {
        let (core, vendor, mut owner, pair) = fixture().await;
        let mut open = Open::of(&core, &mut owner, &pair).await;
        answers(&vendor, Some("silent"));
        later(&core, 2 * MINUTE);
        waits_and_comes_once((&core, &*vendor, &pair), asked, &mut open, &Value::Null).await;
    }
}

/// The same where the person had read the line of an earlier silence: the client has named the plan
/// since, and says nothing again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_beside_the_line_of_an_earlier_silence_waits_and_comes_once() {
    for asked in WAYS {
        let (core, vendor, mut owner, pair) = fixture().await;
        let worker = at_rest_as(&core, &mut owner, &pair, "dev").await;
        let mut open = Open::of(&core, &mut owner, &pair).await;
        let listens = waits(&core, &worker, 60_000).await;
        let scene = (&core, &*vendor, &pair);
        let (earlier, _, _listens) = two_silences(scene, (&worker, listens), &open.asks.role).await;
        waits_and_comes_once(scene, asked, &mut open, &earlier).await;
    }
}

async fn waits_and_comes_once(
    (core, vendor, pair): (&Core, &Vendor, &Pair),
    asked: Asked,
    open: &mut Open,
    shown: &Value,
) {
    let what = format!("{asked:?}, shown {shown}");
    let given = gives(core, pair, asked, open, shown).await;
    let why = kept(asked, &given);
    assert!(
        why == "unknown" || why == "asking",
        "{what}: the person hears nothing of the wait: {given}"
    );
    let line = line_of(core, &open.asks.role).await;
    assert!(
        line["id"].is_string(),
        "{what}: held without a line: {line}"
    );
    waits_there(core, open, 1, &format!("{what}: the answer")).await;

    answers(vendor, None);
    later(core, 2 * MINUTE);
    open.brings(asked, &format!("{what}: the answer after the wait"))
        .await;
    open.listens(core).await;
    waits_there(core, open, 0, &format!("{what}: once")).await;
}

/// Events: the person answers beside the line while the agent does not listen. Then a page sends the
/// other answer with the line of an earlier silence. That one waits, and takes nothing from the first:
/// once the agent listens the first answer comes alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_with_an_old_line_takes_no_word_from_another() {
    for (asked, late) in [WAYS, [WAYS[1], WAYS[0]]].map(|[one, other]| (one, other)) {
        let (core, vendor, mut owner, pair) = fixture().await;
        let worker = at_rest_as(&core, &mut owner, &pair, "dev").await;
        let mut open = Open::not_yet(&core, &mut owner, &pair).await;
        let listens = waits(&core, &worker, 60_000).await;
        let scene = (&core, &*vendor, &pair);
        let (earlier, present, _listens) =
            two_silences(scene, (&worker, listens), &open.asks.role).await;
        gives(&core, &pair, asked, &open, &present).await;
        gives(&core, &pair, late, &open, &earlier).await;

        open.begins_to_listen(&core).await;
        open.brings(asked, &format!("{asked:?}: the answer beside the line"))
            .await;
        open.listens(&core).await;
        waits_there(&core, &open, 1, &format!("{late:?}: the old line")).await;
        answers(&vendor, None);
        later(&core, 2 * MINUTE);
        open.brings(late, &format!("{late:?}: once the plan is named"))
            .await;
    }
}

/// Events: the person answers beside the line while the agent does not listen. The client says that
/// nobody is signed in or that the sign-in has expired, and then nothing again. What the person had read
/// is over: the answer waits, and comes once after the sign-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_out_ends_the_word_of_an_answer_that_waits() {
    for asked in WAYS {
        for (method, _) in OVER {
            let what = format!("{asked:?}, {method}");
            let (core, vendor, mut owner, pair) = fixture().await;
            let worker = at_rest_as(&core, &mut owner, &pair, "dev").await;
            let mut open = Open::not_yet(&core, &mut owner, &pair).await;
            let _listens = waits(&core, &worker, 60_000).await;
            let scene = (&core, &*vendor, &pair);
            let shown = falls_silent(scene, &worker, &open.asks.role).await;
            gives(&core, &pair, asked, &open, &shown).await;
            says_next(&core, &vendor, Some(method)).await;
            says_next(&core, &vendor, Some("silent")).await;

            let older = format!("{what}: on an older word");
            open.listens_in_vain(&core, &older).await;
            waits_there(&core, &open, 1, &older).await;
            signs_in_anew(&pair, "{ }");
            answers(&vendor, None);
            later(&core, 2 * MINUTE);
            open.brings(asked, &format!("{what}: the answer after the sign-in"))
                .await;
            open.listens(&core).await;
            waits_there(&core, &open, 0, &format!("{what}: once")).await;
        }
    }
}

/// When a key comes into the settings, beside the client's word that no sign-in is there any more.
#[derive(Clone, Copy, Debug)]
enum KeyComes {
    /// While the client is asked, before it says so.
    BeforeTheWord,
    /// After it has said so.
    AfterTheWord,
    /// The same, while the next question is open. That one has no answer: the client's program is gone
    /// for a moment, as while it is installed anew.
    InTheNextQuestion,
}

/// Events: the client says nothing, and a key comes into the settings. The client says that nobody is
/// signed in or that the sign-in has expired, before the key is there or beside it. The key goes, nobody
/// signs in, and the client says nothing again. While the key is there the tab names it alone. After it
/// neither a press from before nor a new answer begins a turn, and the line leads to the sign-in, which
/// brings all of it once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_out_heard_beside_a_key_counts_once_the_key_is_gone() {
    use KeyComes::{AfterTheWord, BeforeTheWord, InTheNextQuestion};
    for (asked, (method, why), comes) in [
        (WAYS[0], OVER[0], BeforeTheWord),
        (WAYS[1], OVER[1], BeforeTheWord),
        (WAYS[0], OVER[1], AfterTheWord),
        (WAYS[1], OVER[0], AfterTheWord),
        (WAYS[0], OVER[1], InTheNextQuestion),
        (WAYS[1], OVER[0], InTheNextQuestion),
    ] {
        let what = format!("{asked:?}, {method}, the key comes {comes:?}");
        let (core, vendor, mut owner, pair) = fixture().await;
        let mut open = Open::of(&core, &mut owner, &pair).await;
        known_by_the_client(&core, &mut owner, &pair, "unknown").await;
        answers(&vendor, Some("silent"));
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &open.asks.role);
        let first = line_of(&core, &open.asks.role).await;
        assert!(first["id"].is_string(), "{what}: the scene: {first}");
        assert_eq!(
            first["signed_out"],
            Value::Null,
            "{what}: the scene: {first}"
        );

        if !matches!(comes, BeforeTheWord) {
            says_next(&core, &vendor, Some(method)).await;
            let line = held(&core, &open.asks.role).await;
            assert_eq!(line["signed_out"], why, "{what}: the scene: {line}");
            says_only_who_is_signed_in(&core, &pair);
        }
        let named = traced(&core, "changed_payer.unpaid");
        let root = core.root.path().canonicalize().unwrap();
        let (program, aside) = (root.join("bin/claude"), root.join("aside/claude"));
        let key = if matches!(comes, AfterTheWord) {
            let key = Names::Key.written(&core, &pair.first);
            later(&core, 2 * MINUTE);
            key
        } else {
            let answer = takes_long(&vendor);
            let before = asked_who(&vendor);
            later(&core, 2 * MINUTE);
            wait("the question", || {
                (asked_who(&vendor) > before).then_some(())
            })
            .await;
            let key = Names::Key.written(&core, &pair.first);
            if matches!(comes, InTheNextQuestion) {
                core.machine.move_program(&program, &aside);
                answer.send(Some("silent")).unwrap();
            } else {
                answer.send(Some(method)).unwrap();
            }
            key
        };
        wait("the look beside the key", || {
            (traced(&core, "changed_payer.unpaid") > named).then_some(())
        })
        .await;
        let line = names_a_payer(&core, &open.asks.role).await;
        assert_eq!(line["paid_elsewhere"]["kind"], "key", "{what}: {line}");
        assert_eq!(line["signed_out"], Value::Null, "{what}: {line}");

        if aside.exists() {
            core.machine.move_program(&aside, &program);
        }
        fs::remove_file(key).unwrap();
        says_next(&core, &vendor, Some("silent")).await;
        let line = line_of(&core, &open.asks.role).await;
        let old = press(&core, &open.asks.role, &first).await;
        assert_eq!(
            old["error"]["details"]["reason"], "payer_changed",
            "{what}: an old press lets it through: {old}"
        );
        let given = gives(&core, &pair, asked, &open, &line["id"]).await;
        assert_ne!(
            kept(asked, &given),
            Value::Null,
            "{what}: a new answer goes without a sign-in: {given}"
        );
        assert_eq!(
            line["signed_out"], why,
            "{what}: the way to the sign-in: {line}"
        );
        let new = press(&core, &open.asks.role, &line).await;
        assert_eq!(
            new["error"]["details"]["reason"], "signed_out",
            "{what}: a press at this line lets it through: {new}"
        );
        waits_there(&core, &open, 2, &what).await;

        signs_in_anew(&pair, "{ }");
        answers(&vendor, None);
        later(&core, 2 * MINUTE);
        let come = in_time(&mut open.wait, "both after the sign-in").await;
        let messages = ok(&come)["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2, "{what}: {come}");
        open.listens(&core).await;
        waits_there(&core, &open, 0, &format!("{what}: once")).await;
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

/// Which letters began the turns of the dialogue from this one on, whatever their order: a turn has the
/// id of its letter.
fn began(dialogue: &Dialogue, from: usize) -> Vec<Value> {
    let told = dialogue.told.lock().unwrap();
    let mut ids: Vec<_> = told[from..].iter().map(|one| one["uuid"].clone()).collect();
    ids.sort_by_key(Value::to_string);
    ids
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
    let without =
        ok(&window.mutation("mail.send", without, Uuid::now_v7()).await)["message"]["id"].clone();
    some_looks().await;
    assert_eq!(
        dialogue.told(),
        0,
        "an answer without the line began a turn"
    );

    let mut beside = answer_to(&pair, &role, &second);
    beside["held_shown"] = line["id"].clone();
    let beside =
        ok(&window.mutation("mail.send", beside, Uuid::now_v7()).await)["message"]["id"].clone();
    is_told(&dialogue, 1).await;
    some_looks().await;
    assert_eq!(dialogue.told(), 1, "more than the one answer went");
    assert_eq!(began(&dialogue, 0), [beside], "another letter went");

    answers(&vendor, None);
    later(&core, 2 * MINUTE);
    is_told(&dialogue, 3).await;
    some_looks().await;
    assert_eq!(dialogue.told(), 3, "something came twice");
    let note = "SELECT id FROM messages WHERE to_role_id = ?1 AND text = 'ALPHA-1 is ready'";
    let note: String = (core.db())
        .query_row(note, [role.id.as_str()], |row| row.get(0))
        .unwrap();
    let mut rest = vec![json!(note), without];
    rest.sort_by_key(Value::to_string);
    assert_eq!(began(&dialogue, 1), rest, "the two that had waited");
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
    let answer = given["message"]["id"].clone();
    assert_eq!(began(&dialogue, 1), [answer], "another letter came");
    let prompt = json!({"prompt": "Go on"});
    role.reports("UserPromptSubmit", prompt).await;
    some_looks().await;
    assert_eq!(dialogue.told(), 2, "the answer came twice");
}
