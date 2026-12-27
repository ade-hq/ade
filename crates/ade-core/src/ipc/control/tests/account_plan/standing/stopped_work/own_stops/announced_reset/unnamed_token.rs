//! An announced reset on an account whose client names a token that no settings name
//! (docs/contracts/accounts.md 1.4).
use super::*;

/// Event: the announced time passes, and the client names the token when it is asked right before
/// the start. Nobody can say who pays, so nobody is started and the recovery ends with that reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn by_the_time_nobody_goes_on_where_no_settings_name_the_token() {
    for &way in unasked_ways() {
        // The core has heard of the token before, or only the client knows of it.
        for stored in [true, false] {
            let (core, pair, worker, reset) = waiting_in_a_new_core(way).await;
            if stored {
                let told = "UPDATE accounts
                            SET sign_in = json_set(sign_in, '$.method', 'oauth_token')
                            WHERE id = ?1";
                let changed = under_lock(&core, || core.db().execute(told, [&pair.first.id]));
                assert_eq!(changed.unwrap(), 1);
            }
            client_says(&pair.first, "oauth_token");
            eprintln!("ran: a token in no settings, {way:?}, stored {stored}");
            past_reset(&core, reset, || {}).await;
            let started = judged(&core, &pair.first).await;
            shows(&core, &pair, &worker, &format!("a token, stored {stored}")).await;
            assert!(started.is_none(), "{way:?}, stored {stored}");
            assert!(questions(&pair.first) > 0, "{way:?}, stored {stored}");
            let ended = "recovery_episodes WHERE state = 'failed' AND reason = 'billing_route'";
            assert_eq!(counted_rows(&core, ended), 1, "{way:?}, stored {stored}");
        }
    }
}
