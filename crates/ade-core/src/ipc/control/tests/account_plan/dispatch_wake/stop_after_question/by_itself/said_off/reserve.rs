//! The same where the last numbers stand between the start reserve and the vendor's own stop. The
//! reserve goes by the word that the gate of the return goes by.
use super::*;

async fn at_ninety_nine(reply: Reply, change: Change) -> Opened {
    opens_at(reply, change, "unknown", Numbers::NinetyNine).await
}

impl Opened {
    /// The agent stays down, and its line names the reset of the window that holds it.
    fn waits_for_the_reset(&self, why: &str) {
        let time = |value: &Value| value.as_str().and_then(parse_limit_timestamp);
        let windows = self.account["limits"]["windows"].as_array().unwrap();
        let window = windows.iter().find(|window| window["name"] == "five_hour");
        let reset = time(&window.unwrap()["resets_at"]);
        assert!(reset.is_some(), "{}", self.account);
        assert_eq!(self.line["state"], "waiting_limit", "{why}: {}", self.line);
        assert_eq!(time(&self.line["resets_at"]), reset, "{why}: {}", self.line);
        assert!(terminal_generation(&self.core, &self.terminal, 2).is_none());
        assert_no_launch(&self.core);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_silences_bring_an_agent_back_at_ninety_nine_percent_where_nothing_is_charged() {
    if not_run() {
        return;
    }
    for reply in SILENT {
        opens_at(
            reply,
            Change::Nothing,
            "unknown",
            Numbers::NinetyNineWithHundredPercentThreshold,
        )
        .await
        .is_back();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_that_no_longer_holds_keeps_the_reserve_at_ninety_nine_percent() {
    if not_run() {
        return;
    }
    for reply in SILENT {
        for change in [
            Change::SignInMeanwhile,
            Change::Version,
            Change::GrowsOld,
            Change::Contradicted,
        ] {
            at_ninety_nine(reply, change)
                .await
                .waits_for_the_reset("the reserve went by a word that no longer holds");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_possible_keeps_the_reserve_at_ninety_nine_percent() {
    if not_run() {
        return;
    }
    for reply in SILENT {
        for change in [Change::PossibleBefore, Change::PossibleMeanwhile] {
            let opened = at_ninety_nine(reply, change).await;
            assert_eq!(opened.account["overage"], "possible", "{}", opened.account);
            opened.waits_for_the_reset("the reserve went past the person's word");
        }
    }
}

/// The vendor's own stop holds, whatever is charged: known before the window opens, told by a
/// refusal below 100 %, or learned by the question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_used_up_limit_brings_nobody_back_where_nothing_is_charged() {
    if not_run() {
        return;
    }
    for (reply, numbers) in [
        (Reply::Hangs, Numbers::UsedUp),
        (Reply::Hangs, Numbers::Refused),
        (Reply::UsedUp, Numbers::NinetyNine),
    ] {
        opens_at(reply, Change::Nothing, "unknown", numbers)
            .await
            .waits_for_the_reset("started on a used-up limit");
    }
}
