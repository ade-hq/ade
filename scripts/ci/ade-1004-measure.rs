//! Probe only: how long a close takes beside a reading of the limits that hangs, on the base and on the
//! change alike. Nobody asks who pays here.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_beside_a_reading_that_hangs_is_measured() {
    for hanging in [1, 2] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let accounts = [&case.own, &case.other];
        let homes: Vec<_> = accounts[..hanging].iter().map(|one| (one.id.clone(), one.home.clone())).collect();
        for account in &accounts[..hanging] {
            case.since_the_reading(account, Now::Plan);
            account.reading_at(&case.core, 20, now() - 6 * HOUR, now() - 10 * HOUR);
            fs::write(account.home.join(HANGS_AT_LIMITS), "").unwrap();
        }
        case.core.restart();
        let mut window = case.core.owner().await;
        for (id, home) in &homes {
            let (mut page, id) = (case.core.owner().await, id.clone());
            tokio::spawn(async move { page.req("account.read_limits", json!({"account_id": id})).await });
            wait("the client that hangs", || home.join(STANDS_AT_LIMITS).exists().then_some(())).await;
        }
        let closed = window.mutation("core.prepare_window_close", json!({}), Uuid::now_v7()).await;
        ok(&closed);
        let before = case.core.trace.0.lock().unwrap().len();
        let (asked, lifetime) = (Instant::now(), case.core.lifetime.clone());
        let stop = thread::spawn(move || (lifetime.stop(Duration::from_secs(60)), Instant::now()));
        let mut store = None;
        while !stop.is_finished() {
            let trace = case.core.trace.0.lock().unwrap();
            if store.is_none() && trace[before..].iter().any(|one| one.stage == Stage::Core("store.closed")) {
                store = Some(asked.elapsed().as_millis());
            }
            drop(trace);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (stopped, at) = stop.join().unwrap();
        println!("MEASURED {hanging} hang at the limits: store closed after {store:?} ms, another core can start after {} ms, {stopped:?}, cut {}",
            at.duration_since(asked).as_millis(), homes.iter().filter(|(_, home)| home.join(CUT_AT_LIMITS).exists()).count());
    }
}
