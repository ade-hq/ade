//! The models of a Claude Code subscription: asked with the limits, kept only of an answer that
//! proves the sign-in, and never worth a wait for a start or a check (ADE-841, core-ipc.md 14.3).

use std::thread;

use super::*;
use crate::claude_answers;

/// What the core waits for a client here: more than the wait for the list.
const WAIT: Duration = Duration::from_secs(15);
/// Far under the 3 s after which the list is asked for.
const AT_ONCE: Duration = Duration::from_millis(2_000);
const OLD_MS: i64 = 10 * 60 * 1_000;
/// A shorter wait for a client, which every request here outlasts.
const SHORT: Duration = Duration::from_millis(4_000);
/// When numbers come so late in it that the second question would end after it.
const LATE: Duration = Duration::from_millis(1_500);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Service {
    /// It gives numbers to this question, which proves the sign-in.
    Answers,
    /// No network: the client gives its own copy of old numbers, and answers about the models
    /// with what it has.
    Away,
    /// Nobody is signed in any more.
    Nobody,
}

struct Script {
    service: Service,
    models: Vec<&'static str>,
    /// The client never answers the question about the models.
    silent: bool,
    /// `auth status` names another folder, as a wrapper of the client can, which confirms no
    /// sign-in.
    elsewhere: bool,
    /// How long the numbers take to come.
    delay: Duration,
    /// The client does not know the question about the models and fails on it.
    fails: bool,
    /// The client answers the question about the models with a turn of a model.
    calls: bool,
}

struct Claude {
    script: Mutex<Script>,
    log: Mutex<Vec<&'static str>>,
}

fn listed(models: &[&str]) -> Vec<u8> {
    let mut entries = vec![json!({"value": "default", "resolvedModel": "claude-opus-5-6"})];
    entries.extend(
        models
            .iter()
            .map(|value| json!({"value": value, "resolvedModel": format!("claude-{value}-5-6")})),
    );
    let response = json!({"subtype": "success", "request_id": "ade-models",
                          "response": {"models": entries}});
    format!(
        "{}\n",
        json!({"type": "control_response", "response": response})
    )
    .into_bytes()
}

impl Claude {
    fn change(&self, change: impl FnOnce(&mut Script)) {
        change(&mut self.script.lock().unwrap());
    }

    fn count(&self, what: &str) -> usize {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| **entry == what)
            .count()
    }

    fn note(&self, what: &'static str) {
        self.log.lock().unwrap().push(what);
    }

    fn run(&self, ctx: &ProcCtx, args: &[String]) {
        let words: Vec<_> = args.iter().map(String::as_str).collect();
        match words.as_slice() {
            ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
            ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                let (signed_in, elsewhere) = {
                    let script = self.script.lock().unwrap();
                    (script.service != Service::Nobody, script.elsewhere)
                };
                let config = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                let mut folder = Path::new(config.unwrap());
                if elsewhere {
                    folder = folder.parent().unwrap();
                }
                let status = json!({
                    "configDirectory": folder,
                    "authMethod": if signed_in { "claude.ai" } else { "none" },
                });
                let _ = ctx.write_out(status.to_string().as_bytes());
                ctx.exit(u32::from(!signed_in));
            }
            ["auth", "login"] => ctx.exit(0),
            [.., "--input-format", "stream-json"] => self.question(ctx),
            _ => panic!("unexpected Claude arguments: {words:?}"),
        }
    }

    fn question(&self, ctx: &ProcCtx) {
        let (service, models, delay) = {
            let script = self.script.lock().unwrap();
            (script.service, script.models.clone(), script.delay)
        };
        thread::sleep(delay);
        if service == Service::Nobody {
            claude_answers::nobody(ctx);
        } else {
            let age = if service == Service::Away { OLD_MS } else { 0 };
            let given = chrono::Utc::now().timestamp_millis() - age;
            claude_answers::answer_with(ctx, claude_answers::Limits::recorded(given));
        }
        self.note("answered");
        // A client that would answer about its models whether or not it was asked: only the rule
        // of the sign-in keeps such a list out.
        if service == Service::Away {
            let _ = ctx.write_out(&listed(&models));
        }
        let mut input = Vec::new();
        loop {
            match ctx.next_event(true, Duration::from_millis(10)) {
                Ok(Event::Input(bytes)) => {
                    input.extend(bytes);
                    if input.ends_with(b"\n") && !std::mem::take(&mut input).is_empty() {
                        self.note("asked for models");
                        if self.script.lock().unwrap().fails {
                            let _ = ctx.write_out(b"Error: not the question about the limits\n");
                            ctx.exit(1);
                            return self.note("closed");
                        }
                        if self.script.lock().unwrap().calls {
                            let turn = json!({"type": "result", "num_turns": 1});
                            let _ = ctx.write_out(format!("{turn}\n").as_bytes());
                        }
                        if !self.script.lock().unwrap().silent {
                            let _ = ctx.write_out(&listed(&models));
                        }
                    }
                }
                Ok(Event::Eof) => return self.note("closed"),
                Ok(_) => {}
                Err(_) => return,
            }
        }
    }
}

/// A core with one Claude Code account. `None` on Windows, where the core never asks.
fn account(script: Script) -> Option<(Fixture, Arc<Claude>, String)> {
    account_waiting(script, WAIT)
}

/// Restarts the core with this long a wait for a client.
fn wait_for_clients(fx: &mut Fixture, wait: Duration) {
    fs::write(
        fx.core.client.paths.dirs().config.join("config.toml"),
        format!(
            "reading_min_interval_ms = 1\nvendor_command_timeout_ms = {}\n",
            wait.as_millis()
        ),
    )
    .unwrap();
    fx.restart();
}

fn account_waiting(script: Script, wait: Duration) -> Option<(Fixture, Arc<Claude>, String)> {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        return None;
    }
    let mut fx = Fixture::start("", true);
    wait_for_clients(&mut fx, wait);
    let claude = Arc::new(Claude {
        script: Mutex::new(script),
        log: Mutex::default(),
    });
    let double = claude.clone();
    fx.machine.register_program(
        fx._root.path().join("bin/claude"),
        Arc::new(move |ctx, args| double.run(&ctx, &args)),
    );
    let home = fx.dir("listed");
    let id = account_id(&fx.register("claude_code", &home)).to_owned();
    Some((fx, claude, id))
}

/// Models in an order that no sorting gives.
fn answers() -> Script {
    Script {
        service: Service::Answers,
        models: vec!["sonnet", "opus", "extra", "haiku"],
        silent: false,
        elsewhere: false,
        delay: Duration::ZERO,
        fails: false,
        calls: false,
    }
}

/// The account as the core stores it.
fn stored(fx: &mut Fixture, id: &str) -> Value {
    let accounts = ok(fx.read("account.list", json!({"client": "claude_code"})));
    let found = accounts["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|account| account["id"] == id);
    found.unwrap().clone()
}

fn request(fx: &Fixture, op: &str, args: Value) -> Value {
    let mut connection = fx.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts", "account_model_catalog"]);
    fx.core.write(&mut *connection, &greeting);
    assert_eq!(fx.core.read(&mut *connection)["t"], "welcome");
    ok(fx.core.request(&mut *connection, 20, op, args))
}

fn options(fx: &Fixture, id: &str) -> Value {
    let args = json!({"client": "claude_code", "account_id": id});
    request(fx, "account.model_options", args)
}

fn refresh(fx: &Fixture, id: &str) -> Value {
    let args = json!({"client": "claude_code", "account_id": id, "mode": "force"});
    request(fx, "account.model_options_refresh", args)
}

fn ids(options: &Value) -> Vec<&str> {
    let models = options["models"].as_array().unwrap();
    models
        .iter()
        .map(|model| model["id"].as_str().unwrap())
        .collect()
}

#[test]
fn the_list_of_an_account_is_the_programs_own_in_its_order_and_outlives_the_core() {
    let Some((mut fx, claude, id)) = account(answers()) else {
        return;
    };
    assert_eq!(claude.count("asked for models"), 1);
    let listed = options(&fx, &id);
    assert_eq!(
        ids(&listed),
        ["sonnet", "opus", "extra", "haiku"],
        "{listed}"
    );
    assert_eq!(listed["models"][1]["resolved_id"], "claude-opus-5-6");
    assert_eq!(listed["default_model"], "claude-opus-5-6");
    let catalog = &listed["catalog"];
    assert_eq!(catalog["source"], "vendor_client", "{catalog}");
    assert_eq!(catalog["status"], "ready");
    assert_eq!(catalog["refreshable"], true);
    // A client that did not negotiate the catalogue is given no list of the subscription.
    let args = json!({"client": "claude_code", "account_id": id});
    let old = ok(fx.read("account.model_options", args));
    assert_eq!(old["models"], json!([]), "{old}");
    assert_eq!(old["default_model"], "claude-opus-5-6");
    fx.restart();
    assert_eq!(options(&fx, &id), listed);
}

#[test]
fn an_answer_without_a_proved_sign_in_leaves_the_kept_list_as_it_was() {
    let Some((fx, claude, id)) = account(answers()) else {
        return;
    };
    let kept = options(&fx, &id);
    claude.change(|script| {
        script.service = Service::Away;
        script.models = vec!["sonnet"];
    });
    let after = refresh(&fx, &id);
    assert_eq!(ids(&after), ids(&kept), "{after}");
    assert_eq!(
        after["catalog"]["fetched_at"],
        kept["catalog"]["fetched_at"]
    );
    assert_eq!(after["catalog"]["status"], "stale", "{after}");
    assert_eq!(after["catalog"]["error"], "source_failed");
    assert_eq!(ids(&options(&fx, &id)), ids(&kept));
}

#[test]
fn until_a_list_is_proved_the_documented_names_stand() {
    let away = Script {
        service: Service::Away,
        ..answers()
    };
    let Some((fx, claude, id)) = account(away) else {
        return;
    };
    let named = options(&fx, &id);
    assert_eq!(ids(&named), ["opus", "sonnet", "haiku", "fable"], "{named}");
    assert_eq!(named["catalog"]["source"], "documented");
    assert_eq!(named["catalog"]["status"], "stale");
    assert_eq!(named["catalog"]["fetched_at"], Value::Null);
    assert_eq!(named["default_model"], Value::Null);
    assert_eq!(claude.count("asked for models"), 0);
    claude.change(|script| script.service = Service::Answers);
    let listed = refresh(&fx, &id);
    assert_eq!(
        ids(&listed),
        ["sonnet", "opus", "extra", "haiku"],
        "{listed}"
    );
    assert_eq!(listed["catalog"]["status"], "ready");
}

#[test]
fn a_sign_in_confirmed_later_trades_the_documented_names_for_the_list() {
    // A program that brings no list, and an `auth status` that confirms nothing.
    let unconfirmed = Script {
        models: Vec::new(),
        elsewhere: true,
        ..answers()
    };
    let Some((mut fx, claude, id)) = account(unconfirmed) else {
        return;
    };
    let named = options(&fx, &id);
    assert_eq!(ids(&named), ["opus", "sonnet", "haiku", "fable"], "{named}");
    assert_eq!(named["catalog"]["refreshable"], false, "{named}");
    claude.change(|script| {
        script.models = answers().models;
        script.elsewhere = false;
    });
    let checked = ok(fx.read("account.check_sign_in", json!({"account_id": id})));
    assert_eq!(checked["account"]["sign_in"]["state"], "signed_in");
    // An open form sends this by itself for names that are stale and can be refreshed.
    let askable = options(&fx, &id);
    assert_eq!(askable["catalog"]["status"], "stale", "{askable}");
    assert_eq!(askable["catalog"]["refreshable"], true);
    let args = json!({"client": "claude_code", "account_id": id, "mode": "if_stale"});
    let listed = request(&fx, "account.model_options_refresh", args);
    assert_eq!(
        ids(&listed),
        ["sonnet", "opus", "extra", "haiku"],
        "{listed}"
    );
}

#[test]
fn a_sign_out_takes_the_list_with_it() {
    let Some((mut fx, claude, id)) = account(answers()) else {
        return;
    };
    claude.change(|script| script.service = Service::Nobody);
    ok(fx.read("account.read_limits", json!({"account_id": id})));
    let gone = options(&fx, &id);
    assert_eq!(gone["models"], json!([]), "{gone}");
    claude.change(|script| {
        script.service = Service::Away;
        script.models = vec!["sonnet"];
    });
    let checked = ok(fx.read("account.check_sign_in", json!({"account_id": id})));
    assert_eq!(checked["account"]["sign_in"]["state"], "signed_in");
    let named = options(&fx, &id);
    assert_eq!(named["catalog"]["source"], "documented", "{named}");
}

/// Waits until the client has been asked for its models `asked` times and every client has left.
fn until_left(claude: &Claude, asked: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while claude.count("asked for models") < asked
        || claude.count("closed") < claude.count("answered")
    {
        assert!(
            Instant::now() < deadline,
            "{:?}",
            claude.log.lock().unwrap()
        );
        thread::sleep(Duration::from_millis(20));
    }
}

/// A core whose account has no list yet: its registration proved no sign-in. From now on the
/// client answers about the limits, and never about its models.
fn without_a_list() -> Option<(Fixture, Arc<Claude>, String)> {
    let away = Script {
        service: Service::Away,
        silent: true,
        ..answers()
    };
    let (fx, claude, id) = account(away)?;
    claude.change(|script| script.service = Service::Answers);
    Some((fx, claude, id))
}

fn read_at_once(fx: &mut Fixture, id: &str) {
    let asked = Instant::now();
    ok(fx.read("account.read_limits", json!({"account_id": id})));
    assert!(asked.elapsed() < AT_ONCE, "{:?}", asked.elapsed());
}

#[test]
fn a_reading_and_a_check_do_not_wait_for_the_list() {
    let Some((mut fx, claude, id)) = without_a_list() else {
        return;
    };
    let answered = claude.count("answered");
    // The client is left to be asked, and a second reading takes what is stored.
    read_at_once(&mut fx, &id);
    read_at_once(&mut fx, &id);
    assert_eq!(claude.count("answered"), answered + 1);
    // A check needs the folder, and has it at once, before the client was asked.
    claude.change(|script| script.service = Service::Away);
    let asked = Instant::now();
    let checked = ok(fx.read("account.check_sign_in", json!({"account_id": id})));
    assert!(asked.elapsed() < AT_ONCE, "{:?}", asked.elapsed());
    assert_eq!(checked["account"]["sign_in"]["state"], "signed_in");
    assert_eq!(claude.count("asked for models"), 0);
}

#[test]
fn a_client_that_brought_no_list_is_asked_again_only_by_a_refresh() {
    let Some((mut fx, claude, id)) = without_a_list() else {
        return;
    };
    read_at_once(&mut fx, &id);
    until_left(&claude, 1);
    let answered = claude.count("answered");
    let deadline = Instant::now() + Duration::from_secs(10);
    // The core can still be at the end of that client, and then gives what is stored.
    while claude.count("answered") == answered {
        assert!(Instant::now() < deadline, "no second reading");
        read_at_once(&mut fx, &id);
        thread::sleep(Duration::from_millis(20));
    }
    until_left(&claude, 1);
    assert_eq!(claude.count("asked for models"), 1);
    // A refresh that brings no models changes no name and says that it failed.
    claude.change(|script| {
        script.silent = false;
        script.models = Vec::new();
    });
    let still = refresh(&fx, &id);
    assert_eq!(ids(&still), ["opus", "sonnet", "haiku", "fable"], "{still}");
    assert_eq!(still["catalog"]["status"], "stale", "{still}");
    assert_eq!(still["catalog"]["error"], "source_failed");
    claude.change(|script| script.models = answers().models);
    let listed = refresh(&fx, &id);
    assert_eq!(
        ids(&listed),
        ["sonnet", "opus", "extra", "haiku"],
        "{listed}"
    );
    assert_eq!(claude.count("asked for models"), 3);
}

#[test]
fn a_kept_list_is_asked_for_again_only_when_it_is_a_day_old() {
    let Some((mut fx, claude, id)) = account(answers()) else {
        return;
    };
    let kept = fx.core.client.paths.dirs().cache.join("model-lists");
    let kept = kept.join(format!("{id}.json"));
    claude.change(|script| script.models = vec!["sonnet", "fable"]);
    // Read again after a restart, the list has the age that its file tells.
    let mut aged = |age: i64| {
        let mut list: Value = serde_json::from_slice(&fs::read(&kept).unwrap()).unwrap();
        list["read_at"] = json!(chrono::Utc::now().timestamp_millis() - age);
        fs::write(&kept, list.to_string()).unwrap();
        fx.restart();
        let left = claude.count("closed");
        read_at_once(&mut fx, &id);
        // The client has left, so it has been asked whatever it was going to be.
        let deadline = Instant::now() + Duration::from_secs(10);
        while claude.count("closed") == left {
            assert!(Instant::now() < deadline, "the client did not leave");
            thread::sleep(Duration::from_millis(20));
        }
        claude.count("asked for models")
    };
    let hour = 60 * 60 * 1_000;
    assert_eq!(aged(23 * hour), 1);
    assert_eq!(aged(25 * hour), 2);
    let deadline = Instant::now() + Duration::from_secs(10);
    // The core can still be at the end of that client.
    while ids(&options(&fx, &id)) != ["sonnet", "fable"] {
        assert!(Instant::now() < deadline, "the new list was not kept");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_default_row_reads_the_settings_of_the_account_and_of_the_project() {
    let Some((fx, _, id)) = account(answers()) else {
        return;
    };
    let home = fx.home.join("listed");
    fs::write(home.join("settings.json"), r#"{"model":"haiku"}"#).unwrap();
    assert_eq!(options(&fx, &id)["default_model"], "haiku");

    let folder = fx.dir("work");
    let canonical = fx.core.client.paths.canonicalize(&folder).unwrap();
    let file = fx.core.client.paths.file_id(&folder).unwrap();
    let path = canonical.as_path().to_str().unwrap();
    let project = Uuid::now_v7().to_string();
    fx.db()
        .execute(
            "INSERT INTO projects (id, key, name, path, canonical_path, file_id, common_dir,
              common_dir_file_id, state, added_at, updated_at)
             VALUES (?1, 'work', 'Work', ?2, ?2, ?3, ?2, '1:2', 'ok', 1, 1)",
            params![
                project,
                path,
                serde_json::to_value(&file).unwrap().as_str().unwrap()
            ],
        )
        .unwrap();
    fs::create_dir_all(folder.join(".claude")).unwrap();
    let local = folder.join(".claude/settings.local.json");
    fs::write(&local, r#"{"model":"sonnet"}"#).unwrap();
    let args = json!({"client": "claude_code", "account_id": id, "project_id": project});
    let of_project = request(&fx, "account.model_options", args.clone());
    assert_eq!(of_project["default_model"], "sonnet", "{of_project}");
    // A file that cannot be read leaves the row without a name.
    fs::write(&local, "not settings").unwrap();
    let broken = request(&fx, "account.model_options", args);
    assert_eq!(broken["default_model"], Value::Null, "{broken}");
    assert_eq!(options(&fx, &id)["default_model"], "haiku");
}

#[test]
fn a_check_has_the_numbers_that_come_shortly_before_its_deadline() {
    // An account that is being added, on a slow line, and a client that ignores the
    // question about its models.
    let slow = Script {
        silent: true,
        delay: LATE,
        ..answers()
    };
    let Some((mut fx, _, id)) = account_waiting(slow, SHORT) else {
        return;
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while stored(&mut fx, &id)["sign_in"]["state"] != "signed_in" {
        assert!(Instant::now() < deadline, "{}", stored(&mut fx, &id));
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_refresh_has_the_numbers_that_come_shortly_before_its_deadline() {
    let Some((mut fx, claude, id)) = account(answers()) else {
        return;
    };
    wait_for_clients(&mut fx, SHORT);
    claude.change(|script| {
        script.silent = true;
        script.delay = LATE;
    });
    let before = stored(&mut fx, &id)["limits"]["read_at"].clone();
    refresh(&fx, &id);
    let after = stored(&mut fx, &id);
    assert!(after["limits"]["read_at"].is_string(), "{after}");
    assert_ne!(after["limits"]["read_at"], before, "{after}");
}

#[test]
fn a_list_that_comes_after_an_early_answer_is_kept() {
    // A slow line, and a client that does answer about its models: the check of the account
    // that is being added has had its numbers by then.
    let slow = Script {
        delay: LATE,
        ..answers()
    };
    let Some((mut fx, claude, id)) = account_waiting(slow, SHORT) else {
        return;
    };
    until_listed(&fx, &claude, &id, 1);
    // A check by hand of an account that is signed in, with no list yet.
    claude.change(|script| {
        script.silent = true;
        script.delay = Duration::ZERO;
        script.models = vec!["haiku", "fable"];
    });
    ok(fx.write("account.sign_in", json!({"account_id": id})));
    until_left(&claude, 2);
    claude.change(|script| {
        script.silent = false;
        script.delay = LATE;
    });
    wait_for_clients(&mut fx, SHORT);
    let checked = ok(fx.read("account.check_sign_in", json!({"account_id": id})));
    assert_eq!(checked["account"]["sign_in"]["state"], "signed_in");
    until_listed(&fx, &claude, &id, 3);
}

/// The program's own list stands, and it is the one of the `asked`th question about models.
fn until_listed(fx: &Fixture, claude: &Claude, id: &str, asked: usize) {
    until_left(claude, asked);
    let deadline = Instant::now() + Duration::from_secs(10);
    while options(fx, id)["catalog"]["source"] != "vendor_client" {
        assert!(Instant::now() < deadline, "{}", options(fx, id));
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(claude.count("asked for models"), asked);
}

#[test]
fn a_sign_in_in_the_same_folder_drops_the_list_and_the_miss_of_before() {
    let Some((mut fx, claude, id)) = account(answers()) else {
        return;
    };
    assert_eq!(ids(&options(&fx, &id)), answers().models);
    let sign_in = |fx: &mut Fixture| {
        ok(fx.write("account.sign_in", json!({"account_id": id})));
    };
    // Another person signs in there, and their program brings no list.
    claude.change(|script| script.silent = true);
    sign_in(&mut fx);
    until_left(&claude, 2);
    let named = options(&fx, &id);
    assert_eq!(named["catalog"]["source"], "documented", "{named}");
    // The next reading does not ask it for one again.
    let answered = claude.count("answered");
    let deadline = Instant::now() + Duration::from_secs(10);
    while claude.count("answered") == answered {
        assert!(Instant::now() < deadline, "no second reading");
        read_at_once(&mut fx, &id);
        thread::sleep(Duration::from_millis(20));
    }
    until_left(&claude, 2);
    assert_eq!(claude.count("asked for models"), 2);
    // A sign-in after it does, whoever was missed before.
    claude.change(|script| {
        script.silent = false;
        script.models = vec!["haiku", "fable"];
    });
    sign_in(&mut fx);
    let deadline = Instant::now() + Duration::from_secs(10);
    while ids(&options(&fx, &id)) != ["haiku", "fable"] {
        assert!(Instant::now() < deadline, "{}", options(&fx, &id));
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn what_the_first_answer_proved_counts_when_the_client_then_fails() {
    let failing = Script {
        fails: true,
        ..answers()
    };
    let Some((mut fx, claude, id)) = account(failing) else {
        return;
    };
    // The check of an account that is being added.
    assert_eq!(claude.count("asked for models"), 1);
    let added = stored(&mut fx, &id);
    assert_eq!(added["sign_in"]["state"], "signed_in", "{added}");
    // A refresh has the limits, and the list alone is missing.
    let before = added["limits"]["read_at"].clone();
    let refreshed = refresh(&fx, &id);
    let after = stored(&mut fx, &id);
    let windows = after["limits"]["windows"].as_array();
    assert!(
        windows.is_some_and(|windows| !windows.is_empty()),
        "{after}"
    );
    assert_ne!(after["limits"]["read_at"], before, "{after}");
    assert_eq!(after["sign_in"]["state"], "signed_in", "{after}");
    assert_eq!(refreshed["catalog"]["source"], "documented", "{refreshed}");
    assert_eq!(refreshed["catalog"]["error"], "source_failed");
}

#[test]
fn a_model_call_after_the_first_answer_still_stops_the_questions() {
    let calling = Script {
        calls: true,
        ..answers()
    };
    let Some((fx, claude, id)) = account(calling) else {
        return;
    };
    assert_eq!(claude.count("asked for models"), 1);
    refresh(&fx, &id);
    assert_eq!(
        claude.count("answered"),
        1,
        "asked again after a model call"
    );
}

fn windows_registry_policy(state: &str) {
    ade_platform::with_claude_policy_probe(state, || {
        let mut fixture = Fixture::start("", true);
        let program_files = fixture.dir("ProgramFiles");
        fixture.environment.set("ProgramFiles", program_files.as_os_str());
        fixture.restart();
        // The fake auth status trusts only the default Claude home before login.
        let home = fixture.dir(".claude");
        fs::write(home.join("settings.json"), r#"{"model":"haiku"}"#).unwrap();
        let account = fixture.register("claude_code", &home);
        assert_eq!(account["sign_in"]["state"], "signed_in");
        let id = account["id"].as_str().unwrap();
        let result = options(&fixture, id);
        assert_eq!(result["catalog"]["refreshable"], false, "{result}");
        if state == "absent" {
            assert_eq!(result["default_model"], "haiku", "{result}");
            assert_eq!(result["catalog"]["source"], "documented", "{result}");
            assert_eq!(ids(&result), ["opus", "sonnet", "haiku", "fable"], "{result}");

            let folder = fixture.dir("work");
            let canonical = fixture.core.client.paths.canonicalize(&folder).unwrap();
            let file = fixture.core.client.paths.file_id(&folder).unwrap();
            let path = canonical.as_path().to_str().unwrap();
            let project = Uuid::now_v7().to_string();
            fixture.db().execute(
                "INSERT INTO projects (id, key, name, path, canonical_path, file_id, common_dir,
                  common_dir_file_id, state, added_at, updated_at)
                 VALUES (?1, 'work', 'Work', ?2, ?2, ?3, ?2, '1:2', 'ok', 1, 1)",
                params![project, path, serde_json::to_value(&file).unwrap().as_str().unwrap()],
            ).unwrap();
            fs::create_dir_all(folder.join(".claude")).unwrap();
            fs::write(folder.join(".claude/settings.local.json"), r#"{"model":"sonnet"}"#).unwrap();
            let args = json!({"client": "claude_code", "account_id": id, "project_id": project});
            let result = request(&fixture, "account.model_options", args);
            assert_eq!(result["default_model"], "sonnet", "{result}");
        } else {
            assert_eq!(result["catalog"]["set_by_organization"], true, "{result}");
            assert_eq!(result["catalog"]["status"], "unavailable", "{result}");
            assert_eq!(result["catalog"]["error"], "unsupported", "{result}");
            assert_eq!(result["default_model"], Value::Null, "{result}");
            assert!(ids(&result).is_empty(), "{result}");
        }
    });
}

#[test]
fn windows_registry_policy_set() {
    windows_registry_policy("set");
}

#[test]
fn windows_registry_policy_absent() {
    windows_registry_policy("absent");
}

#[test]
fn windows_registry_policy_unreadable() {
    windows_registry_policy("unreadable");
}
