//! Accounts after a restart that renumbered a disk, and after a folder was moved or restored
//! (accounts.md 1.3).

use super::*;

const PERSON: &str = "person@example.invalid";

pub(super) fn wait_until(mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the core did not get there"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// How often the stand-in Codex was asked who is signed in, and how often about the limits.
#[derive(Default)]
struct Asked {
    person: AtomicUsize,
    limits: AtomicUsize,
}

impl Asked {
    fn person(&self) -> usize {
        self.person.load(Ordering::SeqCst)
    }

    fn limits(&self) -> usize {
        self.limits.load(Ordering::SeqCst)
    }
}

/// A Codex signed in as `person`, with room in its limits.
fn codex_of(fx: &Fixture, person: &Arc<Mutex<&'static str>>) -> Arc<Asked> {
    let asked = Arc::new(Asked::default());
    let (counted, person) = (asked.clone(), person.clone());
    fx.fake_codex(move |ctx, args| {
        assert_eq!(args, ["app-server"]);
        let request = codex_request(&ctx);
        if request["method"] == "account/rateLimits/read" {
            counted.limits.fetch_add(1, Ordering::SeqCst);
            let window =
                json!({"usedPercent":25,"windowDurationMins":300,"resetsAt":1_893_456_000});
            return codex_reply(
                &ctx,
                json!({"rateLimits":{"limitId":"codex","primary":window}}),
            );
        }
        assert_eq!(request["method"], "account/read");
        counted.person.fetch_add(1, Ordering::SeqCst);
        let email = *person.lock().unwrap();
        let account = json!({"type":"chatgpt","email":email,"planType":"pro"});
        codex_reply(&ctx, json!({"account":account,"requiresOpenaiAuth":true}));
    });
    asked
}

fn stored_number(fx: &Fixture, account: &Value) -> String {
    fx.db()
        .query_row(
            "SELECT home_file_id FROM accounts WHERE id = ?1",
            [account_id(account)],
            |row| row.get(0),
        )
        .unwrap()
}

fn store_number(fx: &Fixture, account: &Value, number: &str) {
    let changed = fx.db().execute(
        "UPDATE accounts SET home_file_id = ?1 WHERE id = ?2",
        params![number, account_id(account)],
    );
    assert_eq!(changed.unwrap(), 1);
}

fn present_number(fx: &Fixture, account: &Value) -> String {
    let home = fx.canonical_home(account);
    fx.core.client.paths.file_id(&home).unwrap().as_str().into()
}

/// Another folder with other contents at the account's path, on a disk with another number.
pub(super) fn restore_elsewhere(fx: &Fixture, account: &Value) {
    let home = fx.canonical_home(account);
    fs::rename(&home, home.with_extension("former")).unwrap();
    fs::create_dir(&home).unwrap();
    store_number(fx, account, "another-disk:former-folder");
}

fn listed(fx: &mut Fixture, account: &Value) -> Value {
    let rows = ok(fx.read("account.list", json!({"client":account["client"]})));
    (rows["accounts"].as_array().unwrap().iter())
        .find(|row| row["id"] == account["id"])
        .unwrap()
        .clone()
}

/// The account's only row on «Лимиты».
fn limits_row(fx: &Fixture) -> Value {
    let mut connection = fx.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts", "agents", "usage"]);
    fx.core.write(&mut *connection, &greeting);
    assert_eq!(fx.core.read(&mut *connection)["t"], "welcome");
    let limits = (fx.core).request(&mut *connection, 20, "usage.limits", json!({}));
    ok(limits)["accounts"][0].clone()
}

fn resolve(fx: &mut Fixture, account: &Value) -> Value {
    fx.read(
        "account.resolve",
        json!({"client":account["client"],"account_id":account["id"]}),
    )
}

/// What the person set up on the account, which a moved folder never costs them.
fn assert_kept(row: &Value, account: &Value) {
    for field in [
        "id",
        "label",
        "is_default",
        "limit_ceiling_percent",
        "kind",
        "overage",
        "projection",
        "created_at",
    ] {
        assert_eq!(row[field], account[field], "{field}: {row}");
    }
    assert!(row["home"].get("changed").is_none(), "{row}");
}

pub(super) fn press(fx: &mut Fixture, account: &Value) -> Value {
    ok(fx.read(
        "account.check_sign_in",
        json!({"account_id":account["id"],"same_account":true}),
    ))["account"]
        .clone()
}

#[test]
fn a_restart_that_renumbers_the_disk_leaves_every_account_usable() {
    let mut fx = Fixture::new();
    let person = Arc::new(Mutex::new(PERSON));
    let codex = codex_of(&fx, &person);
    let accounts = [
        fx.register("codex", &fx.dir("codex-work")),
        fx.register("claude_code", &fx.dir("claude-work")),
        fx.register("qwen_code", &fx.dir("qwen-work")),
        fx.register("antigravity", &fx.dir(".gemini/antigravity-cli")),
    ];
    let agy = agy_answering(&fx, "agy 1.5.28", &agy_answer(0, AGY_USAGE_RECORDED));
    for account in &accounts {
        let present = present_number(&fx, account);
        assert_eq!(stored_number(&fx, account), present);
        let (_, object) = present.split_once(':').unwrap();
        store_number(&fx, account, &format!("another-disk:{object}"));
    }
    let asked = |fx: &Fixture| {
        (
            codex.person() + codex.limits(),
            fx.claude_probes.lock().unwrap().len(),
            agy.load(Ordering::SeqCst),
        )
    };
    let before = asked(&fx);

    fx.restart();
    for account in &accounts {
        assert_eq!(stored_number(&fx, account), present_number(&fx, account));
        ok(resolve(&mut fx, account));
        let row = listed(&mut fx, account);
        assert_kept(&row, account);
        assert_eq!(row["sign_in"], account["sign_in"]);
    }
    assert_eq!(asked(&fx), before);
}

#[test]
fn a_restored_folder_of_the_same_person_returns_with_its_projects() {
    let mut fx = Fixture::new();
    let person = Arc::new(Mutex::new(PERSON));
    let codex = codex_of(&fx, &person);
    let home = fx.dir("codex-work");
    let registered = fx.register("codex", &home);
    let account = ok(fx.read(
        "account.update",
        json!({"account_id":registered["id"],"label":"Work","limit_ceiling_percent":80}),
    ))["account"]
        .clone();
    let (project, _) = project_and_role(&fx.db());
    let settings = json!({
        "project_id":project,"auto_move":false,
        "allowed":[{"account_id":account["id"],"client":"codex","spend_cap":null}],
    });
    ok(fx.read("account.project.set", settings.clone()));
    restore_elsewhere(&fx, &account);
    let before = codex.person();

    fx.restart();
    wait_until(|| stored_number(&fx, &account) == present_number(&fx, &account));
    assert_eq!(codex.person(), before + 1);
    ok(resolve(&mut fx, &account));
    let row = listed(&mut fx, &account);
    assert_kept(&row, &account);
    assert_eq!(row["sign_in"]["identity"], PERSON);
    assert_eq!(
        ok(fx.read("account.project.get", json!({"project_id":project})))["settings"],
        settings
    );
}

#[test]
fn another_person_in_the_folder_is_refused_until_the_press() {
    let mut fx = Fixture::new();
    let person = Arc::new(Mutex::new(PERSON));
    let codex = codex_of(&fx, &person);
    let home = fx.dir("codex-work");
    let account = fx.register("codex", &home);
    restore_elsewhere(&fx, &account);
    *person.lock().unwrap() = "somebody-else@example.invalid";
    let before = codex.person() + 1;

    fx.restart();
    wait_until(|| codex.person() == before);
    let details = refusal(resolve(&mut fx, &account), "account_unusable");
    assert_eq!(
        details,
        json!({"account_id":account["id"],"reason":"home_changed"})
    );
    let other = "somebody-else@example.invalid";
    // The page can say who is there and whom the account was recorded for.
    wait_until(|| listed(&mut fx, &account)["home"]["signed_in_as"] == other);
    let row = listed(&mut fx, &account);
    assert_eq!(row["home"]["state"], "ok");
    assert_eq!(row["home"]["changed"], true);
    assert_eq!(row["sign_in"], account["sign_in"]);
    assert_eq!(limits_row(&fx)["home"], "changed");
    assert_eq!(codex.limits(), 0);
    assert_eq!(codex.person(), before);

    let row = press(&mut fx, &account);
    assert_kept(&row, &account);
    assert_eq!(row["sign_in"]["identity"], other);
    assert!(row["home"].get("signed_in_as").is_none());
    assert_eq!(codex.person(), before + 1);
    ok(resolve(&mut fx, &account));
    assert!(limits_row(&fx).get("home").is_none());
}

/// Claude Code, Qwen Code and Antigravity tell ADE no name to compare (accounts.md 1.5).
#[test]
fn a_client_without_a_name_to_compare_waits_for_one_press_and_starts_nothing_before_it() {
    let mut fx = Fixture::start("", true);
    let agy = agy_answering(&fx, "agy 1.5.28", &agy_answer(0, AGY_USAGE_RECORDED));
    let accounts = [
        (fx.register("claude_code", &fx.dir(".claude")), "signed_in"),
        (fx.register("qwen_code", &fx.dir("qwen-work")), "configured"),
        (
            fx.register("antigravity", &fx.dir(".gemini/antigravity-cli")),
            "signed_in",
        ),
    ];
    for (account, _) in &accounts {
        restore_elsewhere(&fx, account);
    }
    let qwen = fx.canonical_home(&accounts[1].0);
    fs::write(qwen.join("oauth_creds.json"), "{}").unwrap();
    let claude = fx.claude_probes.lock().unwrap().len();
    let read = agy.load(Ordering::SeqCst);

    fx.restart();
    for (account, _) in &accounts {
        let details = refusal(resolve(&mut fx, account), "account_unusable");
        assert_eq!(details["reason"], "home_changed", "{account}");
        assert_eq!(listed(&mut fx, account)["home"]["changed"], true);
    }
    assert_eq!(fx.claude_probes.lock().unwrap().len(), claude);
    assert_eq!(agy.load(Ordering::SeqCst), read);

    for (account, state) in &accounts {
        let row = press(&mut fx, account);
        assert_kept(&row, account);
        assert_eq!(row["sign_in"]["state"], *state, "{row}");
        assert_eq!(stored_number(&fx, account), present_number(&fx, account));
        ok(resolve(&mut fx, account));
    }
    assert_eq!(fx.claude_probes.lock().unwrap().len(), claude + 1);
    assert_eq!(agy.load(Ordering::SeqCst), read + 1);
}

/// The press is no dead end: the folder is the account's, and what is left is its sign-in.
#[test]
fn the_press_on_a_signed_out_folder_takes_it_and_says_signed_out() {
    let mut fx = Fixture::start("", true);
    let account = fx.register("claude_code", &fx.dir(".claude"));
    assert_eq!(account["sign_in"]["state"], "signed_in");
    restore_elsewhere(&fx, &account);
    fx.restart();
    *fx.claude_status.lock().unwrap() = ClaudeStatus::SignedOut;

    let row = press(&mut fx, &account);
    assert_kept(&row, &account);
    assert_eq!(row["sign_in"]["state"], "signed_out");
    let details = refusal(resolve(&mut fx, &account), "account_unusable");
    assert_eq!(details["reason"], "signed_out");
}

#[test]
fn a_folder_on_a_disk_that_is_mounted_later_is_missing_until_then() {
    let mut fx = Fixture::new();
    let account = fx.register("claude_code", &fx.dir("claude-work"));
    let present = present_number(&fx, &account);
    let (_, object) = present.split_once(':').unwrap();
    store_number(&fx, &account, &format!("another-disk:{object}"));
    let home = fx.canonical_home(&account);
    let away = home.with_extension("away");
    fs::rename(&home, &away).unwrap();

    fx.restart();
    let details = refusal(resolve(&mut fx, &account), "account_unusable");
    assert_eq!(details["reason"], "home_missing");
    assert_eq!(listed(&mut fx, &account)["home"]["state"], "missing");

    fs::rename(&away, &home).unwrap();
    ok(resolve(&mut fx, &account));
    assert_kept(&listed(&mut fx, &account), &account);
}

/// Registered through a link: the folder went to a new disk, the link was turned there, and the
/// old disk is gone.
#[test]
fn a_folder_behind_a_turned_link_is_named_as_changed_and_taken_by_the_press() {
    let mut fx = Fixture::new();
    let person = Arc::new(Mutex::new(PERSON));
    let codex = codex_of(&fx, &person);
    let former = fx.dir("old-disk/codex-work");
    let new = fx.dir("new-disk/codex-work");
    let link = fx.home.join("disk");
    ade_platform::fixture_fs::link_directory(former.parent().unwrap(), &link).unwrap();
    let account = fx.register("codex", &link.join("codex-work"));
    let before = codex.person();

    // The path leads nowhere, although the former folder still stands.
    remove_link(&link).unwrap();
    assert_eq!(listed(&mut fx, &account)["home"]["state"], "missing");

    ade_platform::fixture_fs::link_directory(new.parent().unwrap(), &link).unwrap();
    fs::remove_dir_all(former.parent().unwrap()).unwrap();
    let row = listed(&mut fx, &account);
    assert_eq!(row["home"]["state"], "ok");
    assert_eq!(row["home"]["changed"], true);
    assert_eq!(limits_row(&fx)["home"], "changed");
    let details = refusal(resolve(&mut fx, &account), "account_unusable");
    assert_eq!(details["reason"], "home_changed");
    assert_eq!(codex.person(), before);

    let row = press(&mut fx, &account);
    assert_kept(&row, &account);
    assert_eq!(row["home"]["path"], account["home"]["path"]);
    assert_eq!(codex.person(), before + 1);
    let present = fx.core.client.paths.file_id(&new).unwrap();
    assert_eq!(stored_number(&fx, &row), present.as_str());
    ok(resolve(&mut fx, &row));
}
