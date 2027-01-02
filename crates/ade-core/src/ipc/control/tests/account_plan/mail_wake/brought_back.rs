//! OpenCode in a window that was opened again: with a stored key a letter waits for a person
//! (docs/contracts/accounts.md 1.7).
use super::*;
use payer_files::only_brought_back;

const MINUTE: i64 = 60_000;

/// Event: the person opens the window again, and a worker's letter comes for the lead in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_wakes_no_opencode_that_was_only_brought_back_on_a_stored_key() {
    if !starts() {
        return;
    }
    for (kind, marked) in [
        ("api_key", true),
        ("api_key", false),
        // The one that a key does not pay for gets its letter.
        ("subscription", true),
    ] {
        let lead = Lead::idle().await;
        {
            let shared = lead.core.service().store_handle().unwrap();
            let _held = shared.lock().unwrap();
            let stored = "UPDATE accounts SET kind = ?1 WHERE client = 'open_code2'";
            assert_eq!(lead.core.db().execute(stored, [kind]).unwrap(), 1);
        }
        let tab = json!({"id": lead.terminal, "generation": 1});
        if marked {
            only_brought_back(&lead.core, &tab);
        }
        lead.letter();
        lead.later(QUIET);
        println!("{kind}, only brought back {marked}");
        if kind == "api_key" && marked {
            lead.hears_no_more_than(0).await;
            let service = lead.core.service();
            (service.pty).test_look_for_wait(&service, &lead.terminal, now() + 2 * MINUTE);
            let features: Vec<_> = FEATURES.iter().copied().chain(["unread_wait"]).collect();
            let (mut window, _) = lead.core.hello(lead.core.owner_pid, None, &features).await;
            let list = window.req("terminal.list", json!({})).await;
            let tabs = ok(&list)["terminals"].as_array().unwrap();
            let waits = &tabs.iter().find(|tab| tab["id"] == lead.terminal).unwrap()["waits"];
            assert_eq!(waits["reason"], "unread", "{list}");
            assert_eq!(waits["paid_elsewhere"], json!({"kind": "key"}));
            // A line that the person sends in the tab puts it to work.
            service.pty.test_type(&lead.terminal, b"Go on\r");
            lead.later(QUIET);
        }
        lead.hears(1).await;
    }
}
