# A whole team comes back after adehq starts again: how many questions, and how long until the last one stands.
import re, runpy, os
here = os.path.dirname(os.path.abspath(__file__))
runpy.run_path(os.path.join(here, "m911.py"))
p = "crates/ade-core/src/ipc/control/tests/account_plan/standing/goes_on.rs"
s = open(p).read()
s += '''
async fn a_team_comes_back(first: usize, second: usize) {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(&core, &pair.project, &[(&pair.first, None), (&pair.second, None)], &[], false);
    let on = [(&pair.first, first), (&pair.second, second)];
    for (account, agents) in on {
        for i in 0..agents {
            let key = format!("agent-{}-{i}", if account.id == pair.first.id { "a" } else { "b" });
            let on = (pair.project.as_str(), account);
            idle_role(&core, &mut owner, on, &key, &["reboot"]).await;
        }
        fs::write(account.home.join("auth-method"), "claude.ai").unwrap();
    }
    let homes = [pair.first.home.clone(), pair.second.home.clone()];
    let begun = std::time::Instant::now();
    let _owner = restarts_after(&mut core, |_| {
        for home in &homes {
            fs::write(home.join("asked"), "").unwrap();
        }
    })
    .await;
    let up = begun.elapsed().as_millis();
    let mut back = Vec::new();
    while back.len() < first + second && begun.elapsed() < Duration::from_secs(300) {
        if core.launches.try_recv().is_ok() {
            back.push(begun.elapsed().as_millis() - up);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let asked = homes.map(|home| fs::read(home.join("asked")).unwrap().len());
    println!(
        "ran: a team of {first} and {second}: {} back, the first after {:?} ms, the last after {:?} ms, asked {asked:?}",
        back.len(), back.first(), back.last()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whole_team_of_ten() {
    a_team_comes_back(10, 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whole_team_of_eight_on_two() {
    a_team_comes_back(4, 4).await;
}
'''
open(p, "w").write(s)
