//! A start that an agent asks for, where the settings name another payer than the plan
//! (docs/contracts/accounts.md 1.7, control.md 5.1).
use super::*;
use payer_files::{Names, assert_stays_in, assert_value_stays_in};

async fn cards(owner: &mut Client) -> Vec<Value> {
    let listed = owner.req("control.approval.list", json!({})).await;
    ok(&listed)["approvals"].as_array().unwrap().clone()
}

/// Event: a lead starts a worker on an account by its name. The person is asked, the card names the
/// file, and their yes starts it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_that_names_an_account_waits_for_the_person_where_the_settings_name_another_payer() {
    for names in Names::PAYERS {
        // The project has a plan with the account on it, or none at all.
        for planned in [true, false] {
            let mut case = Case::new(AccountClient::ClaudeCode).await;
            let mut lead = case.lead().await;
            if !planned {
                let handle = store(&case.core);
                let _held = handle.lock().unwrap();
                for table in ["project_accounts", "project_account_settings"] {
                    let forget = format!("DELETE FROM {table} WHERE project_id = ?1");
                    assert!(case.core.db().execute(&forget, [&case.project]).unwrap() > 0);
                }
            }
            let file = names.written(&case.core, &case.own);
            let answer = case.names(&mut lead, "another", &case.own).await;
            println!("{names:?}, a plan {planned}: {answer}");
            let error = &answer["error"];
            assert_eq!(error["code"], "approval_required", "{answer}");
            let reason = if names.is_key() {
                "api_account"
            } else {
                "payer_unknown"
            };
            assert_eq!(error["details"]["reasons"], json!([reason]));
            case.nobody_launched();
            let listed = cards(&mut case.owner).await;
            let [card] = listed.as_slice() else {
                panic!("one card: {listed:?}");
            };
            assert_eq!(card["reasons"], json!([reason]));
            assert_value_stays_in(&file, &case.core, &[&answer, card]);
            let named = &card["subject"]["terms"]["paid_elsewhere"];
            if names.is_key() {
                assert!(named.is_null(), "{card}");
            } else {
                names.is_named(named, &file);
            }

            let yes = json!({"approval_id": card["id"], "decision": "approve"});
            ok(&case.owner.req("control.approval.decide", yes).await);
            let args = json!({"project_id": case.project, "role": {"key": "another",
                "title": "another"}, "client": "claude_code", "account_id": case.own.id,
                "cwd": {"kind": "project"}, "control": {"set": "worker"}});
            lead.id += 1;
            let again = json!({"t": "req", "id": lead.id, "op": "agent.start",
                "op_id": Uuid::now_v7(), "approval": {"approval_id": card["id"]}, "args": args});
            lead.send(&again).await;
            let started = lead.read().await;
            println!("after the yes: {started}");
            assert_account(ok(&started), &case.own);
            assert_home(&case.launched(), &case.own);
        }
    }
}

/// Event: the same with Codex, whose settings send the work to another service, or cannot be read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_that_names_a_codex_account_waits_for_the_person_there_too() {
    // Put together here, as the value of `payer_files`.
    let value = ["https://fixture", "value.invalid"].join("-");
    for (text, kind) in [
        (format!("openai_base_url = \"{value}\"\n"), "way"),
        (format!("openai_base_url = \"{value}"), "unreadable"),
    ] {
        let mut case = Case::new(AccountClient::Codex).await;
        let mut lead = case.lead().await;
        let file = case.own.home.join("config.toml");
        let before = fs::read_to_string(&file).unwrap_or_default();
        fs::write(&file, text + &before).unwrap();
        let answer = case.names(&mut lead, "another", &case.own).await;
        println!("{kind}: {answer}");
        assert_eq!(answer["error"]["code"], "approval_required", "{answer}");
        assert_eq!(
            answer["error"]["details"]["reasons"],
            json!(["payer_unknown"])
        );
        case.nobody_launched();
        let listed = json!(cards(&mut case.owner).await);
        assert_stays_in(&value, &file, &case.core, &[&answer, &listed]);
        let named = &listed[0]["subject"]["terms"]["paid_elsewhere"];
        assert_eq!(named["kind"], kind, "{listed}");
        let path = Path::new(named["path"].as_str().unwrap());
        assert_eq!(
            fs::canonicalize(path).unwrap(),
            fs::canonicalize(&file).unwrap()
        );
    }
}
