//! Probe only: how long the store is held while a long conversation goes to another account.
use std::{
    io::Write as _,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_store_beside_a_long_copy() {
    let line = json!({"type": "assistant", "text": "x".repeat(64 * 1024)}).to_string();
    for round in 0..3 {
        for mib in [0, 16, 64, 256] {
            for agent in [true, false] {
                let core = Core::start(FakeContainment::Cgroup);
                let mut owner = core.owner().await;
                let pair = Pair::claude(&core, &mut owner, false).await;
                let (source, file) = past(&core, &pair.first.home, Some(&pair.first.id));
                let mut long = fs::OpenOptions::new().append(true).open(&file).unwrap();
                for _ in 0..mib * 16 {
                    writeln!(long, "{line}").unwrap();
                }
                drop(long);
                let done = Arc::new(AtomicBool::new(false));
                let stop = done.clone();
                let store = core.service().store_handle().unwrap();
                let other = thread::spawn(move || {
                    let mut longest = Duration::ZERO;
                    while !stop.load(Ordering::Relaxed) {
                        let asked = Instant::now();
                        drop(store.lock().unwrap());
                        longest = longest.max(asked.elapsed());
                        thread::sleep(Duration::from_millis(1));
                    }
                    longest
                });
                let (op, args) = if agent {
                    let role = json!({"key": "worker", "title": "Worker"});
                    let args = json!({"project_id": pair.project, "role": role,
                        "client": "claude_code", "account_id": pair.second.id,
                        "resume_past": source});
                    ("agent.start", args)
                } else {
                    let cwd = json!({"kind": "project", "project_id": pair.project});
                    let args = json!({"cwd": cwd, "resume_past": source,
                        "target_account_id": pair.second.id});
                    ("terminal.create", args)
                };
                let pressed = Instant::now();
                let answer = owner.mutation(op, args, Uuid::now_v7()).await;
                let took = pressed.elapsed();
                done.store(true, Ordering::Relaxed);
                let longest = other.join().unwrap();
                println!(
                    "LOCK round {round}, {mib} MiB, {op}: answered in {} ms, the longest wait of \
                     another for the store {} ms",
                    took.as_millis(),
                    longest.as_millis()
                );
                ok(&answer);
                last_launch(&core);
            }
        }
    }
}
