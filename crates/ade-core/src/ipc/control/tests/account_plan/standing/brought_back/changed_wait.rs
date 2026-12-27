//! The same for an agent in a terminal that keeps `ade event wait` open: its end begins a turn, so
//! while another payer is there the wait hands nothing over (docs/contracts/accounts.md 1.7).
use super::{
    changed_payer::{By, asked_who, later, some_looks},
    *,
};

/// An agent at rest on the plan, which hears its letters in its own wait.
async fn at_rest(core: &Core, owner: &mut Client, pair: &Pair) -> Role {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, "dev", "worker")
        .await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(core, &terminal, &launch, false).await;
    idle(core, &mut peer, &terminal, &launch).await;
    Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    }
}

/// `ade event wait` for the mail, open in the core once this returns.
async fn waits(core: &Core, role: &Role, wait_ms: u64) -> Client {
    let service = core.service();
    let tab = role.terminal["id"].as_str().unwrap();
    let before = service.mail.waits.calls(tab, 1);
    let (mut client, _) = core.capability(&role.launch).await;
    let args = json!({"for": [{"kind": "mail"}], "wait_ms": wait_ms});
    let request = json!({"t": "req", "id": 1, "op": "event.wait", "args": args});
    client.send(&request).await;
    if wait_ms > 1_000 {
        wait("the open wait", || {
            let open = service.mail.waits.calls(tab, 1);
            open.iter().any(|call| !before.contains(call)).then_some(())
        })
        .await;
    }
    client
}

fn still_open(core: &Core, role: &Role) -> bool {
    let tab = role.terminal["id"].as_str().unwrap();
    !core.service().mail.waits.calls(tab, 1).is_empty()
}

/// The letters for the agent that nobody has taken yet.
fn queued(core: &Core, role: &Role) -> i64 {
    let queued = "SELECT count(*) FROM messages WHERE to_role_id = ?1 AND state = 'queued'";
    let row = (core.db()).query_row(queued, [role.id.as_str()], |row| row.get(0));
    row.unwrap()
}

/// Events: an agent stands with its wait open and gets a letter there. Then the settings name another
/// payer, or somebody signs in with a key or with a sign-in that may be billed by use. The next wait
/// keeps the next letter back and stays open. When the plan pays again, the same wait hands it over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_wait_hands_over_no_letter_after_the_change() {
    for by in [
        By::Settings(Names::Key),
        By::Settings(Names::Way),
        By::SignIn("api_key"),
        By::SignIn("oauth_token"),
    ] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        println!("{by:?}");
        let mut first = waits(&core, &role, 20_000).await;
        letter(&core, &pair, &role);
        let answer = first.read().await;
        let met = ok(&answer);
        assert_eq!(met["state"], "met", "on the plan: {answer}");
        assert_eq!(met["messages"].as_array().unwrap().len(), 1);
        drop(first);

        let mut next = waits(&core, &role, 20_000).await;
        let file = match by {
            By::Settings(names) => Some(names.written(&core, &pair.first)),
            By::SignIn(method) => {
                *vendor.method.lock().unwrap() = Some(method);
                None
            }
        };
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        some_looks().await;
        assert!(
            still_open(&core, &role),
            "the wait handed a letter over on {by:?}"
        );
        assert_eq!(
            queued(&core, &role),
            1,
            "{by:?}: the letter is nobody's yet"
        );

        *vendor.method.lock().unwrap() = None;
        if let Some(file) = file {
            fs::remove_file(file).unwrap();
        } else {
            fs::write(pair.first.home.join(".credentials.json"), "{ }").unwrap();
        }
        later(&core, 2 * MINUTE);
        let answer = next.read().await;
        let met = ok(&answer);
        assert_eq!(met["state"], "met", "after the change: {answer}");
        assert_eq!(met["messages"].as_array().unwrap().len(), 1, "{answer}");
        assert_eq!(met["held"], Value::Null, "{answer}");
    }
}

/// Events: the time of a wait is over while the plan pays, while another payer is there with a letter
/// and without one, and while the client does not say who pays. Only the first end is an end: of the
/// others the answer says that it is held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_that_runs_out_says_whether_its_end_is_held() {
    for (method, with_a_letter, held) in [
        (None, false, false),
        (Some("api_key"), true, true),
        (Some("api_key"), false, true),
        (Some("silent"), true, true),
        // Without something to hand over nobody asks the client, so nothing is known.
        (Some("silent"), false, false),
    ] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        *vendor.method.lock().unwrap() = method;
        if method == Some("api_key") {
            let check = json!({"account_id": pair.first.id});
            ok(&owner.req("account.check_sign_in", check).await);
        }
        later(&core, 2 * MINUTE);
        if with_a_letter {
            letter(&core, &pair, &role);
        }
        let answer = waits(&core, &role, 700).await.read().await;
        println!("{method:?}, a letter {with_a_letter}: {answer}");
        let over = ok(&answer);
        assert_eq!(over["state"], "timeout");
        assert_eq!(over["held"] == true, held, "the end is held: {answer}");
        assert_eq!(over["messages"], json!([]));
        assert_eq!(over["met"], json!([]));
        assert_eq!(queued(&core, &role), i64::from(with_a_letter));
    }
}

/// Event: a letter comes for an agent whose wait is open and whose last answer is old. The client is
/// asked once, and the wait hands the letter over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_wait_asks_the_client_once_for_a_letter() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    later(&core, 2 * MINUTE);
    let mut open = waits(&core, &role, 20_000).await;
    let before = asked_who(&vendor);
    some_looks().await;
    assert_eq!(asked_who(&vendor), before, "a question without a letter");
    letter(&core, &pair, &role);
    let answer = open.read().await;
    assert_eq!(ok(&answer)["state"], "met", "{answer}");
    assert_eq!(asked_who(&vendor) - before, 1, "questions");
}
