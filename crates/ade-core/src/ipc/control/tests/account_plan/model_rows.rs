//! Which names a Claude subscription has to choose from where its own list is not to be had
//! (docs/contracts/core-ipc.md 14.3, ADE-818). Windows and macOS run these cases too.
use super::*;

const EVERY_NAME: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];
/// adehq does not ask on Windows.
fn on_windows() -> bool {
    ade_platform::host_os() == ade_platform::HostOs::Windows
}

async fn account_of(core: &Core) -> (Account, Client) {
    let mut owner = core.owner().await;
    let client = AccountClient::ClaudeCode;
    let account = Account::register(core, &mut owner, "first", client, false).await;
    let (picker, _) = core
        .hello(core.owner_pid, None, &["accounts", "account_model_catalog"])
        .await;
    (account, picker)
}

async fn options(picker: &mut Client, account: &Account) -> Value {
    let args = json!({"client":"claude_code","account_id":account.id});
    let answer = picker.req("account.model_options", args).await;
    ok(&answer).clone()
}

fn names(options: &Value) -> Vec<&str> {
    let models = options["models"].as_array().unwrap();
    models
        .iter()
        .map(|model| model["id"].as_str().unwrap())
        .collect()
}

/// As a reading that brought this refusal leaves the account.
fn refused(core: &Core, account: &Account, why: &str) {
    // Adding an account stores no reading; the reason stands beside one.
    account.reading(core, 20, now() + 3_600_000);
    let set = "UPDATE account_readings SET reading = json_set(reading, '$.failure', ?1) \
               WHERE account_id = ?2";
    let changed = core.db().execute(set, params![why, account.id]);
    assert_eq!(changed.unwrap(), 1);
}

fn assert_organization(options: &Value) {
    assert_eq!(options["models"], json!([]), "{options}");
    assert_eq!(options["default_model"], Value::Null);
    let catalog = &options["catalog"];
    assert_eq!(catalog["source"], Value::Null);
    assert_eq!(catalog["status"], "unavailable");
    assert_eq!(catalog["error"], "unsupported");
    assert_eq!(catalog["refreshable"], false);
    assert_eq!(catalog["set_by_organization"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_policy_that_is_seen_leaves_no_name_and_says_whose_the_models_are() {
    let core = Core::start(FakeContainment::Cgroup);
    let (account, mut picker) = account_of(&core).await;
    let before = options(&mut picker, &account).await;
    assert_eq!(names(&before), EVERY_NAME);
    assert_eq!(before["catalog"].get("set_by_organization"), None);
    // What the service has saved in the folder counts on every system.
    fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
    assert_organization(&options(&mut picker, &account).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_organization_policy_hides_a_configured_default_model() {
    let core = Core::start(FakeContainment::Cgroup);
    let (account, mut picker) = account_of(&core).await;
    fs::write(account.home.join("settings.json"), r#"{"model":"haiku"}"#).unwrap();
    let unmanaged = options(&mut picker, &account).await;
    assert_eq!(unmanaged["default_model"], "haiku", "{unmanaged}");

    let remote_settings = account.home.join("remote-settings.json");
    fs::write(&remote_settings, "{}").unwrap();
    assert_organization(&options(&mut picker, &account).await);

    if on_windows() {
        fs::remove_file(remote_settings).unwrap();
        let unmanaged = options(&mut picker, &account).await;
        assert_eq!(unmanaged["default_model"], "haiku", "{unmanaged}");
        core.machine
            .set_faults(|faults| faults.claude_registry_policy_seen = true);
        assert_organization(&options(&mut picker, &account).await);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_machine_files_under_program_files_are_a_policy_on_windows_alone() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (account, mut picker) = account_of(&core).await;
    let options = options(&mut picker, &account).await;
    if on_windows() {
        assert_organization(&options);
    } else {
        assert_eq!(names(&options), EVERY_NAME);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_is_not_asked_has_the_documented_names() {
    let core = Core::start(FakeContainment::Cgroup);
    let (account, mut picker) = account_of(&core).await;
    let before = options(&mut picker, &account).await;
    assert_eq!(names(&before), EVERY_NAME);
    assert_eq!(before["catalog"]["refreshable"], !on_windows());

    // A blocked version knows every name; a refused one may not know the newest.
    for (why, expected) in [
        ("claude_model_call", &EVERY_NAME[..]),
        ("claude_version_unsupported", &EVERY_NAME[..3]),
    ] {
        refused(&core, &account, why);
        let options = options(&mut picker, &account).await;
        assert_eq!(names(&options), expected, "{why}");
        let catalog = &options["catalog"];
        assert_eq!(catalog["source"], "documented", "{why}");
        assert_eq!(catalog["status"], "ready", "{why}");
        assert_eq!(catalog["error"], Value::Null, "{why}");
        assert_eq!(catalog["refreshable"], false, "{why}");
        assert_eq!(catalog.get("set_by_organization"), None, "{why}");
    }
}
