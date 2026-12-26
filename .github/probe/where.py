p = 'crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/own_stops/announced_reset.rs'
case = '''
/// Probe: main's product, the second account is refused, the left one is read with room early.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_where_the_kept_try_goes() {
    for method in ["api_key", "silent"] {
        let (core, pair, _worker, reset, _) = tries_spent_on_the_second_account().await;
        never_asked_by(&core, &pair.second, unasked_ways()[0]);
        works_after_the_failed_tries(&core).await;
        client_says(&pair.second, method);
        {
            let db = core.db();
            let sql = "SELECT account_id, until FROM account_departures";
            let mut asked = db.prepare(sql).unwrap();
            let rows = asked
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
                })
                .unwrap();
            for row in rows {
                eprintln!("ran: departure {:?}, left is {}", row.unwrap(), pair.first.id);
            }
        }
        under_lock(&core, || pair.first.reading(&core, 10, reset));
        let started = wait("a start", || core.launches.try_recv().ok()).await;
        let home = started.env.get(OsStr::new("CLAUDE_CONFIG_DIR"));
        eprintln!(
            "ran: {method}: a start on {home:?} (left {:?}), before the reset {}",
            pair.first.home,
            now() < reset
        );
    }
}
'''
open(p, 'a').write(case)
