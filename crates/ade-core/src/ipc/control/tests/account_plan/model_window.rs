//! One model of a subscription has used up its own week (ADE-881, accounts.md 4.4): the others go on
//! there, and what adehq does with that model waits for its reset.
use std::io::Write as _;

use super::*;

pub(super) const FABLE: &str = "claude-fable-5-2";
pub(super) const OPUS: &str = "claude-opus-5-5";
const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const FABLE_WEEK: &str = "seven_day_scoped.1";

/// A reading of the client's own with Fable's week beside the windows of all models. `kept`: the
/// time at which that week was read, where a status line told the rest later.
pub(super) fn fable_week(
    core: &Core,
    account: &Account,
    (used, reset): (u8, i64),
    kept: Option<i64>,
) {
    let window = |name: &str, used: u8, reset: i64, minutes: u32| {
        json!({"name": name, "used_percent": used, "resets_at": timestamp(reset),
               "window_minutes": minutes, "reached": used == 100})
    };
    let mut fable = window(FABLE_WEEK, used, reset, 10_080);
    fable["model"] = json!("Fable");
    if let Some(at) = kept {
        fable["read_at"] = json!(timestamp(at));
    }
    let at = now();
    let reading = json!({
        "source": if kept.is_some() { "claude_statusline" } else { "claude_usage_control" },
        "read_at": timestamp(at),
        "verdict": if used > 90 { "full" } else { "room" },
        "windows": [window("five_hour", 20, at + HOUR, 300),
                    window("seven_day", 30, at + 72 * HOUR, 10_080), fable],
    });
    let stored = core.db().execute(
        "UPDATE account_readings SET reading = ?2, read_at = ?3 WHERE account_id = ?1",
        params![account.id, reading.to_string(), at],
    );
    assert_eq!(stored.unwrap(), 1);
}

/// Changes one value of the stored reading.
fn change(core: &Core, account: &Account, path: &str, value: Value) {
    let changed = core.db().execute(
        "UPDATE account_readings SET reading = json_set(reading, ?2, json(?3)) WHERE account_id = ?1",
        params![account.id, path, value.to_string()],
    );
    assert_eq!(changed.unwrap(), 1);
}

/// Whether Fable's week still stands in the stored reading. Under the core's lock: a look at a
/// transcript counts its answers and judges the week in one hold.
fn week_stands(core: &Core, account: &Account) -> bool {
    let store = core.service().store_handle().unwrap();
    let _held = store.lock().unwrap();
    let query = "SELECT reading FROM account_readings WHERE account_id = ?1";
    let reading: String = core
        .db()
        .query_row(query, [&account.id], |row| row.get(0))
        .unwrap();
    let reading: Value = serde_json::from_str(&reading).unwrap();
    let mut windows = reading["windows"].as_array().unwrap().iter();
    windows.any(|window| window["model"] == "Fable")
}

/// Claude Code is never asked for its limits in this folder, on any system.
fn nobody_can_ask(account: &Account) {
    fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
}

pub(super) async fn start_on(
    owner: &mut Client,
    project: &str,
    key: &str,
    model: Option<&str>,
    account: Option<&Account>,
) -> Value {
    let mut args = json!({"project_id": project, "role": {"key": key, "title": key},
        "client": "claude_code", "cwd": {"kind": "project"}, "control": {"set": "worker"}});
    if let Some(model) = model {
        args["model"] = json!(model);
    }
    if let Some(account) = account {
        args["account_id"] = json!(account.id);
    }
    owner.mutation("agent.start", args, Uuid::now_v7()).await
}

/// Event: a person starts two agents on the account by hand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_by_hand_is_refused_for_the_used_up_model_alone() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + 48 * HOUR;
    fable_week(&core, &pair.first, (100, reset), None);
    let account = Some(&pair.first);

    let refused = start_on(&mut owner, &pair.project, "fable", Some(FABLE), account).await;
    assert_eq!(refused["error"]["code"], "account_unusable", "{refused}");
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_reached", "{refused}");
    assert_eq!(details["window"], FABLE_WEEK, "{refused}");
    assert_eq!(details["model"], "Fable", "{refused}");
    assert_eq!(details["resets_at"], json!(timestamp(reset)), "{refused}");
    assert_eq!(details["other_models"], true, "{refused}");
    assert_no_launch(&core);

    let started = start_on(&mut owner, &pair.project, "opus", Some(OPUS), account).await;
    assert_account(ok(&started), &pair.first);
    let launch = last_launch(&core);
    assert_home(&launch, &pair.first);
    assert_model(&launch, OPUS);
}

/// Event: a person starts an agent and does not say on which model. The account's own settings do,
/// and where they do not, nobody can say that it is the used-up one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_without_a_model_goes_by_the_settings_and_else_is_not_held() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
    let settings = pair.first.home.join("settings.json");
    let account = Some(&pair.first);
    for (key, given) in [
        ("nothing", None),
        ("other", Some("opus")),
        ("own-name", Some("my-own-model")),
    ] {
        if let Some(model) = given {
            fs::write(&settings, json!({ "model": model }).to_string()).unwrap();
        }
        let started = start_on(&mut owner, &pair.project, key, None, account).await;
        assert_account(ok(&started), &pair.first);
        assert_home(&last_launch(&core), &pair.first);
    }
    fs::write(&settings, r#"{"model":"fable"}"#).unwrap();
    let answer = start_on(&mut owner, &pair.project, "fable", None, account).await;
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // The settings are not read there, so nobody knows that it is the used-up one.
        assert_account(ok(&answer), &pair.first);
        assert_home(&last_launch(&core), &pair.first);
        return;
    }
    let details = &answer["error"]["details"];
    assert_eq!(details["model"], "Fable", "{answer}");
    assert_no_launch(&core);
}

/// Event: a role names no model, and adehq does not read the settings that do: on Windows, and
/// elsewhere where an organisation manages them. A person starts it although Fable's week is used
/// up. After a restart of the computer the core does not bring it back there before the reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn where_the_settings_are_not_read_only_the_core_holds_a_start_without_a_model() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    if ade_platform::host_os() != ade_platform::HostOs::Windows {
        nobody_can_ask(&pair.first);
    }
    let reset = now() + 48 * HOUR;
    fable_week(&core, &pair.first, (100, reset), None);
    let settings = pair.first.home.join("settings.json");
    fs::write(&settings, r#"{"model":"fable"}"#).unwrap();
    let account = Some(&pair.first);
    let started = start_on(&mut owner, &pair.project, "worker", None, account).await;
    let started = ok(&started).clone();
    assert_account(&started, &pair.first);
    let source = last_launch(&core);
    assert_home(&source, &pair.first);

    // Were they read, this one would bring it back at once.
    fs::write(&settings, r#"{"model":"opus"}"#).unwrap();
    let peer = verified_claude(&core, &started["terminal"], &source, false).await;
    reboot_policy(&mut owner, &started).await;
    drop(peer);
    core.restart();
    let until: Option<i64> = wait("the recovery to wait for the limit", || {
        let open = "SELECT wait_due_at FROM recovery_episodes
                    WHERE closed_at IS NULL AND state = 'waiting' AND wait_reason = 'limit'";
        core.db().query_row(open, [], |row| row.get(0)).ok()
    })
    .await;
    assert_eq!(until, Some(reset));
    assert_no_launch(&core);
}

/// Event: a lead starts workers by the plan, whose first account has no Fable left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_leaves_the_account_only_for_the_used_up_model() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    super::keep_model::policy(&core, |policy| policy["owner"]["allow_fable"] = json!(true));
    fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
    for (model, account) in [(OPUS, &pair.first), (FABLE, &pair.second)] {
        let started = start_on(&mut owner, &pair.project, model, Some(model), None).await;
        assert_account(ok(&started), account);
        let launch = last_launch(&core);
        assert_home(&launch, account);
        assert_model(&launch, model);
    }
}

/// Event: an Opus agent comes to the limit of its account, and the other one has no Fable left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_moves_to_an_account_where_only_another_model_is_used_up() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let account = Some(&pair.first);
    let started = start_on(&mut owner, &pair.project, "worker", Some(OPUS), account).await;
    let started = ok(&started).clone();
    let source = last_launch(&core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &source, false).await;
    idle(&core, &mut peer, terminal, &source).await;
    fable_week(&core, &pair.second, (100, now() + 48 * HOUR), None);
    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);
    let target = last_launch(&core);
    assert_resume(&target, &pair.second, &source);
    assert_model(&target, OPUS);
    let current = json!({"id": terminal["id"], "generation": 2});
    let _peer = verified_claude(&core, &current, &target, true).await;
    wait("the end of the move", || {
        (move_states(&core, terminal) == ["done"]).then_some(())
    })
    .await;
}

/// Event: the computer is restarted while an Opus agent works on an account without Fable. The
/// other account has no room, so only its own can bring it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_goes_on_beside_the_used_up_week_of_another_model() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let account = Some(&pair.first);
    let started = start_on(&mut owner, &pair.project, "worker", Some(OPUS), account).await;
    let started = ok(&started).clone();
    let source = last_launch(&core);
    let peer = verified_claude(&core, &started["terminal"], &source, false).await;
    reboot_policy(&mut owner, &started).await;
    pair.second.reading(&core, 100, now() + HOUR);
    fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
    drop(peer);
    core.restart();
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &source);
    let terminal = json!({"id": started["terminal"]["id"], "generation": 2});
    let _proof = verified_claude(&core, &terminal, &resumed, true).await;
    let mut owner = core.owner().await;
    wait_recovery(&mut owner, &pair.project, &started, "recovered").await;
}

/// Event: the window is closed with an Opus and a Fable agent on one account and opened again after
/// Fable's week has run out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_opened_window_brings_back_the_agents_of_the_other_models() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut peers = Vec::new();
    let mut launches = Vec::new();
    for model in [OPUS, FABLE] {
        let account = Some(&pair.first);
        let started = start_on(&mut owner, &pair.project, model, Some(model), account).await;
        let terminal = ok(&started)["terminal"].clone();
        let launch = last_launch(&core);
        let mut peer = verified_claude(&core, &terminal, &launch, false).await;
        idle(&core, &mut peer, &terminal, &launch).await;
        peers.push(peer);
        launches.push(launch);
    }
    let close = owner
        .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
        .await;
    assert_eq!(ok(&close)["failures"], json!([]), "{close}");
    drop(peers);
    fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
    core.restart();
    assert_resume(&last_launch(&core), &pair.first, &launches[0]);
    let mut owner = core.owner().await;
    let until = Instant::now() + BOUND;
    loop {
        let status = owner.req("core.status", json!({})).await;
        let summary = &ok(&status)["restore_summary"];
        let mut restored = summary.as_array().into_iter().flatten();
        if restored.any(|one| one["state"] == "waiting_limit") {
            break;
        }
        assert!(Instant::now() < until, "{summary}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_no_launch(&core);
}

/// Event: nobody can ask the account any more, and the vendor gave no reset for the used-up week.
/// It ends seven days after it was read, however new the reading beside it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_week_without_a_reset_ends_seven_days_after_it_was_read() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    nobody_can_ask(&pair.first);
    let account = Some(&pair.first);
    let without_a_reset = |read: i64| {
        fable_week(&core, &pair.first, (100, now()), Some(read));
        change(&core, &pair.first, "$.windows[2].resets_at", json!(null));
    };

    without_a_reset(now() - 6 * 24 * HOUR);
    let refused = start_on(&mut owner, &pair.project, "worker", Some(FABLE), account).await;
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_reached", "{refused}");
    assert_eq!(details["model"], "Fable", "{refused}");
    assert_no_launch(&core);

    without_a_reset(now() - 7 * 24 * HOUR - MINUTE);
    let started = start_on(&mut owner, &pair.project, "worker", Some(FABLE), account).await;
    assert_account(ok(&started), &pair.first);
    assert_home(&last_launch(&core), &pair.first);
}

/// A Fable agent on the first account, whose used-up week was read half an hour ago and only kept
/// since. Nobody can ask the account.
struct Beside {
    core: Core,
    owner: Client,
    pair: Pair,
    transcript: PathBuf,
    answers: i64,
    _peer: Client,
}

impl Beside {
    /// `overage`: what is known of extra usage on the account.
    async fn start(overage: &str) -> Self {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let account = Some(&pair.first);
        let started = start_on(&mut owner, &pair.project, "fable", Some(FABLE), account).await;
        let terminal = ok(&started)["terminal"].clone();
        let launch = last_launch(&core);
        let transcript = transcript(&launch);
        // Only what the case itself writes is an answer.
        fs::write(&transcript, "").unwrap();
        let mut beside = Self {
            _peer: verified_claude(&core, &terminal, &launch, false).await,
            core,
            owner,
            pair,
            transcript,
            answers: 0,
        };
        let known = json!({"account_id": beside.pair.first.id, "overage": overage});
        ok(&beside.owner.req("account.update", known).await);
        nobody_can_ask(&beside.pair.first);
        let read = now() - 30 * MINUTE;
        fable_week(
            &beside.core,
            &beside.pair.first,
            (100, now() + 48 * HOUR),
            Some(read),
        );
        beside
    }

    /// Claude has answered on this model, and the core has read it.
    async fn answered(&mut self, model: &str, at: Option<i64>) {
        self.answers += 1;
        let mut row = json!({"type": "assistant", "uuid": Uuid::now_v7(),
            "message": {"id": format!("answer-{}", self.answers), "model": model,
                "usage": {"input_tokens": 3, "output_tokens": 4}}});
        if let Some(at) = at {
            row["timestamp"] = json!(timestamp(at));
        }
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&self.transcript)
            .unwrap();
        writeln!(file, "{row}").unwrap();
        drop(file);
        let (core, count) = (&self.core, self.answers);
        wait("the transcript to be read", || {
            let query = "SELECT count(*) FROM usage_records";
            let read: i64 = core.db().query_row(query, [], |row| row.get(0)).unwrap();
            (read == count).then_some(())
        })
        .await;
    }

    fn stands(&self) -> bool {
        week_stands(&self.core, &self.pair.first)
    }
}

/// Event: the vendor has reset the week ahead of time, and an agent that runs goes on with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_on_the_model_ends_its_kept_week() {
    let mut beside = Beside::start("none").await;
    // Claude went on with another model, or a helper of the session runs on one.
    beside.answered(OPUS, Some(now())).await;
    assert!(beside.stands());
    // An old transcript that is read only now, and a record that does not say when it was made.
    beside.answered(FABLE, Some(now() - HOUR)).await;
    assert!(beside.stands());
    beside.answered(FABLE, None).await;
    assert!(beside.stands());

    beside.answered(FABLE, Some(now() - 1)).await;
    assert!(!beside.stands());
    let Beside {
        core, owner, pair, ..
    } = &mut beside;
    let account = Some(&pair.first);
    let started = start_on(owner, &pair.project, "another", Some(FABLE), account).await;
    assert_account(ok(&started), &pair.first);
    assert_home(&last_launch(core), &pair.first);
}

/// Event: the week is used up and Claude answers all the same, because it bills the turn. Nor does
/// an answer count where nobody knows whether it was billed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_that_can_be_billed_ends_no_week() {
    for overage in ["possible", "unknown"] {
        let mut beside = Beside::start(overage).await;
        beside.answered(FABLE, Some(now() - 1)).await;
        assert!(beside.stands(), "{overage}");
    }
}

/// Event: Fable's week and the five hours are both used up. The week lifts last and gives the
/// refusal its name, but no other model can start either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_other_model_is_promised_while_the_five_hours_are_used_up() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
    change(&core, &pair.first, "$.windows[0].used_percent", json!(100));
    change(&core, &pair.first, "$.windows[0].reached", json!(true));
    let account = Some(&pair.first);
    let refused = start_on(&mut owner, &pair.project, "fable", Some(FABLE), account).await;
    let details = &refused["error"]["details"];
    assert_eq!(details["model"], "Fable", "{refused}");
    assert!(details.get("other_models").is_none(), "{refused}");
    let refused = start_on(&mut owner, &pair.project, "opus", Some(OPUS), account).await;
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_reached", "{refused}");
    assert_no_launch(&core);
}

/// Event: other projects have used up the five hours of the account. This one has no plan, so no
/// gate of its own looks at the vendor's limit, and still no model can start there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_used_up_window_of_all_models_holds_the_others_without_a_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let service = core.service();
    let others = || {
        let handle = service.store_handle().unwrap();
        let store = handle.lock().unwrap();
        let row = store.account(&pair.first.id).unwrap().unwrap();
        let limits = &service.accounts.limits;
        crate::accounts::gate::other_models(limits, &store, &row, "Fable", None, now()).unwrap()
    };
    fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
    assert!(others());
    change(&core, &pair.first, "$.windows[0].used_percent", json!(100));
    assert!(!others());
    // Its reset has passed, and nobody has read the account since: the window is empty.
    let passed = json!(timestamp(now() - MINUTE));
    change(&core, &pair.first, "$.windows[0].resets_at", passed);
    assert!(others());
}

/// Event: Fable's week is not used up, but it has reached the ceiling that a person set, or the
/// share of the project.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ceiling_and_a_share_say_when_only_one_model_has_reached_them() {
    for reason in ["ceiling_reached", "share_reached"] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        if reason == "ceiling_reached" {
            let ceiling = json!({"account_id": pair.first.id, "limit_ceiling_percent": 80});
            ok(&owner.req("account.update", ceiling).await);
        } else {
            let handle = core.service().store_handle().unwrap();
            let mut db = handle.lock().unwrap();
            let stored = db.project_account_plan(&pair.project).unwrap();
            let mut plan = stored.plan;
            for entry in &mut plan.allowed {
                entry.limit_share_percent = Some(50);
            }
            db.replace_account_plan(&pair.project, stored.revision, plan)
                .unwrap();
        }
        fable_week(&core, &pair.first, (85, now() + 48 * HOUR), None);
        let account = Some(&pair.first);
        let refused = start_on(&mut owner, &pair.project, "fable", Some(FABLE), account).await;
        let details = &refused["error"]["details"];
        assert_eq!(details["reason"], reason, "{refused}");
        assert_eq!(details["model"], "Fable", "{refused}");
        assert_eq!(details["other_models"], true, "{refused}");

        // The week of all models has reached the same bound.
        change(&core, &pair.first, "$.windows[1].used_percent", json!(82));
        let refused = start_on(&mut owner, &pair.project, "fable", Some(FABLE), account).await;
        let details = &refused["error"]["details"];
        assert_eq!(details["reason"], reason, "{refused}");
        assert!(details.get("other_models").is_none(), "{refused}");
        assert_no_launch(&core);
    }
}

/// Event: the person chose the account for the role, and the window shows before the press why it
/// cannot start there on this model.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_preview_of_a_press_names_the_model_too() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let account = Some(&pair.first);
    let started = start_on(&mut owner, &pair.project, "worker", Some(OPUS), account).await;
    let started = ok(&started).clone();
    let _ = last_launch(&core);
    let stopped = owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await;
    ok(&stopped);
    choice::choose(&core, &started["role"]["id"], &pair.first);
    fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
    let mut picker = directory_test_picker(&core).await;
    let asked = |model: &str| {
        json!({"project_id": pair.project, "role_id": started["role"]["id"], "session": "new",
               "model": model})
    };
    let shown = picker.req("account.plan.preview", asked(FABLE)).await;
    let choice = &ok(&shown)["choice"];
    assert_eq!(choice["reason"], "vendor_limit_reached", "{shown}");
    assert_eq!(choice["model"], "Fable", "{shown}");
    assert_eq!(choice["other_models"], true, "{shown}");
    let shown = picker.req("account.plan.preview", asked(OPUS)).await;
    let choice = &ok(&shown)["choice"];
    assert!(choice["reason"].is_null(), "{shown}");
    assert!(choice.get("model").is_none(), "{shown}");
}
