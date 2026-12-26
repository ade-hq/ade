import runpy
runpy.run_path("beside3.py")
f="crates/ade-core/tests/claude_real.rs"
s=open(f).read()
s+='''
/// How one control asks, from the call of ADE-721 to the call of the core.
#[derive(Clone, Copy, Debug)]
struct Call {
    safe: bool,
    cleared: bool,
    switches: bool,
    empty_folder: bool,
    piped: bool,
}

fn status_by(root: &Path, home: &Path, call: Call) -> (u128, Option<i32>, String) {
    let folder = root.join("empty-folder");
    let own_home = root.join("own-home");
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(&own_home).unwrap();
    let mut command = Command::new(std::env::var("ADE_CLAUDE").unwrap());
    if call.safe {
        command.arg("--safe-mode");
    }
    command.args(["auth", "status"]);
    command.current_dir(if call.empty_folder { &folder } else { home });
    if call.cleared {
        let given = ["PATH", "HTTPS_PROXY", "NODE_EXTRA_CA_CERTS", "ANTHROPIC_BASE_URL"];
        command.env_clear();
        for name in given {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .env("HOME", &own_home)
            .env("LANG", "C.UTF-8")
            .env("CI", "1")
            .env("CLAUDE_CODE_DISABLE_TERMINAL_TITLE", "1")
            .env("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
    }
    if call.switches {
        for name in [
            "DISABLE_AUTOUPDATER",
            "DISABLE_TELEMETRY",
            "DISABLE_ERROR_REPORTING",
            "CLAUDE_CODE_DISABLE_FEATURE_FLAGS",
        ] {
            command.env(name, "1");
        }
    }
    command.env("CLAUDE_CONFIG_DIR", home);
    let since = Instant::now();
    let done = if call.piped {
        command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = command.spawn().unwrap();
        drop(child.stdin.take());
        child.wait_with_output().unwrap()
    } else {
        command.stdin(std::process::Stdio::null());
        command.output().unwrap()
    };
    let said: Value = serde_json::from_slice(&done.stdout).unwrap_or(Value::Null);
    let said = format!("logged in {}, method {}", said["loggedIn"], said["authMethod"]);
    (since.elapsed().as_millis(), done.status.code(), said)
}

/// ADE-958: what makes the status renew a sign-in. One thing is changed at a time.
#[test]
#[ignore = "needs the official Claude Code build; claude-real.yml runs it"]
fn control_of_the_status() {
    let mut core = core();
    let root = std::env::temp_dir().join("ade-control");
    fs::create_dir_all(&root).unwrap();
    let old = Call { safe: true, cleared: true, switches: true, empty_folder: true, piped: true };
    let own = Call { safe: false, cleared: false, switches: false, empty_folder: false, piped: false };
    let calls = [
        ("the call of ADE-721", old),
        ("the call of the core", own),
        ("the core's, safe mode", Call { safe: true, ..own }),
        ("the core's, environment cleared", Call { cleared: true, ..own }),
        ("the core's, four switches", Call { switches: true, ..own }),
        ("the core's, empty folder", Call { empty_folder: true, ..own }),
        ("the core's, pipes", Call { piped: true, ..own }),
    ];
    // Asked before: nothing at all, its limits a moment ago, its limits a day ago.
    for before in ["nothing", "a moment ago", "a day ago, the copy of the limits too"] {
        for (number, (name, call)) in calls.into_iter().enumerate() {
            if before != "nothing" && number > 1 {
                continue;
            }
            for seconds in [4, 12] {
                let word = format!("c{}n{number}r{seconds}", before.len());
                let home = if before == "nothing" {
                    let home = root.join(&word);
                    fs::create_dir_all(&home).unwrap();
                    let state = json!({"hasCompletedOnboarding": true, "theme": "dark",
                        "oauthAccount": {
                            "accountUuid": ACCOUNT, "emailAddress": "owner@example.invalid",
                            "displayName": "Stand-in", "organizationUuid": ORGANIZATION,
                            "organizationName": "Stand-in", "organizationRole": "admin",
                            "workspaceRole": null, "organizationType": "claude_max",
                            "billingType": "stripe_subscription", "hasExtraUsageEnabled": false,
                    }});
                    fs::write(home.join(".claude.json"), state.to_string()).unwrap();
                    home
                } else {
                    let (_, home) = account(&mut core, &word);
                    let file = home.join(".claude.json");
                    let mut state = saved(&file);
                    if before != "a moment ago" {
                        a_day_back(&mut state);
                    }
                    fs::write(&file, state.to_string()).unwrap();
                    home
                };
                runs_out(&home, &word);
                stand_in().treat(&word, renews_after(seconds));
                let said = status_by(&root, &home, call);
                // A renewal that nobody waits for any more ends at the service after its time.
                thread::sleep(Duration::from_secs(seconds));
                println!(
                    "CONTROL {name}, asked before: {before}, renewal {seconds} s: {}, renewals {}; {said:?}",
                    whole(&home, &word),
                    stand_in().renewed(&word),
                );
            }
        }
    }
}
'''
open(f,"w").write(s)
