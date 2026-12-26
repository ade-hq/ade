//! At the agent's own limit the vendor's window spares it, and what a person set does not
//! (docs/contracts/accounts.md 5.1).
use super::*;
use crate::ipc::control::tests::account_plan::standing::stopped_work::spared::stands_on;

/// A dialogue on an account that cannot be asked, at its own five hour limit, with the limit
/// stored as the account's reading.
async fn at_its_own_limit(settings: bool) -> Option<(Core, Pair, Role)> {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let dialogue = Dialogue::install(&core).await?;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let (mut role, refuse) =
        at_work_in_dialogue(&core, &mut owner, &pair, &dialogue, settings).await;
    let reset = now() / 1_000 * 1_000 + 60 * MINUTE;
    refused_with(&dialogue, &mut role, refuse, refusal_at("five_hour", reset)).await;
    wait("the limit on the account", || {
        (reading_of(&core, &pair.first) != Value::Null).then_some(())
    })
    .await;
    Some((core, pair, role))
}

fn set(core: &Core, sql: &str, account: &Account) {
    under_lock(core, || {
        assert_eq!(core.db().execute(sql, [&account.id]).unwrap(), 1);
    });
}

const PAID: &str = "UPDATE accounts SET overage = 'possible' WHERE id = ?1";

/// An account that could spend past its plan is stopped at its full window: one that is known to
/// charge, one whose overage is unknown, which is meant too, and one on the plan's overflow list,
/// which orders the accounts and permits no spending.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bound_or_spending_past_the_plan_stops_the_agent_at_its_own_limit() {
    for &settings in ways() {
        for (bound, gate, overage) in [
            ("share", "project_share", "none"),
            ("ceiling", "ceiling", "none"),
            ("money", "vendor_limit", "possible"),
            ("overage_unknown", "vendor_limit", "unknown"),
            ("money_in_overflow", "vendor_limit", "possible"),
        ] {
            let Some((core, pair, mut role)) = at_its_own_limit(settings).await else {
                return;
            };
            match bound {
                "share" => weekly_share(&core, &pair.project, &pair.first, 0),
                "ceiling" => set(
                    &core,
                    "UPDATE accounts SET limit_ceiling_percent = 50 WHERE id = ?1",
                    &pair.first,
                ),
                "overage_unknown" => set(
                    &core,
                    "UPDATE accounts SET overage = 'unknown' WHERE id = ?1",
                    &pair.first,
                ),
                "money_in_overflow" => {
                    set(&core, PAID, &pair.first);
                    let primary = [(&pair.second, None)];
                    plan(&core, &pair.project, &primary, &[&pair.first], false);
                }
                _ => set(&core, PAID, &pair.first),
            }
            let stands = (pair.first.id.clone(), "subscription".into(), overage.into());
            assert_eq!(stands_on(&core, &role.terminal), stands, "{bound}");
            // Not `idle`: the stop can come with the prompt, and it takes the confirmation away.
            report_idle(&mut role.peer, &role.terminal, &role.launch).await;
            check_gates(&core, &pair.project);
            stopped(&core, &role.terminal).await;
            let after = adapter(&core, &role.terminal).unwrap();
            assert_eq!(
                after["binding"]["gate_stop"]["gate"], gate,
                "{bound}: {after}"
            );
        }
    }
}
