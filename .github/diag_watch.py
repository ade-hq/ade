# Only in the probe's copy: prints each change of the work, the block, the move and the letters.
import sys
p='crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/orderly_stop/silent_sign_in/under_way.rs'
s=open(p).read()
a='async fn a_try_that_fails_after_the_night_is_told_once() {\n    let (team, role, work) = waits_for_the_client().await;\n'
assert s.count(a)==1
s=s.replace(a,a+'''    let _watch = {
        let (db, trace) = (team.core.db(), team.core.trace.clone());
        let (tab, task) = (role.terminal["id"].as_str().unwrap().to_owned(), work.task.clone());
        let begun = Instant::now();
        std::thread::spawn(move || {
            let one = |sql: &str, id: &str| -> String {
                let mut rows = db.prepare(sql).unwrap();
                let rows = rows.query_map([id], |row| row.get::<_, Option<String>>(0)).unwrap();
                rows.map(|row| row.unwrap_or_else(|_| None).unwrap_or_else(|| "NULL".into()))
                    .collect::<Vec<_>>()
                    .join(" | ")
            };
            let (mut seen, mut stages) = (vec![String::new(); 5], 0);
            while begun.elapsed() < Duration::from_secs(25) {
                let look = [
                    ("work", one("SELECT worker_ended FROM task_assignments WHERE task_id = ?1", &task)),
                    ("block", one("SELECT block_id || ' ' || coalesce(cleared_at, 'stands') || ' ' || skipped FROM account_move_blocks WHERE terminal_id = ?1 ORDER BY created_at", &tab)),
                    ("move", one("SELECT state || ' ' || coalesce(outcome, '-') || ' ' || coalesce(failure, '-') FROM account_moves WHERE terminal_id = ?1 ORDER BY created_at", &tab)),
                    ("runs", one("SELECT n || ' ' || coalesce(ended_at, 'open') || ' ' || coalesce(end_reason, '-') FROM generations WHERE terminal_id = ?1 ORDER BY n", &tab)),
                    ("told", one("SELECT text FROM messages WHERE task_id = ?1 AND kind = 'notice' ORDER BY id", &task)),
                ];
                for (at, (name, value)) in look.into_iter().enumerate() {
                    if seen[at] != value {
                        println!("WATCH {} {} {name}: {}", begun.elapsed().as_millis(), timestamp(now()), value.replace('\\n', " / "));
                        seen[at] = value;
                    }
                }
                let events = trace.0.lock().unwrap();
                for event in events.iter().skip(stages) {
                    let line = format!("{event:?}");
                    if ["account.", "tasks.", "notifications."].iter().any(|part| line.contains(part)) {
                        println!("WATCH {} trace: {line}", begun.elapsed().as_millis());
                    }
                }
                stages = events.len();
                drop(events);
                std::thread::sleep(Duration::from_millis(4));
            }
        })
    };
''')
g='    gate.open();\n    assert_eq!(meanwhile, (1, 0, json!(true)));\n    wait("the word about the failed try"'
assert s.count(g)==1
s=s.replace(g,'''    println!("GATE OPENS, meanwhile {meanwhile:?}");
    gate.open();
    // The assertion comes after the watch, so that both faults show in one round.
    tokio::time::sleep(Duration::from_secs(9)).await;
    println!("AFTER THE GATE told {}", work.told(&team.core).len());
    assert_eq!(meanwhile, (1, 0, json!(true)));
    wait("the word about the failed try"''')
open(p,'w').write(s)
