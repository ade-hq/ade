use super::{super::late_press::stored, *};

async fn watch(owner: &mut Client, ids: &[&str]) {
    let answer = owner
        .req("usage.limits.watch", json!({"account_ids":ids}))
        .await;
    assert_eq!(
        answer["ok"], true,
        "the visible limits lease is accepted: {answer}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_visible_limits_read_does_not_release_a_stopped_account_or_refresh_admission() {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    let at = now() - 6 * 60_000;
    let previous = answered(&scene.core, &scene.account, 100, Some(at + HOUR), at);
    let asked = scene.program.questions();
    scene.says(20);

    let mut second = scene.core.owner().await;
    watch(&mut scene.team.owner, &[&scene.account.id]).await;
    watch(&mut second, &[&scene.account.id]).await;
    tokio::time::timeout(BOUND, async {
        loop {
            let view = scene.team.owner.req("usage.limits", json!({})).await;
            let row = ok(&view)["accounts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["account_id"] == scene.account.id)
                .unwrap();
            if row["reading"]["windows"][0]["used_percent"] == 20 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the display shows the new reading");
    assert_eq!(
        scene.program.questions() - asked,
        1,
        "two screens share one read"
    );
    assert_eq!(
        stored(&scene.core, &scene.account),
        previous,
        "display sampling leaves the authoritative stop reading and question time alone"
    );
    assert!(
        scene.launches.try_recv().is_err(),
        "viewing the limits starts no agent"
    );

    let args = scene.args(Road::Resume);
    let answer = scene.press(&args).await;
    scene.started_once(&answer);
    assert_eq!(
        scene.program.questions() - asked,
        2,
        "the press still needs its own answer after the stop"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_two_screens_starts_four_old_reads_and_queues_the_fifth_once() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "vendor_command_timeout_ms = 12000\n",
        None,
    );
    let count = Arc::new(AtomicUsize::new(0));
    let reading = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let _launches = fake_codex_with_requests(&core, {
        let (count, reading, release) = (count.clone(), reading.clone(), release.clone());
        move |_, method| {
            if method == "account/rateLimits/read" && reading.load(Ordering::SeqCst) {
                count.fetch_add(1, Ordering::SeqCst);
                let until = Instant::now() + BOUND;
                while !release.load(Ordering::SeqCst) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
    });
    let mut owner = core.owner().await;
    let mut second = core.owner().await;
    let mut ids = Vec::new();
    for index in 0..5 {
        let account = Account::create_codex(&mut owner, &format!("old-{index}")).await;
        let at = now() - 6 * 60_000;
        answered(&core, &account, 50, Some(at + HOUR), at);
        ids.push(account.id);
    }
    let ids: Vec<_> = ids.iter().map(String::as_str).collect();
    reading.store(true, Ordering::SeqCst);
    watch(&mut owner, &ids).await;
    watch(&mut second, &ids).await;
    let opening = tokio::time::timeout(BOUND / 2, async {
        while count.load(Ordering::SeqCst) < 4 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        count.load(Ordering::SeqCst)
    })
    .await;
    release.store(true, Ordering::SeqCst);
    assert_eq!(opening.expect("four old reads start together"), 4);
    wait("the fifth account is read", || {
        (count.load(Ordering::SeqCst) >= 5).then_some(())
    })
    .await;
    assert_eq!(count.load(Ordering::SeqCst), 5, "one read per account");
}
