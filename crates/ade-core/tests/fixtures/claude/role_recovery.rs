//! Unattended role recovery (recovery.md, ADE-274) through the real supervisor
//! and dispatcher with the fake platform: the default-off policy beside an
//! unchanged manual relaunch and after a migration, recovery after a reboot,
//! an orderly restart and a limit, the attempt budget with its one PM notice
//! and one owner notification, the single recovery authority, a stop that
//! comes before the writer looks, possible survivors and a core crash during
//! an admitted attempt.

use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use ade_platform::{Stage, TraceEvent, TraceSink, fake::ProcCtx};

use super::*;

/// Recovery steps on a one-second tick, and a give-up takes six of them.
const RECOVERY_BOUND: Duration = Duration::from_secs(30);

/// The recovery stages the core traced, in order.
#[derive(Default)]
struct Traces(Mutex<Vec<&'static str>>);

impl TraceSink for Traces {
    fn event(&self, event: &TraceEvent) {
        let Stage::Core(stage) = &event.stage else {
            return;
        };
        let stage: &'static str = stage;
        if stage.starts_with("recovery.") || stage == "notifications.recovery_failed" {
            self.0.lock().unwrap().push(stage);
        }
    }
}

impl Traces {
    fn count(&self, stage: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|seen| **seen == stage)
            .count()
    }
}

/// A fixture whose recovery confirms, watches and retries in test time.
fn recovering(containment: FakeContainment) -> (Fixture, Arc<Traces>) {
    recovering_with(containment, "")
}

/// `recovering` with more lines of the core's configuration.
fn recovering_with(containment: FakeContainment, extra: &str) -> (Fixture, Arc<Traces>) {
    let extra = extra.to_owned();
    let traces = Arc::new(Traces::default());
    let sink = traces.clone();
    let fixture = Fixture::with_config(containment, None, move |config| {
        config.trace_sinks.push(sink);
        // The fake platform keeps the core's configuration under ade/config.
        let dir = config.root.join("ade/config");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("config.toml"),
            format!(
                "recovery_confirm_ms = 5000\nrecovery_watch_ms = 300\nrecovery_retry_ms = 10\n{extra}"
            ),
        )
        .unwrap();
    });
    (fixture, traces)
}

fn poll<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let bound = Instant::now() + RECOVERY_BOUND;
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < bound, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl Fixture {
    /// The fixture's account as a subscription the owner confirmed has no
    /// overage, the only kind an unattended launch may use.
    fn plan_account(&mut self) -> Value {
        let account = self.account();
        ok(self.read(
            "account.update",
            json!({"account_id":account,"overage":"none"}),
        ));
        account
    }

    fn recovery_policy(&mut self, role: &Value, args: Value) -> Value {
        let mut args = args;
        args["role_id"] = role.clone();
        self.read("role.recovery.set", args)
    }

    fn role_view(&mut self, role: &Value) -> Value {
        let project = self.project.clone();
        ok(self.read("role.list", json!({"project_id":project})))["roles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|candidate| candidate["id"] == *role)
            .unwrap()
            .clone()
    }

    fn recovery_history(&mut self, role: &Value) -> Vec<Value> {
        ok(self.read("role.recovery.history", json!({"role_id":role})))["entries"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn history_kinds(&mut self, role: &Value) -> Vec<String> {
        self.recovery_history(role)
            .iter()
            .map(|entry| entry["kind"].as_str().unwrap().to_owned())
            .collect()
    }

    /// A current reading with room, as the account's reader would store it.
    fn room(&self, account: &Value) {
        self.plant_reading(account, "room", 10, 5 * 60 * 60);
    }

    fn plant_reading(&self, account: &Value, verdict: &str, used: u32, resets_in: i64) {
        let read_at = chrono::Utc::now();
        let resets_at = read_at + chrono::TimeDelta::seconds(resets_in);
        let reading = json!({
            "source":"claude_statusline","read_at":read_at.to_rfc3339(),"verdict":verdict,
            "windows":[{"name":"five_hour","used_percent":used,"resets_at":resets_at.to_rfc3339(),
                        "window_minutes":null,"reached":verdict == "full"}],
        });
        self.db()
            .execute(
                "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (account_id) DO UPDATE SET reading=excluded.reading, read_at=excluded.read_at",
                params![account.as_str().unwrap(), reading.to_string(), read_at.timestamp_millis()],
            )
            .unwrap();
    }

    /// Room as the account itself told it, asked for after everything before this.
    fn answered_room(&self, account: &Value) {
        self.room(account);
        self.db()
            .execute(
                "UPDATE account_readings SET reading = json_set(reading,
                   '$.source', 'claude_usage_control', '$.asked_at', read_at)
                 WHERE account_id = ?1",
                [account.as_str().unwrap()],
            )
            .unwrap();
    }

    /// A Claude Code hook from the role's tab.
    fn hook(&mut self, result: &Value, event: &str, payload: Value) {
        let terminal = &result["terminal"];
        self.core.write(
            &mut *self.connection,
            &json!({"t":"ntf","op":"adapter.report","args":{
                "terminal_id":terminal["id"],"generation":terminal["generation"],
                "source":"claude_hook","event":event,"payload_bytes":payload.to_string().len(),
                "payload":payload,"truncated":false,
            }}),
        );
    }

    fn count(&self, query: &str) -> i64 {
        self.db().query_row(query, [], |row| row.get(0)).unwrap()
    }

    /// The role tab once it reached `generation`.
    fn tab_at(&mut self, generation: u64) -> Value {
        poll(&format!("generation {generation}"), || {
            self.listed()
                .into_iter()
                .find(|tab| tab.get("agent").is_some() && tab["generation"] == generation)
        })
    }

    /// Stop the core in order and start the next one on the same boot.
    fn restart(&mut self) {
        self.core.stop(&mut *self.connection);
        let platform = self.machine.another_instance();
        (self.core, self.connection) = connect(platform, &self.machine, &self.bin);
    }

    /// The fixture's `claude`, whose processes end with `code` once `crash`
    /// is set, and whose resumes end at once with code 1 while `bad_resume`
    /// is set.
    fn crashing_claude(&self, crash: Arc<AtomicBool>, bad_resume: Arc<AtomicBool>) {
        self.recorded_claude(crash, bad_resume);
    }

    /// `crashing_claude`, and the arguments of every session it starts.
    fn recorded_claude(&self, crash: Arc<AtomicBool>, bad_resume: Arc<AtomicBool>) -> Launches {
        self.answering_claude(crash, bad_resume, crate::claude_answers::answer)
    }

    /// `recorded_claude` whose client says `answer` of its limits.
    fn answering_claude(
        &self,
        crash: Arc<AtomicBool>,
        bad_resume: Arc<AtomicBool>,
        answer: impl Fn(&ProcCtx) + Send + Sync + 'static,
    ) -> Launches {
        let launches = Launches::default();
        let seen = launches.clone();
        let status_home = self.account_home.clone();
        self.machine.register_program(
            self.bin.join("claude"),
            Arc::new(move |process, args| {
                if args == ["--version"] {
                    process.write_out(b"2.1.341 (Claude Code)\n").unwrap();
                    return;
                }
                if args == ["auth", "status"] {
                    let status = json!({"configDirectory":status_home,"authMethod":"claude.ai"});
                    process.write_out(status.to_string().as_bytes()).unwrap();
                    return;
                }
                if crate::claude_answers::asked(&args) {
                    answer(&process);
                    return;
                }
                seen.0.lock().unwrap().push(args.clone());
                process.write_out(b"ADE role fixture\n").unwrap();
                if bad_resume.load(Ordering::Acquire) && args.iter().any(|arg| arg == "--resume") {
                    process.exit(1);
                    return;
                }
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(60) {
                    if crash.swap(false, Ordering::AcqRel) {
                        process.exit(1);
                        return;
                    }
                    if !matches!(process.sleep(Duration::from_millis(20)), Ok(None)) {
                        return;
                    }
                }
            }),
        );
        launches
    }
}

/// The arguments of the sessions the fixture's `claude` started, oldest first.
#[derive(Clone, Default)]
struct Launches(Arc<Mutex<Vec<Vec<String>>>>);

impl Launches {
    /// The first message of each launch that resumed `session`.
    fn resumed(&self, session: &str) -> Vec<Option<String>> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|args| {
                args.windows(2)
                    .any(|pair| pair[0] == "--resume" && pair[1] == session)
            })
            .map(|args| {
                let at = args.iter().position(|arg| arg == "--")?;
                Some(args[at + 1].clone())
            })
            .collect()
    }
}

fn reasons(history: &[Value], kind: &str) -> Vec<Value> {
    history
        .iter()
        .filter(|entry| entry["kind"] == kind)
        .map(|entry| entry["reason"].clone())
        .collect()
}

#[test]
fn recovery_is_off_by_default_and_manual_relaunch_is_unchanged() {
    let (mut fixture, traces) = recovering(FakeContainment::Session);
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    assert!(fixture.role_view(&role).get("recovery").is_none());
    assert_eq!(fixture.count("SELECT COUNT(*) FROM role_recovery"), 0);
    assert!(fixture.recovery_history(&role).is_empty());

    fixture.room(&account);
    fixture.recover(&first, true, || {});
    // Start-up reconciles before Ready: a role without a policy has no episode.
    assert_eq!(fixture.count("SELECT COUNT(*) FROM recovery_episodes"), 0);
    let tab = fixture.listed().remove(0);
    assert_eq!(tab["state"], "lost");
    assert_eq!(tab["generation"], 1);
    assert_eq!(traces.count("recovery.opened"), 0);

    let resumed = ok(fixture.relaunch(&first, "resume", json!({})));
    fixture.assert_identity(&first, &resumed);
    assert_eq!(
        resumed["terminal"]["agent"]["session"]["id"],
        first["terminal"]["agent"]["session"]["id"]
    );
    fixture.verify(&resumed, "resume");
    assert!(fixture.role_view(&role).get("recovery").is_none());
}

#[test]
fn a_reboot_resumes_the_same_session_in_the_same_tab() {
    let (mut fixture, traces) = recovering(FakeContainment::Session);
    let account = fixture.plan_account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    let saved = ok(fixture.recovery_policy(
        &role,
        json!({"on_reboot":true,"on_reset":false,"on_crash":false,"authority":"ade","expect_revision":0}),
    ));
    let recovery = &saved["role"]["recovery"];
    assert_eq!(recovery["authority"], "ade");
    assert_eq!(recovery["revision"], 1);
    assert_eq!(recovery["state"], "idle");

    fixture.room(&account);
    fixture.recover(&first, true, || {});
    let tab = fixture.tab_at(2);
    fixture.assert_identity(&first, &json!({"terminal":tab}));
    assert_eq!(
        tab["agent"]["session"]["id"],
        first["terminal"]["agent"]["session"]["id"]
    );
    assert_eq!(fixture.role_view(&role)["recovery"]["cause"], "reboot");
    fixture.verify(&json!({"terminal":tab}), "resume");
    let view = poll("recovered", || {
        let view = fixture.role_view(&role);
        (view["recovery"]["last"]["outcome"] == "recovered").then_some(view)
    });
    assert_eq!(view["recovery"]["state"], "idle");
    assert_eq!(view["recovery"]["last"]["cause"], "reboot");
    assert_eq!(
        fixture.history_kinds(&role),
        [
            "authority",
            "policy",
            "opened",
            "attempt",
            "continuation",
            "proof",
            "recovered",
            "pm_notice"
        ]
    );
    let history = fixture.recovery_history(&role);
    // A project without a PM still recovers; the history names the missing recipient.
    assert_eq!(reasons(&history, "pm_notice"), [json!("no_recipient")]);
    assert_eq!(reasons(&history, "continuation"), [json!("sent")]);
    let attempt = history
        .iter()
        .find(|entry| entry["kind"] == "attempt")
        .unwrap();
    assert_eq!(attempt["from_generation"], 1);
    assert_eq!(attempt["to_generation"], 2);
    assert_eq!(attempt["account_id"], account);
    assert!(
        !history.iter().any(|entry| entry.to_string().contains(
            first["terminal"]["agent"]["session"]["id"]
                .as_str()
                .unwrap()
        )),
        "the history carries no vendor session id"
    );
    assert_eq!(traces.count("notifications.recovery_failed"), 0);
}

#[test]
fn an_orderly_restart_on_the_same_boot_recovers_from_the_drain_intent() {
    let (mut fixture, _) = recovering(FakeContainment::Cgroup);
    let account = fixture.plan_account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    ok(fixture.recovery_policy(
        &role,
        json!({"on_reboot":true,"on_reset":false,"on_crash":false,"authority":"ade","expect_revision":0}),
    ));
    fixture.room(&account);
    fixture.restart();
    // The next start consumed the intent once.
    assert_eq!(fixture.count("SELECT COUNT(*) FROM recovery_drains"), 0);
    let tab = fixture.tab_at(2);
    fixture.assert_identity(&first, &json!({"terminal":tab}));
    fixture.verify(&json!({"terminal":tab}), "resume");
    poll("recovered", || {
        (fixture.role_view(&role)["recovery"]["last"]["outcome"] == "recovered").then_some(())
    });

    // The owner's explicit stop is not a qualifying end and cancels nothing to come.
    let stopped = ok(fixture.write("agent.stop", json!({"role_id":role,"expect_generation":2})));
    assert_eq!(stopped["terminal"]["state"], "exited");
    fixture.restart();
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM recovery_episodes WHERE closed_at IS NULL"),
        0
    );
    assert_eq!(fixture.listed()[0]["generation"], 2);
}

#[test]
fn an_upgrade_at_the_limit_waits_for_room_and_reset_recovery_owns_it() {
    let (mut fixture, _) = recovering(FakeContainment::Cgroup);
    let account = fixture.plan_account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    ok(fixture.recovery_policy(
        &role,
        json!({"on_reboot":false,"on_reset":true,"on_crash":false,"authority":"ade","expect_revision":0}),
    ));
    let session = first["terminal"]["agent"]["session"]["id"].clone();
    fixture.hook(
        &first,
        "StopFailure",
        json!({"hook_event_name":"StopFailure","error":"rate_limit","session_id":session}),
    );
    poll("at_limit", || {
        (fixture.listed()[0]["agent"]["state"] == "at_limit").then_some(())
    });
    // The window is full and resets in a few seconds. An orderly restart (an
    // upgrade) drains the role while it sits at its limit: the limit decides,
    // so reset recovery owns the end although reboot recovery is off.
    fixture.plant_reading(&account, "full", 100, 6);
    fixture.restart();
    let waiting = poll("a wait for the reset", || {
        let view = fixture.role_view(&role);
        (view["recovery"]["state"] == "waiting" && view["recovery"]["waiting"] == "limit")
            .then_some(view)
    });
    assert_eq!(waiting["recovery"]["cause"], "reset");
    assert!(
        waiting["recovery"]["next_check_at"].is_string(),
        "{waiting}"
    );
    assert_eq!(fixture.listed()[0]["generation"], 1, "launched before room");

    // The reader's next reading shows room: the scheduled check launches.
    fixture.room(&account);
    let tab = fixture.tab_at(2);
    fixture.verify(&json!({"terminal":tab}), "resume");
    let view = poll("recovered", || {
        let view = fixture.role_view(&role);
        (view["recovery"]["last"]["outcome"] == "recovered").then_some(view)
    });
    assert_eq!(view["recovery"]["last"]["cause"], "reset");
    let history = fixture.recovery_history(&role);
    assert_eq!(reasons(&history, "waiting"), [json!("limit")]);
}

#[test]
fn a_crash_gives_up_after_three_attempts_with_one_pm_notice_and_one_owner_notice() {
    let (mut fixture, traces) = recovering(FakeContainment::Cgroup);
    let crash = Arc::new(AtomicBool::new(false));
    let bad_resume = Arc::new(AtomicBool::new(true));
    fixture.crashing_claude(crash.clone(), bad_resume.clone());
    let account = fixture.plan_account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    // The PM of a single-agent project is the role itself: it reads the notice on resume.
    ok(fixture.recovery_policy(
        &role,
        json!({"on_reboot":false,"on_reset":false,"on_crash":true,"pm_role_id":role,
               "authority":"ade","expect_revision":0}),
    ));
    fixture.room(&account);
    crash.store(true, Ordering::Release);

    let view = poll("the give-up", || {
        let view = fixture.role_view(&role);
        (view["recovery"]["last"]["outcome"] == "failed").then_some(view)
    });
    assert_eq!(view["recovery"]["last"]["cause"], "crash");
    assert_eq!(view["recovery"]["last"]["reason"], "attempts");
    assert_eq!(view["recovery"]["attempts"], 0);
    // Three admitted launches after the crashed generation 1.
    assert_eq!(fixture.listed()[0]["generation"], 4);
    let history = fixture.recovery_history(&role);
    assert_eq!(reasons(&history, "attempt").len(), 3);
    assert_eq!(reasons(&history, "failed"), [json!("attempts")]);
    assert_eq!(reasons(&history, "owner_notice"), [json!("attempts")]);
    let notice = history
        .iter()
        .find(|entry| entry["kind"] == "pm_notice")
        .unwrap();
    assert!(notice["reason"].is_null(), "{notice}");

    let db = fixture.db();
    let (to, task, body, text): (String, Option<String>, String, String) = db
        .query_row(
            "SELECT to_role_id, task_id, notice, text FROM messages WHERE kind = 'notice'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(to, role.as_str().unwrap());
    assert!(task.is_none());
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["event"], "recovery_failed");
    assert!(body["n"].is_null() && body["assignment_id"].is_null() && body["receipt_id"].is_null());
    assert!(text.contains("crash"), "{text}");
    let mail: String = db
        .query_row("SELECT id FROM messages WHERE kind = 'notice'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(notice["op_id"], mail);
    poll("the owner notification", || {
        (traces.count("notifications.recovery_failed") == 1).then_some(())
    });
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM recovery_episodes WHERE notified_at IS NOT NULL"),
        1
    );

    // The budget and the notices survive a restart: no second episode for the
    // attempts' own ends, no second notice.
    fixture.restart();
    assert_eq!(fixture.count("SELECT COUNT(*) FROM recovery_episodes"), 1);
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM messages WHERE kind = 'notice'"),
        1
    );
    assert_eq!(traces.count("notifications.recovery_failed"), 1);
    assert_eq!(traces.count("recovery.opened"), 1);

    // The owner can still resume the role by hand.
    bad_resume.store(false, Ordering::Release);
    let tab = fixture.listed().remove(0);
    let last = json!({"role":{"id":role},"terminal":tab});
    let resumed = ok(fixture.relaunch(&last, "resume", json!({})));
    assert_eq!(resumed["terminal"]["generation"], 5);
}

#[test]
fn one_recovery_authority_fences_the_session() {
    let (mut fixture, _) = recovering(FakeContainment::Cgroup);
    let account = fixture.plan_account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    let stopped = ok(fixture.write("agent.stop", target(&first)));

    // The owner gives the stopped session to a launcher outside ADE.
    let saved = ok(fixture.recovery_policy(
        &role,
        json!({"on_reboot":true,"on_reset":true,"on_crash":true,"authority":"outside","expect_revision":0}),
    ));
    assert_eq!(saved["role"]["recovery"]["authority"], "outside");
    assert_eq!(saved["role"]["recovery"]["revision"], 1);
    assert_eq!(
        failed(
            fixture.relaunch(&stopped, "resume", json!({})),
            "not_resumable",
            false
        ),
        json!({"reason":"outside_authority"})
    );
    // A stale writer's save is refused.
    let stale = fixture.recovery_policy(
        &role,
        json!({"on_reboot":true,"on_reset":true,"on_crash":true,"authority":"ade","expect_revision":0}),
    );
    assert_eq!(failed(stale, "conflict", false)["reason"], "stale_revision");
    // Only an integrated duty names an authority revision.
    let duty_only = fixture.relaunch(&stopped, "resume", json!({"recovery_revision":1}));
    assert_eq!(
        failed(duty_only, "permission_denied", false)["reason"],
        "recovery_duty_only"
    );
    // An orderly restart opens no episode while the outside launcher owns the role.
    fixture.room(&account);
    fixture.restart();
    assert_eq!(fixture.count("SELECT COUNT(*) FROM recovery_episodes"), 0);

    // Taking it back needs the owner's word that the outside launcher is off
    // and drained.
    let undrained = fixture.recovery_policy(
        &role,
        json!({"on_reboot":true,"on_reset":true,"on_crash":true,"authority":"ade","expect_revision":1}),
    );
    assert_eq!(
        failed(undrained, "conflict", false)["reason"],
        "outside_not_drained"
    );
    // ADE's adapter must see the session now, not only once: a transcript
    // that is gone keeps the authority outside, whatever the owner attests.
    let transcript = fixture.transcript(&first);
    let moved = transcript.with_extension("moved");
    fs::rename(&transcript, &moved).unwrap();
    let unseen = fixture.recovery_policy(
        &role,
        json!({"on_reboot":true,"on_reset":true,"on_crash":true,"authority":"ade","expect_revision":1,
               "outside_drained":true}),
    );
    assert_eq!(
        failed(unseen, "not_resumable", false),
        json!({"reason":"session_not_visible"})
    );
    assert_eq!(fixture.role_view(&role)["recovery"]["authority"], "outside");
    fs::rename(&moved, &transcript).unwrap();
    // Taken back, ADE's own resume works again under the new revision.
    let back = ok(fixture.recovery_policy(
        &role,
        json!({"on_reboot":true,"on_reset":true,"on_crash":true,"authority":"ade","expect_revision":1,
               "outside_drained":true}),
    ));
    assert_eq!(back["role"]["recovery"]["revision"], 2);
    let resumed = ok(fixture.relaunch(&stopped, "resume", json!({})));
    fixture.assert_identity(&first, &resumed);
    let history = fixture.recovery_history(&role);
    assert_eq!(
        reasons(&history, "authority"),
        [
            json!("none_to_outside"),
            json!("outside_drained"),
            json!("outside_to_ade")
        ]
    );
}

#[test]
fn an_older_store_migrates_with_every_role_off() {
    let (mut fixture, traces) = recovering(FakeContainment::Cgroup);
    let account = fixture.plan_account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    fixture.room(&account);
    // The store as the release before recovery left it: schema 19, no recovery tables.
    fixture.core.stop(&mut *fixture.connection);
    assert_eq!(fixture.count("SELECT COUNT(*) FROM task_dispatch_queue"), 0);
    assert_eq!(fixture.count("SELECT COUNT(*) FROM task_return_stops"), 0);
    fixture
        .db()
        .execute_batch(
            "DROP TABLE spending_charges;
             DROP TABLE spending_holds;
             DROP TABLE account_spending;
             ALTER TABLE accounts DROP COLUMN key_binding;
             ALTER TABLE task_assignments DROP COLUMN review_slot;
             DROP TRIGGER codex_task_starts_remove_project;
             DROP TRIGGER codex_task_starts_remove_role;
             DROP TABLE codex_task_starts;
             DROP TABLE project_memory_sources;
             DROP TABLE gate_continuations;
             DROP TABLE project_threshold_stops;
             DROP TABLE project_limit_policy;
             DROP TABLE default_limit_policy;
             DROP TABLE codex_reset_attempts;
             DROP TRIGGER role_start_refusals_project_removed;
             DROP TRIGGER role_start_refusals_role_removed;
             DROP TRIGGER role_start_refusals_account_removed;
             DROP TRIGGER role_start_refusals_generation_started;
             DROP TABLE role_start_refusals;
             DROP TRIGGER clear_person_stop_on_role_removal;
             DROP TABLE role_person_stops;
             DROP TABLE task_dispatch_queue;
             DROP TABLE task_return_stops;
             DROP TRIGGER revoke_claude_copy_on_account_change;
             DROP TRIGGER revoke_claude_copy_on_project_removal;
             DROP TABLE project_claude_copy_accounts;
             ALTER TABLE project_account_settings DROP COLUMN all_accounts;
             ALTER TABLE roles DROP COLUMN legacy_title;
             ALTER TABLE roles DROP COLUMN local;
             ALTER TABLE usage_buckets DROP COLUMN local_engine;
             DROP TABLE branch_strictness;
             ALTER TABLE task_assignments DROP COLUMN strictness;
             ALTER TABLE tasks DROP COLUMN target;
             ALTER TABLE tasks DROP COLUMN strictness;
             ALTER TABLE projects DROP COLUMN strictness;
             ALTER TABLE tasks DROP COLUMN not_done;
             ALTER TABLE worktrees DROP COLUMN pinned_at;
             ALTER TABLE worktrees DROP COLUMN finished;
             ALTER TABLE projects DROP COLUMN cleanup_pass;
             ALTER TABLE role_accounts DROP COLUMN chosen_by;
             ALTER TABLE projects DROP COLUMN terminal_history_lines;
             DROP VIEW messages_with_verdict;
             DROP TABLE owner_proposal_verdict_mail; DROP TABLE owner_pages_imports;
             DROP TABLE owner_decisions; DROP TABLE owner_proposal_media;
             DROP TABLE owner_proposal_verdicts; DROP TABLE owner_proposal_rounds;
             DROP TABLE owner_proposals;
             DROP TABLE pick_history; DROP TABLE pick_exceptions;
             DROP TABLE pick_hold_revision; DROP TABLE pick_holds;
             DROP TABLE account_plan_default;
             DROP TABLE project_account_overflow;
             ALTER TABLE project_account_settings DROP COLUMN legacy_policy;
             ALTER TABLE project_account_settings DROP COLUMN revision;
             ALTER TABLE project_account_settings DROP COLUMN plan_mode;
             ALTER TABLE project_accounts DROP COLUMN five_hour_share_percent;
             ALTER TABLE project_accounts DROP COLUMN limit_share_percent;
             DROP TABLE project_compaction_settings;
             DROP TABLE role_profiles;
             ALTER TABLE roles DROP COLUMN introduction;
             ALTER TABLE roles DROP COLUMN sandbox_by;
             ALTER TABLE roles DROP COLUMN sandbox;
             ALTER TABLE roles DROP COLUMN corrections_path;
             ALTER TABLE roles DROP COLUMN restart_path;
             ALTER TABLE roles DROP COLUMN idle_compaction;
             DROP TABLE project_run_mail; DROP TABLE project_runs; DROP TABLE project_run_bindings;
             DROP TABLE account_import_receipts; DROP TABLE account_import_roles;
             DROP TABLE recovery_history; DROP TABLE recovery_episodes; DROP TABLE recovery_marks;
             DROP TABLE recovery_drains; DROP TABLE role_recovery;
             DROP INDEX accounts_live_home;
             ALTER TABLE accounts DROP COLUMN profile_retired;
             ALTER TABLE accounts DROP COLUMN codex_top_up;
             ALTER TABLE accounts DROP COLUMN extra_charge_contradicted;
             ALTER TABLE accounts DROP COLUMN extra_charge_evidence;
             CREATE UNIQUE INDEX accounts_live_home ON accounts(client, home_canonical) WHERE removed_at IS NULL;
             ALTER TABLE generations DROP COLUMN session_end_proof;
             PRAGMA user_version = 19;",
        )
        .unwrap();
    fixture
        .db()
        .execute_batch(include_str!("../../../src/store/schema-v19.sql"))
        .unwrap();
    let platform = fixture.machine.another_instance();
    (fixture.core, fixture.connection) = connect(platform, &fixture.machine, &fixture.bin);
    assert_eq!(fixture.count("PRAGMA user_version"), 54);
    assert_eq!(fixture.count("SELECT COUNT(*) FROM role_recovery"), 0);
    assert!(fixture.role_view(&role).get("recovery").is_none());

    // Every switch reads as off: an orderly restart opens nothing.
    fixture.restart();
    assert_eq!(fixture.count("SELECT COUNT(*) FROM recovery_episodes"), 0);
    assert_eq!(traces.count("recovery.opened"), 0);
    let tab = fixture.listed().remove(0);
    assert_eq!(tab["generation"], 1);
    // The owner's resume is unchanged.
    let resumed = ok(fixture.relaunch(
        &json!({"role":{"id":role},"terminal":tab}),
        "resume",
        json!({}),
    ));
    fixture.assert_identity(&first, &resumed);
    fixture.verify(&resumed, "resume");
    assert!(fixture.recovery_history(&role).is_empty());
}

#[test]
fn a_stop_before_the_writer_looks_suppresses_the_crash() {
    // The writer's tick never comes in this test: only the next start scans.
    let (mut fixture, traces) =
        recovering_with(FakeContainment::Cgroup, "recovery_tick_ms = 86400000\n");
    let crash = Arc::new(AtomicBool::new(false));
    fixture.crashing_claude(crash.clone(), Arc::new(AtomicBool::new(false)));
    let account = fixture.plan_account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    ok(fixture.recovery_policy(
        &role,
        json!({"on_reboot":true,"on_reset":true,"on_crash":true,"authority":"ade","expect_revision":0}),
    ));
    fixture.room(&account);
    crash.store(true, Ordering::Release);
    poll("the crash", || {
        (fixture.count("SELECT COUNT(*) FROM generations WHERE ended_at IS NOT NULL") == 1)
            .then_some(())
    });
    assert_eq!(fixture.count("SELECT COUNT(*) FROM recovery_episodes"), 0);

    // The owner's stop finds the process gone and still holds.
    ok(fixture.write("agent.stop", target(&first)));
    assert_eq!(
        fixture.count(
            "SELECT COUNT(*) FROM recovery_marks WHERE generation = 1 AND stop_reason = 'stopped'"
        ),
        1
    );
    fixture.restart();
    assert_eq!(fixture.count("SELECT COUNT(*) FROM recovery_episodes"), 0);
    assert_eq!(traces.count("recovery.opened"), 0);
    assert_eq!(fixture.listed()[0]["generation"], 1);
}

#[test]
fn possible_survivors_stop_recovery_and_the_outside_launcher() {
    let (mut fixture, _) = recovering(FakeContainment::Session);
    let account = fixture.plan_account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    ok(fixture.recovery_policy(
        &role,
        json!({"on_reboot":false,"on_reset":false,"on_crash":true,"authority":"ade","expect_revision":0}),
    ));
    fixture.room(&account);
    // An abrupt core exit on the same boot leaves no drain intent, and a
    // session per tab cannot prove the old tree gone.
    let db = fixture.db();
    fixture.recover(&first, false, || {
        db.execute("DELETE FROM recovery_drains", []).unwrap();
    });
    let view = poll("the give-up", || {
        let view = fixture.role_view(&role);
        (view["recovery"]["last"]["outcome"] == "failed").then_some(view)
    });
    assert_eq!(view["recovery"]["last"]["cause"], "crash");
    assert_eq!(view["recovery"]["last"]["reason"], "possible_survivors");
    assert_eq!(fixture.listed()[0]["generation"], 1);
    let history = fixture.recovery_history(&role);
    assert!(reasons(&history, "attempt").is_empty());

    // An outside launcher cannot take a session an ADE generation may still hold.
    let rollback = fixture.recovery_policy(
        &role,
        json!({"on_reboot":false,"on_reset":false,"on_crash":true,"authority":"outside","expect_revision":1}),
    );
    assert_eq!(
        failed(rollback, "conflict", false)["reason"],
        "session_held"
    );
    assert_eq!(fixture.role_view(&role)["recovery"]["authority"], "ade");
}

#[test]
fn a_core_crash_during_an_admitted_attempt_counts_it_and_tries_again() {
    let (mut fixture, _) = recovering(FakeContainment::Cgroup);
    let account = fixture.plan_account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    ok(fixture.recovery_policy(
        &role,
        json!({"on_reboot":true,"on_reset":false,"on_crash":false,"authority":"ade","expect_revision":0}),
    ));
    fixture.room(&account);
    fixture.recover(&first, true, || {});
    // The attempt is admitted and spawned; the core dies before its proof.
    let attempted = fixture.tab_at(2);
    let db = fixture.db();
    fixture.recover(&json!({"terminal":attempted}), false, || {
        db.execute("DELETE FROM recovery_drains", []).unwrap();
    });
    let tab = fixture.tab_at(3);
    fixture.assert_identity(&first, &json!({"terminal":tab}));
    fixture.verify(&json!({"terminal":tab}), "resume");
    let view = poll("recovered", || {
        let view = fixture.role_view(&role);
        (view["recovery"]["last"]["outcome"] == "recovered").then_some(view)
    });
    assert_eq!(view["recovery"]["last"]["cause"], "reboot");
    let history = fixture.recovery_history(&role);
    assert_eq!(reasons(&history, "attempt").len(), 2);
    assert_eq!(
        reasons(&history, "proof"),
        [json!("core_restart"), json!("verified")]
    );
    assert_eq!(fixture.count("SELECT COUNT(*) FROM recovery_episodes"), 1);
}

/// The fixture's `claude` and `bash` on another fake machine over the same
/// folders, as `Fixture::with_core` registers them.
#[cfg(feature = "test-loopback")]
fn fixture_programs(machine: &FakeHandle, bin: &Path, status_home: PathBuf) {
    machine.register_program(
        bin.join("claude"),
        Arc::new(move |process, args| {
            if args == ["--version"] {
                process.write_out(b"2.1.341 (Claude Code)\n").unwrap();
                return;
            }
            if args == ["auth", "status"] {
                let status = json!({"configDirectory":status_home,"authMethod":"claude.ai"});
                process.write_out(status.to_string().as_bytes()).unwrap();
                return;
            }
            if crate::claude_answers::asked(&args) {
                crate::claude_answers::answer(&process);
                return;
            }
            process.write_out(b"ADE role fixture\n").unwrap();
            let _ = process.sleep(Duration::from_secs(60));
        }),
    );
    machine.register_program(
        bin.join("bash"),
        Arc::new(|process, _| {
            let _ = process.sleep(Duration::from_secs(60));
        }),
    );
}

/// recovery.md, lost spawn result: the core dies after the platform created
/// the recovered process and before its result and process tree are
/// recorded. The next core on the same boot cannot prove that process gone,
/// so the attempt counts, the possible survivor fences the role and nothing
/// starts a second time.
#[cfg(feature = "test-loopback")]
#[test]
fn a_lost_spawn_result_fences_the_role_and_starts_nothing_twice() {
    const ROOT: &str = "ADE_RECOVERY_LOST_SPAWN_ROOT";
    let config = "recovery_confirm_ms = 5000\nrecovery_watch_ms = 300\nrecovery_retry_ms = 10\n";
    if let Some(root) = std::env::var_os(ROOT) {
        // The doomed core's machine: everything lives under the shared root.
        let root = PathBuf::from(root);
        let mut fixture = Fixture::with_config(FakeContainment::Cgroup, None, move |fake| {
            fake.root = root;
            let dir = fake.root.join("ade/config");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("config.toml"), config).unwrap();
        });
        let account = fixture.plan_account();
        let first = fixture.start();
        fixture.verify(&first, "startup");
        let role = first["role"]["id"].clone();
        ok(fixture.recovery_policy(
            &role,
            json!({"on_reboot":true,"on_reset":false,"on_crash":true,"authority":"ade","expect_revision":0}),
        ));
        fixture.room(&account);
        // The writer admits generation 2 and the core stops at its spawn.
        fixture.recover(&first, true, || {});
        std::thread::sleep(RECOVERY_BOUND);
        panic!("the core did not stop at the spawn of generation 2");
    }
    let shared = tempfile::tempdir().unwrap();
    let root = shared.path().canonicalize().unwrap();
    let name = format!(
        "{}::a_lost_spawn_result_fences_the_role_and_starts_nothing_twice",
        module_path!().split_once("::").unwrap().1
    );
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name.as_str(), "--exact", "--nocapture", "--test-threads=1"])
        .env(ROOT, &root)
        .env("ADE_TEST_CREATE_FAULT", "role_spawned_2=crash")
        .output()
        .unwrap();
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(!child.status.success(), "{output}");
    assert!(!output.contains("panicked"), "{output}");

    // The same machine after the core's loss, on the same boot.
    let mut fake = FakeConfig::new(&root);
    fake.containment = FakeContainment::Cgroup;
    let (platform, machine) = platform(fake).unwrap();
    let machine = Arc::new(machine);
    machine.set_boot(BootId::parse("fixture-reboot"));
    let state = platform.paths.dirs().state.clone();
    let account_home = platform.paths.home().join(".claude");
    let bin = root.join("bin");
    fixture_programs(&machine, &bin, account_home.clone());
    let db = Connection::open(state.join("ade.sqlite3")).unwrap();
    // What the dead core left: an admitted attempt and a spawning
    // generation without a process or a tree.
    let (spawning, process, tree): (String, Option<String>, Option<String>) = db
        .query_row(
            "SELECT state, process, tree FROM generations WHERE n = 2",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(spawning, "spawning");
    assert!(process.is_none() && tree.is_none());
    let (episode, attempts): (String, i64) = db
        .query_row("SELECT state, attempts FROM recovery_episodes", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!((episode.as_str(), attempts), ("starting", 1));
    let project: String = db
        .query_row("SELECT id FROM projects WHERE key = 'fixture'", [], |row| {
            row.get(0)
        })
        .unwrap();
    drop(db);

    let (core, connection) = connect(platform, &machine, &bin);
    let mut fixture = Fixture {
        core,
        connection,
        machine,
        project,
        state,
        account_home,
        bin,
        _root: shared,
    };
    let tab = fixture.listed().remove(0);
    let role = tab["agent"]["role_id"].clone();
    let view = poll("the give-up", || {
        let view = fixture.role_view(&role);
        (view["recovery"]["last"]["outcome"] == "failed").then_some(view)
    });
    assert_eq!(view["recovery"]["last"]["reason"], "possible_survivors");
    let history = fixture.recovery_history(&role);
    assert_eq!(reasons(&history, "attempt").len(), 1);
    assert_eq!(reasons(&history, "proof"), [json!("core_restart")]);
    assert_eq!(reasons(&history, "failed"), [json!("possible_survivors")]);
    // No second start: the tab still shows the lost attempt's generation.
    let tab = fixture.listed().remove(0);
    assert_eq!(tab["generation"], 2);
    assert_eq!(tab["state"], "lost");
    assert_eq!(
        fixture.count("SELECT COUNT(*) FROM generations WHERE survivors = 'possible' AND n = 2"),
        1
    );
}

impl Fixture {
    /// The machine loses power while the role sits at its vendor limit:
    /// nothing of an orderly stop is left, and the generation still holds
    /// `limit` when the next boot settles it.
    fn power_loss_at_limit(&mut self, first: &Value, limit: &str) {
        let terminal = first["terminal"]["id"].as_str().unwrap().to_owned();
        let db = self.db();
        let limit = limit.to_owned();
        self.recover(first, true, || {
            db.execute_batch("DELETE FROM recovery_marks; DELETE FROM recovery_drains;")
                .unwrap();
            db.execute(
                "UPDATE generations SET launch = json_set(launch,
                   '$.adapter.binding.state', 'at_limit', '$.adapter.binding.limit', json(?2))
                 WHERE terminal_id = ?1 AND n = 1",
                params![terminal, limit],
            )
            .unwrap();
        });
    }

    /// The role's verified vendor limit, from a rate-limit stop of its first turn.
    fn at_limit(&mut self, first: &Value) -> String {
        let session = first["terminal"]["agent"]["session"]["id"].clone();
        self.hook(
            first,
            "StopFailure",
            json!({"hook_event_name":"StopFailure","error":"rate_limit","session_id":session}),
        );
        poll("at_limit", || {
            (self.listed()[0]["agent"]["state"] == "at_limit").then_some(())
        });
        self.db()
            .query_row(
                "SELECT json_extract(launch, '$.adapter.binding.limit') FROM generations WHERE n = 1",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }
}

/// recovery.md, qualifying stops: a power loss while the role sits at its
/// vendor limit is a limit stop. Start-up settlement records the limit before
/// the adapter's end clears it, so an owner who left reset recovery off gets
/// no launch, although reboot recovery is on and the reading shows room.
#[test]
fn a_power_loss_at_the_limit_follows_the_reset_switch() {
    let (mut fixture, traces) = recovering(FakeContainment::Cgroup);
    let account = fixture.plan_account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    ok(fixture.recovery_policy(
        &role,
        json!({"on_reboot":true,"on_reset":false,"on_crash":true,"authority":"ade","expect_revision":0}),
    ));
    let limit = fixture.at_limit(&first);
    fixture.room(&account);
    fixture.power_loss_at_limit(&first, &limit);
    assert_eq!(
        fixture.count(
            "SELECT COUNT(*) FROM recovery_marks WHERE generation = 1 AND at_limit = 1 AND stop_reason IS NULL"
        ),
        1
    );
    // Start-up reconciles before Ready, and the writer's ticks open nothing later.
    assert_eq!(fixture.count("SELECT COUNT(*) FROM recovery_episodes"), 0);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(fixture.count("SELECT COUNT(*) FROM recovery_episodes"), 0);
    assert_eq!(traces.count("recovery.opened"), 0);
    assert_eq!(fixture.listed()[0]["generation"], 1);
}

/// A role whose core restarts with this much of the account's window used. The reading holds the
/// verdict that the account's reader stores, by the move bound.
fn restarted_at(used: u32) -> (Fixture, Value, chrono::DateTime<chrono::Utc>) {
    let (mut fixture, _) = recovering(FakeContainment::Cgroup);
    let account = fixture.plan_account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    ok(fixture.recovery_policy(
        &role,
        json!({"on_reboot":true,"on_reset":true,"on_crash":false,"authority":"ade","expect_revision":0}),
    ));
    let read_at = chrono::Utc::now();
    let resets_at = read_at + chrono::TimeDelta::hours(2);
    let reading = json!({
        "source":"claude_statusline","read_at":read_at.to_rfc3339(),"verdict":"full",
        "windows":[{"name":"five_hour","used_percent":used,"resets_at":resets_at.to_rfc3339(),
                    "window_minutes":null,"reached":false}],
    });
    fixture
        .db()
        .execute(
            "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (account_id) DO UPDATE SET reading=excluded.reading, read_at=excluded.read_at",
            params![account.as_str().unwrap(), reading.to_string(), read_at.timestamp_millis()],
        )
        .unwrap();
    fixture.restart();
    (fixture, first, resets_at)
}

/// Event: the core restarts at night while the account is between the two bounds.
#[test]
fn a_session_returns_to_its_own_account_at_93_percent() {
    let (mut fixture, first, _) = restarted_at(93);
    let tab = fixture.tab_at(2);
    fixture.assert_identity(&first, &json!({"terminal":tab}));
    fixture.verify(&json!({"terminal":tab}), "resume");
    let role = first["role"]["id"].clone();
    poll("recovered", || {
        (fixture.role_view(&role)["recovery"]["last"]["outcome"] == "recovered").then_some(())
    });
}

#[test]
fn a_session_waits_for_the_reset_at_98_percent() {
    let (mut fixture, first, resets_at) = restarted_at(98);
    let role = first["role"]["id"].clone();
    let waiting = poll("a wait for the reset", || {
        let view = fixture.role_view(&role);
        (view["recovery"]["waiting"] == "limit").then_some(view)
    });
    let time = |value: &Value| {
        let time = chrono::DateTime::parse_from_rfc3339(value.as_str().unwrap()).unwrap();
        time.timestamp_millis()
    };
    // The wait is for the reset, and the account is looked at again before it.
    assert!(time(&waiting["recovery"]["next_check_at"]) <= resets_at.timestamp_millis());
    let history = fixture.recovery_history(&role);
    let wait = history.iter().find(|entry| entry["kind"] == "waiting");
    let wait = wait.unwrap();
    assert_eq!(wait["reason"], "limit", "{wait}");
    assert_eq!(time(&wait["due_at"]), resets_at.timestamp_millis());
    assert_eq!(fixture.listed()[0]["generation"], 1);
}

/// Event: the agent waits for its limit, and the person goes on with its conversation in a plain
/// terminal. The limit then has room, and recovery finds the conversation open there.
fn recovered_beside_a_terminal() -> (Fixture, Value, Value) {
    let (mut fixture, first, _) = restarted_at(98);
    let role = first["role"]["id"].clone();
    poll("a wait for the reset", || {
        (fixture.role_view(&role)["recovery"]["waiting"] == "limit").then_some(())
    });
    let session = &first["terminal"]["agent"]["session"]["id"];
    // A shell tab names the program by its path, and the path has to exist.
    let program = fixture.bin.join("claude");
    fs::create_dir_all(&fixture.bin).unwrap();
    fs::write(&program, "").unwrap();
    let shell = json!({"program":program,"args":["--resume",session]});
    let cwd = json!({"kind":"project","project_id":fixture.project});
    let plain =
        ok(fixture.write("terminal.create", json!({"cwd":cwd,"shell":shell})))["terminal"].clone();
    let account = first["terminal"]["accounts"][0]["account_id"].clone();
    fixture.room(&account);
    let view = poll("recovery to look at the conversation", || {
        let view = fixture.role_view(&role);
        let started = fixture.tab_of(&first["terminal"]["id"])["generation"] != 1;
        (started || view["recovery"]["waiting"] != "limit").then_some(view)
    });
    let recovery = &view["recovery"];
    assert_eq!(recovery["state"], "waiting", "{recovery}");
    assert_eq!(recovery["waiting"], "session_open", "{recovery}");
    assert!(recovery["next_check_at"].is_string(), "{recovery}");
    assert_eq!(recovery["attempts"], 0, "{recovery}");
    assert_eq!(fixture.tab_of(&plain["id"])["state"], "running");
    assert_eq!(fixture.tab_of(&first["terminal"]["id"])["generation"], 1);
    (fixture, first, plain)
}

impl Fixture {
    fn tab_of(&mut self, id: &Value) -> Value {
        let listed = self.listed();
        listed.into_iter().find(|tab| tab["id"] == *id).unwrap()
    }

    /// The next check of the one open episode is due now, whatever delay it was given.
    fn check_is_due(&self, waited_ms: i64) {
        let changed = self.db().execute(
            "UPDATE recovery_episodes SET due_at = 0, wait_started_at = wait_started_at - ?1",
            [waited_ms],
        );
        assert_eq!(changed.unwrap(), 1);
    }
}

#[test]
fn a_role_goes_on_once_the_terminal_with_its_conversation_has_ended() {
    let (mut fixture, first, plain) = recovered_beside_a_terminal();
    ok(fixture.write("terminal.close", json!({"terminal_id":plain["id"]})));
    fixture.check_is_due(0);
    let tab = fixture.tab_at(2);
    fixture.assert_identity(&first, &json!({"terminal":tab}));
    fixture.verify(&json!({"terminal":tab}), "resume");
    let role = first["role"]["id"].clone();
    poll("recovered", || {
        (fixture.role_view(&role)["recovery"]["last"]["outcome"] == "recovered").then_some(())
    });
    let history = fixture.recovery_history(&role);
    assert_eq!(
        reasons(&history, "waiting"),
        [json!("limit"), json!("session_open")]
    );
}

/// Event: the core is lost while the terminal runs, and the next one cannot say yet whether the
/// terminal's client is gone. The core after it can.
#[test]
fn a_role_waits_for_a_lost_terminal_until_its_client_is_proved_gone() {
    let (mut fixture, first, plain) = recovered_beside_a_terminal();
    let role = first["role"]["id"].clone();
    let machine = fixture.machine.clone();
    let unproved = |on| machine.set_faults(|faults| faults.members_check_hangs = on);
    fixture.recover(&json!({"terminal":plain}), false, || unproved(true));
    let lost = fixture.tab_of(&plain["id"]);
    assert_eq!(lost["state"], "lost");
    assert_eq!(lost["survivors"], "possible");
    fixture.check_is_due(0);
    poll("the check of the next core", || {
        (fixture.count("SELECT due_at FROM recovery_episodes") > 0).then_some(())
    });
    let recovery = fixture.role_view(&role)["recovery"].clone();
    assert_eq!(recovery["state"], "waiting", "{recovery}");
    assert_eq!(recovery["waiting"], "session_open", "{recovery}");
    assert_eq!(fixture.tab_of(&first["terminal"]["id"])["generation"], 1);

    unproved(false);
    fixture.restart();
    let gone = fixture.tab_of(&plain["id"]);
    assert_eq!(gone["state"], "lost");
    assert_eq!(gone["survivors"], "none");
    fixture.check_is_due(0);
    let tab = fixture.tab_at(2);
    fixture.assert_identity(&first, &json!({"terminal":tab}));
    fixture.verify(&json!({"terminal":tab}), "resume");
    poll("recovered", || {
        (fixture.role_view(&role)["recovery"]["last"]["outcome"] == "recovered").then_some(())
    });
}

#[test]
fn a_role_whose_conversation_stays_open_for_a_day_says_so() {
    let (mut fixture, first, plain) = recovered_beside_a_terminal();
    fixture.check_is_due(24 * 60 * 60 * 1000);
    let role = first["role"]["id"].clone();
    let last = poll("the end of the wait", || {
        let last = fixture.role_view(&role)["recovery"]["last"].clone();
        last.is_object().then_some(last)
    });
    assert_eq!(last["outcome"], "failed", "{last}");
    assert_eq!(last["reason"], "session_open", "{last}");
    assert_eq!(fixture.tab_of(&plain["id"])["state"], "running");
    assert_eq!(fixture.tab_of(&first["terminal"]["id"])["generation"], 1);
}

/// recovery.md, account eligibility: a full reading that names no reset
/// leaves the vendor's reset, which the ended generation recorded with its
/// limit, to schedule the check.
#[test]
fn the_recorded_vendor_reset_schedules_the_check_when_the_reading_has_none() {
    let (mut fixture, _) = recovering(FakeContainment::Cgroup);
    let account = fixture.plan_account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let role = first["role"]["id"].clone();
    ok(fixture.recovery_policy(
        &role,
        json!({"on_reboot":false,"on_reset":true,"on_crash":false,"authority":"ade","expect_revision":0}),
    ));
    let limit = fixture.at_limit(&first);
    let resets_at = chrono::Utc::now() + chrono::TimeDelta::minutes(10);
    let limit: String = fixture
        .db()
        .query_row(
            "SELECT json_set(json(?1), '$.resets_at', ?2)",
            params![
                limit,
                resets_at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            ],
            |row| row.get(0),
        )
        .unwrap();
    let read_at = chrono::Utc::now();
    let reading = json!({
        "source":"claude_statusline","read_at":read_at.to_rfc3339(),"verdict":"full",
        "windows":[{"name":"five_hour","used_percent":100,"resets_at":null,
                    "window_minutes":null,"reached":true}],
    });
    fixture
        .db()
        .execute(
            "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (account_id) DO UPDATE SET reading=excluded.reading, read_at=excluded.read_at",
            params![account.as_str().unwrap(), reading.to_string(), read_at.timestamp_millis()],
        )
        .unwrap();
    fixture.power_loss_at_limit(&first, &limit);
    let waiting = poll("a wait for the recorded reset", || {
        let view = fixture.role_view(&role);
        (view["recovery"]["state"] == "waiting" && view["recovery"]["waiting"] == "limit")
            .then_some(view)
    });
    assert_eq!(waiting["recovery"]["cause"], "reset");
    let next = chrono::DateTime::parse_from_rfc3339(
        waiting["recovery"]["next_check_at"].as_str().unwrap(),
    )
    .unwrap();
    assert_eq!(next.timestamp_millis(), resets_at.timestamp_millis());
    assert_eq!(fixture.listed()[0]["generation"], 1);
}

/// recovery.md, going on with the work: the fixture of a role ADE may bring back after anything.
struct GoingOn {
    fixture: Fixture,
    launches: Launches,
    crash: Arc<AtomicBool>,
    account: Value,
    first: Value,
    role: Value,
    session: String,
}

impl GoingOn {
    fn new() -> Self {
        Self::answering(crate::claude_answers::answer)
    }

    /// The same with a client that says `answer` of its limits.
    fn answering(answer: impl Fn(&ProcCtx) + Send + Sync + 'static) -> Self {
        let (mut fixture, _) = recovering(FakeContainment::Cgroup);
        // The person chose Russian in Settings, whatever the machine speaks.
        fs::write(
            fixture.state.join("ui-settings.json"),
            json!({"language":"ru"}).to_string(),
        )
        .unwrap();
        let crash = Arc::new(AtomicBool::new(false));
        let launches =
            fixture.answering_claude(crash.clone(), Arc::new(AtomicBool::new(false)), answer);
        let account = fixture.plan_account();
        let first = fixture.start();
        fixture.verify(&first, "startup");
        let role = first["role"]["id"].clone();
        ok(fixture.recovery_policy(
            &role,
            json!({"on_reboot":true,"on_reset":true,"on_crash":true,"authority":"ade","expect_revision":0}),
        ));
        fixture.room(&account);
        let session = first["terminal"]["agent"]["session"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        Self {
            fixture,
            launches,
            crash,
            account,
            first,
            role,
            session,
        }
    }

    /// The first messages of the resuming launches, once `count` of them have started.
    fn told(&self, count: usize) -> Vec<Option<String>> {
        poll(&format!("{count} resuming launches"), || {
            let told = self.launches.resumed(&self.session);
            (told.len() >= count).then_some(told)
        })
    }

    /// What the history says of the line, in order.
    fn decisions(&mut self) -> Vec<Value> {
        reasons(&self.fixture.recovery_history(&self.role), "continuation")
    }

    fn decided(&mut self, expected: &[&str]) {
        poll(&format!("{expected:?}"), || {
            (self.decisions().len() == expected.len()).then_some(())
        });
        assert_eq!(self.decisions(), expected);
    }

    fn prove(&mut self, generation: u64) {
        let tab = self.fixture.tab_at(generation);
        self.fixture.verify(&json!({"terminal":tab}), "resume");
    }

    /// Claude Code writes a message it was given into the session.
    fn records(&self, text: &str) {
        let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let row = json!({"type":"user","timestamp":at,"sessionId":self.session,
            "message":{"role":"user","content":text}});
        let mut record = fs::OpenOptions::new()
            .append(true)
            .open(self.fixture.transcript(&self.first))
            .unwrap();
        std::io::Write::write_all(&mut record, format!("{row}\n").as_bytes()).unwrap();
    }

    fn submits(&mut self, generation: u64, text: &str) {
        let tab = self.fixture.tab_at(generation);
        let payload = json!({"hook_event_name":"UserPromptSubmit","session_id":self.session,
            "prompt":text});
        self.fixture
            .hook(&json!({"terminal":tab}), "UserPromptSubmit", payload);
        poll("a turn", || self.reported_message(generation).then_some(()));
    }

    /// Whether Claude Code reported a message to this generation. Its state does not say: a launch
    /// with a message is shown as running from the start.
    fn reported_message(&self, generation: u64) -> bool {
        self.fixture.count(&format!(
            "SELECT COUNT(*) FROM generations WHERE n = {generation}
             AND json_extract(launch, '$.adapter.last_prompt_submit') IS NOT NULL"
        )) == 1
    }

    fn waits(&mut self) -> Value {
        self.fixture.listed()[0]["waits"]["reason"].clone()
    }

    /// The resumed session gets exactly this line, and never a second one.
    fn goes_on(mut self, cause: &str) {
        let line = format!(
            "adehq: the session was interrupted and is now resumed. Cause: {cause}. Read your rules again and go on with the task you had begun. If nothing was unfinished, say so and stop."
        );
        self.fixture.tab_at(2);
        assert_eq!(self.told(1), [Some(line.clone())]);
        self.records(&line);
        self.prove(2);
        self.submits(2, &line);
        self.decided(&["sent", "delivered"]);
        assert_eq!(self.waits(), Value::Null);
        // The writer looks again and again.
        std::thread::sleep(Duration::from_millis(2500));
        assert_eq!(self.told(1).len(), 1);
        assert_eq!(self.decisions(), ["sent", "delivered"]);
        // The next core knows it too, and an end the owner asked for starts nothing.
        let stop = json!({"role_id":self.role,"expect_generation":2});
        ok(self.fixture.write("agent.stop", stop));
        self.fixture.restart();
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(self.told(1).len(), 1);
        assert_eq!(self.decisions(), ["sent", "delivered"]);
    }
}

#[test]
fn a_role_brought_back_after_a_reboot_is_told_once_to_go_on() {
    let mut case = GoingOn::new();
    case.submits(1, "Fix the build");
    let first = case.first.clone();
    case.fixture.recover(&first, true, || {});
    case.goes_on("a restart of the computer or adehq");
}

#[test]
fn a_role_brought_back_after_a_crash_is_told_once_to_go_on() {
    let mut case = GoingOn::new();
    case.submits(1, "Fix the build");
    case.crash.store(true, Ordering::Release);
    case.goes_on("a crash");
}

#[test]
fn a_role_brought_back_after_a_limit_is_told_once_to_go_on() {
    let mut case = GoingOn::new();
    let first = case.first.clone();
    let limit = case.fixture.at_limit(&first);
    case.fixture.answered_room(&case.account);
    case.fixture.power_loss_at_limit(&first, &limit);
    case.goes_on("a limit");
}

/// The agent stops at its limit during a turn, its session still tells of room, and then the
/// computer or the client alone ends. `stopped` is set in between: the stop stands, and nothing
/// has ended yet.
fn ends_at_its_limit(case: &mut GoingOn, power_loss: bool, stopped: &AtomicBool) {
    case.submits(1, "Fix the build");
    let first = case.first.clone();
    let limit = case.fixture.at_limit(&first);
    stopped.store(true, Ordering::Release);
    case.fixture.room(&case.account);
    if power_loss {
        case.fixture.power_loss_at_limit(&first, &limit);
    } else {
        case.crash.store(true, Ordering::Release);
    }
}

/// Answers with the used percent of the five hours, or with no numbers, and says that nothing is
/// charged beyond the plan. `asked` runs when the question comes, and not for an introduction.
fn answers_with_charges(ctx: &ProcCtx, used: Option<u64>, asked: impl FnOnce()) {
    use crate::claude_answers::{Limits, keep, reply, request};

    let Some(request) = request(ctx) else {
        return;
    };
    asked();
    let mut limits = Limits::recorded(chrono::Utc::now().timestamp_millis());
    limits.five_hour.0 = used.unwrap_or(0);
    let (mut answer, kept) = limits.told();
    let told = &mut answer["response"]["response"]["rate_limits"];
    if used.is_some() {
        told["extra_usage"] = json!({"is_enabled":false,"monthly_limit":null,"used_credits":null,
            "utilization":null});
        keep(ctx, kept);
    } else {
        *told = Value::Null;
    }
    reply(ctx, &request, answer);
}

/// A client that says `used` once `stopped` is set, and room before, and the questions that it
/// has got since then.
fn asked_after_the_stop(used: Option<u64>) -> (GoingOn, Arc<AtomicBool>, Arc<AtomicUsize>) {
    let stopped = Arc::new(AtomicBool::new(false));
    let asked = Arc::new(AtomicUsize::new(0));
    let (after, count) = (stopped.clone(), asked.clone());
    let case = GoingOn::answering(move |ctx| {
        if after.load(Ordering::Acquire) {
            answers_with_charges(ctx, used, || {
                count.fetch_add(1, Ordering::AcqRel);
            });
        } else {
            answers_with_charges(ctx, Some(4), || {});
        }
    });
    (case, stopped, asked)
}

/// recovery.md, "Room": the numbers of a session prove no room after a stop that names no reset.
/// Nobody has told of extra charges on this account yet, so the recovery asks it about them, and
/// the numbers of that answer prove the room.
#[test]
fn a_stop_without_a_reset_is_asked_about_at_once() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return; // Nobody asks Claude Code there.
    }
    for power_loss in [true, false] {
        let (mut case, stopped, asked) = asked_after_the_stop(Some(4));
        ends_at_its_limit(&mut case, power_loss, &stopped);
        case.told(1);
        let questions = asked.load(Ordering::Acquire);
        assert_eq!(
            questions, 1,
            "asked after the stop, power loss {power_loss}"
        );
        case.goes_on("a limit");
    }
}

#[test]
fn an_answer_without_room_after_a_stop_starts_nothing_and_is_not_asked_for_again_at_once() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return; // Nobody asks Claude Code there.
    }
    for (used, waiting) in [(Some(100), "limit"), (None, "reading")] {
        let (mut case, stopped, asked) = asked_after_the_stop(used);
        ends_at_its_limit(&mut case, true, &stopped);
        let role = case.role.clone();
        poll("the question", || {
            (asked.load(Ordering::Acquire) > 0).then_some(())
        });
        poll(&format!("a wait after {used:?}"), || {
            let view = case.fixture.role_view(&role);
            (view["recovery"]["waiting"] == waiting).then_some(())
        });
        let questions = asked.load(Ordering::Acquire);
        assert_eq!(questions, 1, "asked after the stop, {used:?}");
        // An edit of the account wakes the wait before its time.
        let edit = json!({"account_id":case.account,"label":"Edited"});
        ok(case.fixture.read("account.update", edit));
        std::thread::sleep(Duration::from_millis(2500));
        let questions = asked.load(Ordering::Acquire);
        assert_eq!(questions, 1, "asked again after the edit, {used:?}");
        assert_eq!(case.fixture.listed()[0]["generation"], 1, "after {used:?}");
        assert!(case.launches.resumed(&case.session).is_empty());
    }
}

#[test]
fn a_role_whose_turn_had_ended_is_brought_back_without_a_word() {
    let mut case = GoingOn::new();
    case.submits(1, "Fix the build");
    // The end is told from the message by its later time.
    std::thread::sleep(Duration::from_millis(5));
    let first = case.first.clone();
    let stop = json!({"hook_event_name":"Stop","session_id":case.session});
    case.fixture.hook(&first, "Stop", stop);
    poll("the end of the turn", || {
        (case.fixture.listed()[0]["agent"]["state"] == "waiting_input").then_some(())
    });
    case.fixture.recover(&first, true, || {});
    case.prove(2);
    case.decided(&["nothing_open"]);
    assert_eq!(case.told(1), [None]);
    // Nobody has to do anything about it.
    assert_eq!(case.waits(), Value::Null);
}

/// The core records the line, starts the launch that carries it and dies before the proof.
fn dies_with_the_line_on_its_way(case: &mut GoingOn, before_start: impl FnOnce(&GoingOn)) {
    case.submits(1, "Fix the build");
    let first = case.first.clone();
    case.fixture.recover(&first, true, || {});
    let attempted = case.fixture.tab_at(2);
    assert!(case.told(1)[0].is_some());
    assert_eq!(case.decisions(), ["sent"]);
    before_start(case);
    let db = case.fixture.db();
    case.fixture
        .recover(&json!({"terminal":attempted}), false, || {
            db.execute("DELETE FROM recovery_drains", []).unwrap();
        });
    case.prove(3);
}

#[test]
fn a_line_that_never_reached_the_session_goes_with_the_next_launch() {
    let mut case = GoingOn::new();
    // The session's record has no such message, and Claude Code reported none.
    dies_with_the_line_on_its_way(&mut case, |_| {});
    let told = case.told(2);
    assert_eq!(told.len(), 2);
    assert_eq!(told[0], told[1]);
    assert_eq!(case.decisions()[..2], [json!("sent"), json!("sent")]);
}

#[test]
fn a_line_the_session_holds_is_not_sent_again_and_the_person_is_told() {
    let mut case = GoingOn::new();
    dies_with_the_line_on_its_way(&mut case, |case| {
        case.records(case.told(1)[0].as_deref().unwrap());
    });
    case.decided(&["sent", "already_sent"]);
    assert_eq!(case.told(2)[1], None);
    // The turn it began died with the core, so the agent stands.
    assert_eq!(case.waits(), "resumed_idle");
    case.submits(3, "Go on");
    assert_eq!(case.waits(), Value::Null);
}

/// A role brought back whose line never showed up: its second generation waits for the person.
fn stands_after_a_reboot() -> GoingOn {
    let mut case = GoingOn::new();
    case.submits(1, "Fix the build");
    let first = case.first.clone();
    case.fixture.recover(&first, true, || {});
    case.prove(2);
    assert_eq!(case.waits(), Value::Null, "it may still arrive");
    case.decided(&["sent", "unconfirmed"]);
    assert_eq!(case.waits(), "resumed_idle");
    assert_eq!(case.told(1).len(), 1);
    case
}

#[test]
fn a_line_that_shows_up_nowhere_becomes_a_wait_of_the_person() {
    stands_after_a_reboot();
}

#[test]
fn the_wait_of_a_resumed_role_goes_as_soon_as_the_person_writes() {
    let mut case = stands_after_a_reboot();
    let tab = case.first["terminal"]["id"].clone();
    let mut person = move_by_hand::Typist::attach(&case.fixture, &tab);
    // A draft is no message yet.
    ok(person.type_text(&case.fixture, 2, "Go on"));
    assert_eq!(case.waits(), "resumed_idle");
    ok(person.type_text(&case.fixture, 2, "\r"));
    assert_eq!(case.waits(), Value::Null);
    // The message alone ended it: the agent has reported no turn.
    assert!(!case.reported_message(2));
    assert_eq!(case.told(1).len(), 1);
}

#[test]
fn the_wait_of_a_resumed_role_goes_as_soon_as_the_agent_starts_a_turn() {
    let mut case = stands_after_a_reboot();
    // Nobody typed anything: only the client reports.
    case.submits(2, "A background command ended");
    assert_eq!(case.waits(), Value::Null);
    // It does not come back when that turn is over.
    let tab = case.fixture.tab_at(2);
    let stop = json!({"hook_event_name":"Stop","session_id":case.session});
    case.fixture.hook(&json!({"terminal":tab}), "Stop", stop);
    poll("the end of the turn", || {
        (case.fixture.listed()[0]["agent"]["state"] == "waiting_input").then_some(())
    });
    assert_eq!(case.waits(), Value::Null);
    assert_eq!(case.told(1).len(), 1);
}
