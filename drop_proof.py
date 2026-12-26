# Probe only: a case that is red on purpose under the store's lock, one that is fine, and one in
# which only the check of the helper itself fails.
p = "crates/ade-core/src/ipc/control/tests.rs"
s = open(p).read()
s += '''
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drop_proof_red_on_purpose_under_the_lock() {
    let core = Core::start(FakeContainment::Session);
    drop(core.owner().await);
    let store = core.service().store_handle().unwrap();
    let _held = store.lock().unwrap();
    panic!("red on purpose");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drop_proof_fine() {
    let core = Core::start(FakeContainment::Session);
    drop(core.owner().await);
    tokio::time::sleep(Duration::from_secs(20)).await;
    drop(core.owner().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drop_proof_only_the_helpers_own_check_fails() {
    let mut core = Core::start(FakeContainment::Session);
    drop(core.owner().await);
    // The thread that ended is one whose core failed, and the case itself has nothing against it.
    let ended = core.thread.take().unwrap();
    core.thread = Some(thread::spawn(move || {
        ended.join().unwrap().unwrap();
        panic!("the core failed at its end");
    }));
    eprintln!("the case itself has nothing against it");
}
'''
open(p, "w").write(s)
