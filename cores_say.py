# Probe only. Every line of a case names the case, every core says at its end what was started and
# asked, and a case that is already red takes no other down with it.
p = "crates/ade-core/src/ipc/control/tests.rs"
s = open(p).read()
a = "mod account_plan;\n"
assert s.count(a) == 1
s = s.replace(a, '''macro_rules! eprintln {
    ($($part:tt)*) => {
        std::eprintln!(
            "[{}] {}",
            std::thread::current().name().and_then(|name| name.rsplit("::").next()).unwrap_or("-"),
            format!($($part)*)
        )
    };
}

''' + a)
b = '''            if self.lifetime.stop(BOUND).unwrap() == Stopped::Forced {
                // The stop waited out its whole bound: something still holds the service.
                assert!(thread::panicking(), "the core did not stop by itself");
                return;
            }
            thread.join().unwrap().unwrap();
'''
assert s.count(b) == 1
s = s.replace(b, '''            self.says_its_starts();
            if thread::panicking() {
                let stopped = self.lifetime.stop(BOUND);
                let forced = !matches!(&stopped, Ok(how) if *how != Stopped::Forced);
                eprintln!("CORE of a red case: forced {forced}");
                if !forced {
                    eprintln!("CORE of a red case: its thread ended well {}",
                        matches!(thread.join(), Ok(Ok(()))));
                }
                return;
            }
''' + b)
s = s.replace("impl Drop for Core {\n", '''impl Core {
    /// Nothing here panics: it can run while a case is being torn down.
    fn says_its_starts(&self) {
        let red = thread::panicking();
        let Some(service) = self.service.upgrade() else {
            eprintln!("CORE red={red}: gone");
            return;
        };
        let file = service.platform.paths.dirs().state.join("ade.sqlite3");
        drop(service);
        let Ok(db) = Connection::open(file) else {
            return;
        };
        let _ = db.busy_timeout(Duration::from_secs(5));
        let count = |sql: &str, of: &str, since: i64| {
            db.query_row(sql, params![of, since], |row| row.get::<_, i64>(0)).unwrap_or(-1)
        };
        let Ok(mut accounts) = db.prepare("SELECT id, home_path, label FROM accounts") else {
            return;
        };
        let Ok(rows) = accounts.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
        }) else {
            return;
        };
        let admitted = crate::supervisor::duty::ADMITTED
            .lock()
            .map(|all| all.clone())
            .unwrap_or_default();
        for (id, home, label) in rows.flatten() {
            let home = PathBuf::from(home);
            let word = home.join("auth-method");
            let says = fs::read_to_string(&word).unwrap_or_else(|_| "-".into());
            let since = fs::metadata(&word)
                .and_then(|data| data.modified())
                .ok()
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|at| i64::try_from(at.as_millis()).ok())
                .unwrap_or(i64::MAX);
            let asked = fs::read(home.join("asked")).map_or(0, |asked| asked.len());
            let sql = "SELECT count(*) FROM generations
                       WHERE instr(launch, ?1) > 0 AND started_at >= ?2";
            let after: Vec<_> = (admitted.iter())
                .filter(|one| one.0 == id && one.1 >= since)
                .map(|one| (one.1 - since, one.2, one.3))
                .collect();
            eprintln!(
                "CORE red={red} account={label} says={says} asked={asked} generations={} \\
                 since_the_word={} recovery_starts_since_the_word={after:?}",
                count(sql, &id, 0),
                count(sql, &id, since),
            );
        }
        let told = "SELECT coalesce(group_concat(line, ' | '), '-') FROM
            (SELECT kind || ':' || coalesce(reason, '-') || '@' || (at % 1000000) AS line
             FROM recovery_history WHERE ?1 = ?1 AND ?2 = ?2 ORDER BY at)";
        let told = db.query_row(told, params!["", 0], |row| row.get::<_, String>(0));
        eprintln!("CORE red={red} history {}", told.unwrap_or_default());
    }
}

impl Drop for Core {
''')
open(p, "w").write(s)
