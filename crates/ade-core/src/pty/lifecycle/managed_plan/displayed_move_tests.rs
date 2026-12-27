use super::{gives_a_try, skips_from_candidates, waits_for};
use crate::{
    store::{MoveBilling, MoveSkipBilling},
    tasks::stop_text::test_move_refusal,
    wire::accounts::{AccountClient, MoveSignal},
};
use serde_json::{Value, json};

const POSSIBLE: &str = "Extra charges beyond the subscription are possible here.";

#[test]
fn the_letter_and_tab_name_the_same_charge_in_either_blocker_order() {
    let mut actual = Vec::new();
    for reasons in [
        ["model_unsupported", "metered", "billing_unverified"],
        ["billing_unverified", "metered", "model_unsupported"],
    ] {
        let billing = MoveBilling::from([("spare".into(), MoveSkipBilling::PossibleOverage)]);
        let mut skipped = Vec::new();
        skips_from_candidates(
            &[json!({"account_id":"spare","client":"antigravity","reasons":reasons})],
            &Default::default(),
            &Default::default(),
            &billing,
            &mut skipped,
        );
        assert_eq!(skipped.len(), 1, "{reasons:?}");
        assert!(waits_for(&skipped).is_none(), "{reasons:?}");
        assert!(skipped[0].until.is_none(), "{reasons:?}");
        actual.push((
            test_move_refusal(&skipped, &billing),
            json!(skipped[0])["explanation"].clone(),
        ));
    }
    let expected = (POSSIBLE.to_owned(), json!({"reason":"possible_overage"}));
    assert_eq!(actual, [expected.clone(), expected]);
}

#[test]
fn the_letter_and_tab_name_the_key_and_possible_charges_for_each_program() {
    use AccountClient::{Antigravity, ClaudeCode, Codex};
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    for (client, program) in [
        (ClaudeCode, "Claude Code"),
        (Codex, "Codex"),
        (Antigravity, "Antigravity"),
    ] {
        for (blocker, billing, text, explanation) in [
            (
                "billing_unverified",
                MoveSkipBilling::Key(client),
                format!(
                    "The agent did not move to another account: {program} runs on an API key there, and the key would pay. Only the person can start it there."
                ),
                json!({"reason":"paid_key","client":client}),
            ),
            (
                "metered",
                MoveSkipBilling::PossibleOverage,
                POSSIBLE.to_owned(),
                json!({"reason":"possible_overage"}),
            ),
        ] {
            let billing = MoveBilling::from([("spare".into(), billing)]);
            let mut skipped = Vec::new();
            skips_from_candidates(
                &[
                    json!({"account_id":"spare","client":client,"reasons":["model_unsupported",blocker]}),
                ],
                &Default::default(),
                &Default::default(),
                &billing,
                &mut skipped,
            );
            assert_eq!(skipped.len(), 1, "{client:?}, {blocker}");
            actual.push((
                client,
                blocker,
                test_move_refusal(&skipped, &billing),
                json!(skipped[0])["explanation"].clone(),
            ));
            expected.push((client, blocker, text, explanation));
        }
    }
    assert_eq!(actual, expected);
}

#[test]
fn the_displayed_charge_reason_keeps_the_other_accounts_next_try() {
    let until = "2030-01-01T00:00:00.000Z";
    let billing = MoveBilling::from([("charged".into(), MoveSkipBilling::PossibleOverage)]);
    let mut skipped = Vec::new();
    skips_from_candidates(
        &[
            json!({"account_id":"charged","client":"antigravity","reasons":["model_unsupported","metered","billing_unverified"]}),
            json!({"account_id":"reserve","client":"claude_code","reasons":["reserve_reached"],"until":until}),
        ],
        &Default::default(),
        &Default::default(),
        &billing,
        &mut skipped,
    );
    assert!(matches!(waits_for(&skipped), Some(MoveSignal::Slowed)));
    let tries: Vec<_> = skipped
        .iter()
        .filter(|skip| gives_a_try(skip))
        .map(|skip| (skip.account_id.as_str(), skip.until.as_deref()))
        .collect();
    assert_eq!(tries, [("reserve", Some(until))]);

    let shown: Value = json!(skipped[0]);
    assert_eq!(
        (
            test_move_refusal(&skipped, &billing)
                .lines()
                .nth(1)
                .map(str::to_owned),
            &shown["explanation"],
        ),
        (
            Some(format!("Another account: {POSSIBLE}")),
            &json!({"reason":"possible_overage"}),
        ),
    );
}

#[test]
fn the_letter_and_tab_distinguish_unchecked_charges_from_a_generic_money_refusal() {
    let rows = [json!({"account_id":"spare","client":"codex","reasons":["metered"]})];
    let mut actual = Vec::new();
    for billing in [
        MoveBilling::from([("spare".into(), MoveSkipBilling::UncheckedOverage)]),
        MoveBilling::new(),
    ] {
        let mut skipped = Vec::new();
        skips_from_candidates(
            &rows,
            &Default::default(),
            &Default::default(),
            &billing,
            &mut skipped,
        );
        actual.push((
            test_move_refusal(&skipped, &billing),
            json!(skipped[0])["explanation"].clone(),
        ));
    }
    assert_eq!(
        actual,
        [
            (
                "Nobody has checked whether this account can charge extra after the limit."
                    .to_owned(),
                json!({"reason":"unchecked_overage"}),
            ),
            (
                "Work on this account can cost money.".to_owned(),
                json!({"reason":"metered"}),
            ),
        ],
    );
}

#[test]
fn a_hold_explains_a_refusal_before_its_charge_reason() {
    let mut skipped = Vec::new();
    let billing = MoveBilling::from([("spare".into(), MoveSkipBilling::PossibleOverage)]);
    skips_from_candidates(
        &[
            json!({"account_id":"spare","client":"antigravity","reasons":["metered","account_held"]}),
        ],
        &Default::default(),
        &Default::default(),
        &billing,
        &mut skipped,
    );
    assert!(waits_for(&skipped).is_none());
    assert!(skipped[0].until.is_none());
    assert_eq!(
        (
            test_move_refusal(&skipped, &billing),
            &json!(skipped[0])["explanation"],
        ),
        (
            "This account is on hold.".to_owned(),
            &json!({"reason":"account_held"}),
        ),
    );
}
