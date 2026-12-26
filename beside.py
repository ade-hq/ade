p = "crates/ade-core/tests/claude_real.rs"
s = open(p).read()
s += '''
/// `claude auth status` in `home`, as the core runs it: when it ended, what it said.
fn status_beside(home: &Path) -> (u128, Option<i32>, String) {
    let since = Instant::now();
    let done = Command::new(std::env::var("ADE_CLAUDE").unwrap())
        .args(["auth", "status"])
        .current_dir(home)
        .env("CLAUDE_CONFIG_DIR", home)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let said: Value = serde_json::from_slice(&done.stdout).unwrap_or(Value::Null);
    let said = format!("logged in {}, method {}", said["loggedIn"], said["authMethod"]);
    (since.elapsed().as_millis(), done.status.code(), said)
}

/// ADE-911: who is signed in, asked beside the client that has answered and is held.
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn measured_beside_a_client_that_is_held() {
    let service = stand_in();
    let mut core = core();
    let mut lost = Vec::new();
    for (seconds, twice) in [(0, false), (1, false), (4, false), (8, false), (12, false), (25, false), (12, true), (25, true)] {
        let word = format!("beside{seconds}{twice}");
        let (id, home) = account(&mut core, &word);
        if seconds > 0 {
            runs_out(&home, &word);
            service.treat(&word, renews_after(seconds));
        }
        let begun = Instant::now();
        let reading = limits(&mut core, &id);
        let answered = begun.elapsed().as_millis();
        let held = asked(&home).len();
        let ask = |n: usize| {
            let home = home.clone();
            thread::spawn(move || (n, status_beside(&home)))
        };
        let mut said = Vec::new();
        if twice {
            let both = [ask(1), ask(2), ask(3)];
            said.extend(both.map(|one| one.join().unwrap()));
        } else {
            for n in 1..=3 {
                said.push(ask(n).join().unwrap());
            }
        }
        let still = asked(&home).len();
        let gone = loop {
            if asked(&home).is_empty() {
                break begun.elapsed().as_millis();
            }
            assert!(begun.elapsed() < Duration::from_secs(120), "the client stays");
            thread::sleep(Duration::from_millis(50));
        };
        let whole = holds(&home, &word) || seconds == 0;
        let after = status_beside(&home);
        println!(
            "MEASURED renewal {seconds} s, {}: numbers {} after {answered} ms, held {held}; status {said:?}; the client still there {still}, gone after {gone} ms; renewals {}, sign-in {}; status after it {after:?}",
            if twice { "three at once" } else { "one after another" },
            !reading.is_null(),
            service.renewed(&word),
            if whole { "WHOLE" } else { "LOST" },
        );
        if !whole {
            lost.push(word);
        }
    }
    assert!(lost.is_empty(), "lost: {lost:?}");
}
'''
open(p, "w").write(s)
