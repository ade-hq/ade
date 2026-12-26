# How long an agent of a stopped adehq stands behind a client that gives numbers without a time and is held.
import os, runpy
here = os.path.dirname(os.path.abspath(__file__))
runpy.run_path(os.path.join(here, "m_team.py"))
p = "crates/ade-core/src/ipc/control/tests/account_plan/standing/goes_on.rs"
s = open(p).read()
s += '''
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whole_team_behind_a_held_client() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Undated);
    let on = (pair.project.as_str(), &pair.first);
    for key in ["one", "two", "three"] {
        idle_role(&core, &mut owner, on, key, &["reboot"]).await;
    }
    let change = |db: &Connection| old_figures(db, &pair.first, reset);
    let _owner = restarts_after(&mut core, change).await;
    let begun = std::time::Instant::now();
    let mut back = Vec::new();
    while back.len() < 3 && begun.elapsed() < Duration::from_secs(90) {
        if core.launches.try_recv().is_ok() {
            back.push(begun.elapsed().as_millis());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    println!("ran: three agents behind a held client: back after {back:?} ms, limits asked {} times", client.asked.load(Ordering::SeqCst));
}
'''
open(p, "w").write(s)
