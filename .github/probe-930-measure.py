from pathlib import Path

manifest = Path("crates/ade-core/Cargo.toml")
manifest.write_text(manifest.read_text().replace(
    'features = ["bundled", "modern_sqlite"]',
    'features = ["bundled", "modern_sqlite", "trace"]',
))
src = manifest.parent / "src"

with (src / "store/mod.rs").open("a") as file:
    file.write(r'''
#[cfg(test)]
impl Store {
    pub(crate) fn test_trace_unread_reads(&mut self) -> Arc<std::sync::atomic::AtomicUsize> {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let count = Arc::new(AtomicUsize::new(0));
        let traced = count.clone();
        let measuring = std::thread::current().id();
        self.connection.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(move |event: TraceEvent<'_>| {
                if std::thread::current().id() == measuring
                    && let TraceEvent::Stmt(_, sql) = event
                    && sql.split_whitespace().next().is_some_and(|word| {
                        word.eq_ignore_ascii_case("SELECT") || word.eq_ignore_ascii_case("WITH")
                    })
                {
                    traced.fetch_add(1, Ordering::Relaxed);
                }
            }),
        ).unwrap();
        count
    }
}
''')

with (src / "pty/unread.rs").open("a") as file:
    file.write(r'''
#[cfg(test)]
impl Manager {
    pub(crate) fn test_notification_look(
        &self,
        service: &std::sync::Arc<Service>,
        terminal: &str,
        shift: u64,
    ) {
        use std::time::{Duration, Instant};
        let session = self.get(terminal).unwrap();
        let running = session.running().unwrap();
        running.agent.as_ref().unwrap().observe(
            service,
            session.ring.head(),
            Instant::now() + Duration::from_secs(shift),
        );
    }
}
''')

with (src / "ipc/control/tests/stop_reasons/unread.rs").open("a") as file:
    file.write(r'''
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn count_unread_store_reads_for_eight_standing_workers() {
    use crate::{
        agents::{turn_end::ToldUnread, waits::unread_letters},
        wire::tasks::TaskHolder,
    };
    use rusqlite::params;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    ok(&team.owner.req(
        "account.update", json!({"account_id": team.account, "overage": "none"}),
    ).await);
    let pm = team.starts(&core, "pm", "pm").await;
    let pm_id = pm.started["role"]["id"].as_str().unwrap().to_owned();
    let mut workers = Vec::new();
    for n in 0..8 {
        let worker = team.worker(&core, &format!("waiting-{n}")).await;
        leave_letter(&mut team, &worker).await;
        worker.begins(&core, "Count the reads");
        worker.stops(&core);
        looks_for_unread(&core, &team, &worker);
        workers.push(worker);
    }

    let db = core.db();
    for n in 0..6 {
        let key = format!("other-{n}");
        db.execute(
            "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?3, 'claude_code', 'never_started', ?4, ?4)",
            params![Uuid::now_v7().to_string(), team.project, key, now()],
        ).unwrap();
    }
    for worker in &workers {
        let terminal = worker.terminal();
        let current = i64::try_from(worker.generation()).unwrap();
        for offset in 1..=4 {
            db.execute(
                "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
                                          core_instance, started_at, ended_at, launch)
                 SELECT terminal_id, n + ?3, 'ended', boot, unit_kind, cwd_canonical,
                        core_instance, started_at - ?3, ?4, launch
                 FROM generations WHERE terminal_id = ?1 AND n = ?2",
                params![terminal, current, offset, now() + MINUTE],
            ).unwrap();
        }
    }
    drop(db);

    let service = core.service();
    let shared = service.store_handle().unwrap();
    assert_eq!(shared.lock().unwrap().roles(Some(&team.project), false).unwrap().len(), 15);

    for (owner, shift, label) in [(false, 60, "routed"), (true, 120, "person-already-told")] {
        let queries = {
            let mut store = shared.lock().unwrap();
            for worker in &workers {
                let terminal = worker.terminal();
                let mut adapter = store.claude_generation(terminal, worker.generation()).unwrap().unwrap();
                let role = &adapter.binding.role_id;
                let queued = unread_letters(&store, role).unwrap();
                let letter = queued.first().unwrap();
                let since = parse_limit_timestamp(&letter.sent_at).unwrap();
                assert_eq!(store.generations_after(role, since).unwrap().len(), 5);
                adapter.turn.told_unread = Some(ToldUnread {
                    letter: letter.id.clone(),
                    generation: worker.generation(),
                    since,
                    role_mail: !owner,
                });
                if owner {
                    adapter.turn.told_letters.insert(letter.id.clone());
                } else {
                    adapter.turn.told_roles.insert(
                        letter.id.clone(),
                        TaskHolder::Role { role_id: pm_id.clone() },
                    );
                }
                store.save_claude(terminal, &adapter).unwrap();
            }
            store.test_trace_unread_reads()
        };
        for worker in &workers {
            service.pty.test_unread_later(worker.terminal(), 10 * MINUTE);
            service.pty.test_notification_look(&service, worker.terminal(), shift);
        }
        let count = queries.load(Ordering::Relaxed);
        assert!(count >= 8, "all eight standing workers were read");
        println!("ADE930_SQL_READS {label} {count}");
    }
}
''')
