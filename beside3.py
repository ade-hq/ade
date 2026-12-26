p = "crates/ade-core/tests/claude_real.rs"
s = open(p).read()
s += '''
/// `claude auth status` in `home`, as the core runs it: how long it took, how it ended, what it said.
fn status_beside(home: &Path, key: bool) -> (u128, Option<i32>, String) {
    let since = Instant::now();
    let mut command = Command::new(std::env::var("ADE_CLAUDE").unwrap());
    command
        .args(["auth", "status"])
        .current_dir(home)
        .env("CLAUDE_CONFIG_DIR", home)
        .stdin(std::process::Stdio::null());
    if key {
        command.env("ANTHROPIC_API_KEY", "made-up-key");
    }
    let done = command.output().unwrap();
    let said: Value = serde_json::from_slice(&done.stdout).unwrap_or(Value::Null);
    let said = format!("logged in {}, method {}", said["loggedIn"], said["authMethod"]);
    (since.elapsed().as_millis(), done.status.code(), said)
}

/// So many of these questions at once in one folder.
fn at_once(home: &Path, count: usize) -> Vec<(u128, Option<i32>, String)> {
    let asked: Vec<_> = (0..count)
        .map(|_| {
            let home = home.to_owned();
            thread::spawn(move || status_beside(&home, false))
        })
        .collect();
    asked.into_iter().map(|one| one.join().unwrap()).collect()
}

/// Puts every time in it back by a day.
fn a_day_back(value: &mut Value) -> usize {
    match value {
        Value::Array(items) => items.iter_mut().map(a_day_back).sum(),
        Value::Object(items) => items.values_mut().map(a_day_back).sum(),
        Value::Number(number) => {
            let Some(at) = number.as_i64().filter(|at| *at > 1_500_000_000_000) else {
                return 0;
            };
            *value = json!(at - 86_400_000);
            1
        }
        Value::String(text) => {
            let Ok(at) = DateTime::parse_from_rfc3339(text) else {
                return 0;
            };
            let at = at.with_timezone(&Utc) - TimeDelta::days(1);
            *value = json!(at.to_rfc3339_opts(SecondsFormat::Millis, true));
            1
        }
        _ => 0,
    }
}

/// A folder whose sign-in has run out, and whose renewal takes so long. The copy of its limits is new.
/// `used`: what else the client keeps there is of a moment ago, of a day ago, or nothing.
fn renewing(core: &mut Core, word: &str, seconds: u64, used: &str) -> (Value, PathBuf) {
    let (id, home) = account(core, word);
    let file = home.join(".claude.json");
    let mut state = saved(&file);
    let limits = state[KEPT].clone();
    match used {
        "a day ago" => {
            let times = a_day_back(&mut state);
            println!("MEASURED {word}: {times} times put back");
        }
        "never" => {
            let kept = ["hasCompletedOnboarding", "theme", "oauthAccount"];
            let all = state.as_object_mut().unwrap();
            let names: Vec<_> = all.keys().cloned().collect();
            println!("MEASURED {word}: it kept {names:?}");
            all.retain(|name, _| kept.contains(&name.as_str()));
        }
        _ => {}
    }
    state[KEPT] = limits;
    fs::write(&file, state.to_string()).unwrap();
    if seconds > 0 {
        runs_out(&home, word);
        stand_in().treat(word, renews_after(seconds));
    }
    (id, home)
}

fn whole(home: &Path, word: &str) -> &'static str {
    let first = saved(&home.join(".credentials.json"));
    let kept = &first["claudeAiOauth"]["refreshToken"];
    if *kept == renewal(word, stand_in().renewed(word)) {
        "WHOLE"
    } else {
        "LOST"
    }
}

/// ADE-911: who is signed in, asked beside the client that has answered and is held.
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn measured_beside_a_client_that_is_held() {
    let mut core = core();
    let mut lost = Vec::new();
    for (folder, used) in ["never", "a day ago"].into_iter().enumerate() {
        for seconds in [4, 12, 25] {
            for count in [1, 3, 8] {
                let word = format!("beside{folder}r{seconds}x{count}");
                let (id, home) = renewing(&mut core, &word, seconds, used);
                let begun = Instant::now();
                let reading = limits(&mut core, &id);
                let answered = begun.elapsed().as_millis();
                let held = asked(&home).len();
                let said = at_once(&home, count);
                let told = begun.elapsed().as_millis();
                let still = asked(&home).len();
                while !asked(&home).is_empty() {
                    assert!(begun.elapsed() < Duration::from_secs(120), "the client stays");
                    thread::sleep(Duration::from_millis(50));
                }
                let gone = begun.elapsed().as_millis();
                let end = whole(&home, &word);
                println!(
                    "MEASURED beside, used {used}, renewal {seconds} s, {count} at once: {end}, renewals {}; numbers {} after {answered} ms, held {held}; all told after {told} ms, client still there {still}, gone after {gone} ms; {said:?}; then {:?}",
                    stand_in().renewed(&word),
                    !reading.is_null(),
                    status_beside(&home, false),
                );
                if end == "LOST" {
                    lost.push(word);
                }
            }
        }
    }
    assert!(lost.is_empty(), "lost: {lost:?}");
}

/// The control: the same question with no held client beside it. It has to lose slow renewals, or the
/// case above shows nothing.
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn measured_with_no_client_held() {
    let mut core = core();
    let mut lost = 0;
    for (folder, used) in ["a moment ago", "never", "a day ago"].into_iter().enumerate() {
        for seconds in [4, 12, 25] {
            for count in [1, 3] {
                let word = format!("alone{folder}r{seconds}x{count}");
                let (_, home) = renewing(&mut core, &word, seconds, used);
                let said = at_once(&home, count);
                // A renewal that nobody waits for any more ends at the service after its time.
                thread::sleep(Duration::from_secs(seconds));
                let end = whole(&home, &word);
                lost += usize::from(end == "LOST");
                println!(
                    "MEASURED alone, used {used}, renewal {seconds} s, {count} at once: {end}, renewals {}; {said:?}; then {:?}",
                    stand_in().renewed(&word),
                    status_beside(&home, false),
                );
            }
        }
    }
    assert!(lost > 0, "the control loses nothing");
}

/// ADE-958: a client whose input stays open is asked to introduce itself and for nothing else.
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn measured_an_introduction() {
    let mut core = core();
    for (seconds, key, used) in [
        (0, false, "never"),
        (12, false, "never"),
        (25, false, "never"),
        (0, false, "a day ago"),
        (12, false, "a day ago"),
        (25, false, "a day ago"),
        (12, true, "a day ago"),
    ] {
        let word = format!("intro{}{seconds}{key}", used.len());
        let (_, home) = renewing(&mut core, &word, seconds, used);
        let before = stand_in().worked(&word);
        let mut command = Command::new(std::env::var("ADE_CLAUDE").unwrap());
        command
            .args(["--safe-mode", "--setting-sources", "", "--settings"])
            .arg("{\\"disableAllHooks\\":true}")
            .args(["--strict-mcp-config", "--tools", "", "--print", "--output-format"])
            .args(["stream-json", "--verbose", "--no-session-persistence"])
            .args(["--input-format", "stream-json"])
            .current_dir(&home)
            .env("CLAUDE_CONFIG_DIR", &home)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        if key {
            command.env("ANTHROPIC_API_KEY", "made-up-key");
        }
        let begun = Instant::now();
        let mut client = command.spawn().unwrap();
        let mut input = client.stdin.take().unwrap();
        writeln!(
            input,
            "{}",
            json!({"type": "control_request", "request_id": "who", "request": {"subtype": "initialize"}})
        )
        .unwrap();
        let output = client.stdout.take().unwrap();
        let (tell, told) = std::sync::mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let line: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                if line["type"] == "control_response" {
                    let _ = tell.send(line["response"].clone());
                }
            }
        });
        let answer = told.recv_timeout(Duration::from_secs(60)).unwrap_or(Value::Null);
        let answered = begun.elapsed().as_millis();
        thread::sleep(Duration::from_secs(if seconds == 0 { 3 } else { 31 }));
        let ran_on = client.try_wait().unwrap().is_none();
        drop(input);
        let code = client.wait().unwrap().code();
        reader.join().unwrap();
        println!(
            "MEASURED introduction, used {used}, renewal {seconds} s, key {key}: {}, renewals {}; answered {} after {answered} ms, account {}; stayed {ran_on}, ended {code:?}; a turn before {before}, after {}; status then {:?}",
            whole(&home, &word),
            stand_in().renewed(&word),
            answer["subtype"],
            answer["response"]["account"],
            stand_in().worked(&word),
            status_beside(&home, key),
        );
    }
}
'''
open(p, "w").write(s)
