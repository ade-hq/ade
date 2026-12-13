//! Qwen Code accounts against role tabs and shell tabs through the real dispatcher
//! (accounts.md 1.5, 1.8): what is and what is not a sign-in tab, and the presence check that a
//! role start runs before it resolves the account.

use super::*;

#[path = "move_by_hand.rs"]
mod move_by_hand;

/// A fixture whose `qwen` answers `--version`, exits at once when it has no arguments (a shell tab,
/// a sign-in tab) and stays up for a role launch.
fn qwen_fixture() -> (Fixture, PathBuf) {
    let fixture = Fixture::new(FakeContainment::Cgroup);
    fs::create_dir_all(&fixture.bin).unwrap();
    // A shell tab names the program by its path, and the path has to exist.
    fs::write(fixture.bin.join("qwen"), "").unwrap();
    fixture.machine.register_program(
        fixture.bin.join("qwen"),
        Arc::new(|process, args| {
            if args == ["--version"] {
                process.write_out(b"qwen 0.29.9\n").unwrap();
            } else if !args.is_empty() {
                process.write_out(b"ADE role fixture\n").unwrap();
                let _ = process.sleep(Duration::from_secs(60));
            }
        }),
    );
    let home = fixture.account_home.with_file_name("qwen-selected");
    fs::create_dir(&home).unwrap();
    (fixture, home)
}

fn register(fixture: &mut Fixture, home: &Path) -> Value {
    let registered = ok(fixture.write(
        "account.register",
        json!({"client":"qwen_code","path":home,"kind":"subscription","label":"Qwen fixture"}),
    ));
    registered["account"].clone()
}

fn start_qwen_role(fixture: &mut Fixture, account: &Value) -> Value {
    let mut args = fixture.start_args();
    args["client"] = json!("qwen_code");
    args["account_id"] = account["id"].clone();
    fixture.write("agent.start", args)
}

fn state_of(fixture: &mut Fixture, account: &Value) -> Value {
    let listed = ok(fixture.read("account.list", json!({})));
    listed["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == account["id"])
        .unwrap()["sign_in"]
        .clone()
}

/// Make the stored check older than the freshness period of accounts.md 1.5.
fn age_the_check(fixture: &Fixture, account: &Value) {
    let updated = fixture
        .db()
        .execute(
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.checked_at', '2020-01-01T00:00:00Z')
             WHERE id = ?1",
            [account["id"].as_str().unwrap()],
        )
        .unwrap();
    assert_eq!(updated, 1);
}

#[test]
fn a_running_qwen_role_does_not_block_the_sign_in_of_its_account() {
    let (mut fixture, home) = qwen_fixture();
    let account = register(&mut fixture, &home);
    let role = ok(start_qwen_role(&mut fixture, &account));
    assert_eq!(role["terminal"]["state"], "running");
    // The role's stored terminal runs `qwen` with no sign-in mark, so it is no sign-in tab.
    let login = ok(fixture.write("account.sign_in", json!({"account_id":account["id"]})));
    assert_ne!(login["terminal_id"], role["terminal"]["id"]);
}

#[test]
fn a_bare_qwen_shell_tab_keeps_its_respawn_and_a_sign_in_tab_does_not() {
    let (mut fixture, home) = qwen_fixture();
    let account = register(&mut fixture, &home);
    let program = fixture.bin.join("qwen");
    let tab = ok(fixture.write(
        "terminal.create",
        json!({
            "cwd":{"kind":"project","project_id":fixture.project},
            "shell":{"program":program,"args":[]},
            "accounts":[{"client":"qwen_code","account_id":account["id"],"resolved_by":"explicit"}],
        }),
    ));
    let id = tab["terminal"]["id"].clone();
    wait_exited(&mut fixture, &id);
    let respawned = ok(fixture.write(
        "terminal.respawn",
        json!({"terminal_id":id,"expect_generation":1}),
    ));
    assert_eq!(respawned["terminal"]["generation"], 2);
    // The tab `account.sign_in` opens carries the mark, and its respawn is refused.
    let login = ok(fixture.write("account.sign_in", json!({"account_id":account["id"]})));
    wait_exited(&mut fixture, &login["terminal_id"]);
    let details = failed(
        fixture.write(
            "terminal.respawn",
            json!({"terminal_id":login["terminal_id"],"expect_generation":1}),
        ),
        "conflict",
        false,
    );
    assert_eq!(details["state"], "sign_in_tab");
}

fn wait_exited(fixture: &mut Fixture, id: &Value) {
    let bound = Instant::now() + BOUND;
    loop {
        // A sign-in tab runs in the account's home, outside the project, so all tabs are listed.
        let listed = ok(fixture.read("terminal.list", json!({})));
        if listed["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tab| tab["id"] == *id && tab["state"] == "exited")
        {
            return;
        }
        assert!(
            Instant::now() < bound,
            "terminal {id} did not exit: {listed}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_role_start_reads_a_credential_file_that_appeared_since_the_last_check() {
    let (mut fixture, home) = qwen_fixture();
    let account = register(&mut fixture, &home);
    assert_eq!(state_of(&mut fixture, &account)["state"], "unknown");
    // The owner signed in outside ADE, and the stored check is old.
    fs::write(home.join("oauth_creds.json"), "synthetic-not-read").unwrap();
    age_the_check(&fixture, &account);
    ok(start_qwen_role(&mut fixture, &account));
    let sign_in = state_of(&mut fixture, &account);
    assert_eq!(sign_in["state"], "configured", "{sign_in}");
    assert_eq!(sign_in["source"], "credential_present");
}

#[test]
fn a_role_start_reads_a_credential_file_that_is_gone() {
    let (mut fixture, home) = qwen_fixture();
    fs::write(home.join("oauth_creds.json"), "synthetic-not-read").unwrap();
    let account = register(&mut fixture, &home);
    assert_eq!(state_of(&mut fixture, &account)["state"], "configured");
    fs::remove_file(home.join("oauth_creds.json")).unwrap();
    age_the_check(&fixture, &account);
    ok(start_qwen_role(&mut fixture, &account));
    assert_eq!(state_of(&mut fixture, &account)["state"], "unknown");
}

#[test]
fn a_role_start_inside_the_freshness_period_does_not_read_the_folder() {
    let (mut fixture, home) = qwen_fixture();
    let account = register(&mut fixture, &home);
    fs::write(home.join("oauth_creds.json"), "synthetic-not-read").unwrap();
    ok(start_qwen_role(&mut fixture, &account));
    assert_eq!(state_of(&mut fixture, &account)["state"], "unknown");
}

#[test]
fn an_inherited_sign_in_mark_reaches_no_role() {
    // The fixture's login shell carries `ADE_ACCOUNT_SIGN_IN` (see `FixtureShells`).
    let (mut fixture, home) = qwen_fixture();
    let account = register(&mut fixture, &home);
    let role = ok(start_qwen_role(&mut fixture, &account));
    let names: String = fixture
        .db()
        .query_row(
            "SELECT env_names FROM terminals WHERE id = ?1",
            [role["terminal"]["id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!names.contains("ADE_ACCOUNT_SIGN_IN"), "{names}");
    let login = ok(fixture.write("account.sign_in", json!({"account_id":account["id"]})));
    assert_ne!(login["terminal_id"], role["terminal"]["id"]);
}

#[test]
fn a_qwen_start_with_another_clients_account_probes_nothing() {
    let (mut fixture, home) = qwen_fixture();
    register(&mut fixture, &home);
    let claude = fixture.account();
    let claude = json!({"id": claude});
    age_the_check(&fixture, &claude);
    let refused = start_qwen_role(&mut fixture, &claude);
    assert_eq!(
        refused["error"]["details"]["reason"], "client_mismatch",
        "{refused}"
    );
    // The stored check of the Claude account is as it was: no status call, no write.
    let checked: String = fixture
        .db()
        .query_row(
            "SELECT json_extract(sign_in, '$.checked_at') FROM accounts WHERE id = ?1",
            [claude["id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(checked, "2020-01-01T00:00:00Z");
    // A changed sign-in is written before it is published, so no `account.updated` followed.
}

#[test]
fn role_trust_uses_a_generation_file_and_preserves_the_qwen_home() {
    let (mut fixture, home) = qwen_fixture();
    let original = "{\n  // existing trust rule\n  \"/other\": \"DO_NOT_TRUST\"\n}\n";
    let trust = home.join("trustedFolders.json");
    fs::write(&trust, original).unwrap();
    let account = register(&mut fixture, &home);
    let start = ok(start_qwen_role(&mut fixture, &account));
    let cwd = start["terminal"]["cwd"].as_str().unwrap();
    let settings = fixture
        .settings(&start)
        .with_file_name("qwen-trusted-folders.json");
    let effective: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(effective[cwd], "TRUST_FOLDER");
    assert_eq!(effective["/other"], "DO_NOT_TRUST");
    assert_eq!(fs::read_to_string(&trust).unwrap(), original);
    ok(fixture.write("agent.stop", target(&start)));
    assert!(!settings.exists());
}
