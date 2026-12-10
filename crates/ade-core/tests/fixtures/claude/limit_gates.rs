//! Subscription ceilings and project shares enforced on role tabs
//! (accounts.md 4.4): refused starts, stops at the end of a turn, the owner's
//! notification, window resets, unknown readings and raised limits.

use std::{
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use ade_platform::{Stage, TraceEvent, TraceSink};

use super::*;

/// The gate decisions and stop notifications the core traced, in order.
#[derive(Default)]
struct Gates(Mutex<Vec<(&'static str, Value)>>);

impl TraceSink for Gates {
    fn event(&self, event: &TraceEvent) {
        let Stage::Core(stage) = &event.stage else {
            return;
        };
        let stage: &'static str = stage;
        if stage.starts_with("account.gate_") || stage == "notifications.gate_stop" {
            let tag = serde_json::from_str(&event.tag).unwrap_or_else(|_| json!(event.tag));
            self.0.lock().unwrap().push((stage, tag));
        }
    }
}

impl Gates {
    /// Wait for the `nth` (from 1) trace of `stage` about `terminal`.
    fn wait(&self, stage: &str, terminal: &Value, nth: usize) -> Value {
        let bound = Instant::now() + BOUND;
        loop {
            let seen: Vec<Value> = self
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|(name, tag)| {
                    *name == stage && (tag["terminal_id"] == *terminal || *tag == *terminal)
                })
                .map(|(_, tag)| tag.clone())
                .collect();
            if seen.len() >= nth {
                return seen[nth - 1].clone();
            }
            assert!(
                Instant::now() < bound,
                "no {stage} #{nth} for {terminal}: {:?}",
                self.0.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn count(&self, stage: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| *name == stage)
            .count()
    }
}

fn gated() -> (Fixture, Arc<Gates>) {
    let gates = Arc::new(Gates::default());
    let sink = gates.clone();
    let fixture = Fixture::with_config(FakeContainment::Cgroup, None, move |config| {
        config.trace_sinks.push(sink);
    });
    (fixture, gates)
}

fn unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn rfc3339(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0)
        .unwrap()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

impl Fixture {
    fn report(&mut self, result: &Value, source: &str, event: Option<&str>, payload: Value) {
        let terminal = &result["terminal"];
        // `event` is required: the hook event, null for a status line.
        let args = json!({
            "terminal_id":terminal["id"],"generation":terminal["generation"],"source":source,
            "event":event,"payload_bytes":payload.to_string().len(),"payload":payload,
            "truncated":false,
        });
        self.core.write(
            &mut *self.connection,
            &json!({"t":"ntf","op":"adapter.report","args":args}),
        );
    }

    /// A status line after a new API response, with documented-shape quota rows.
    fn statusline(&mut self, result: &Value, prompt: &str, rate_limits: Value) {
        let recorded: Value = serde_json::from_str(include_str!("recorded.json")).unwrap();
        let mut payload = recorded["statusline"].clone();
        payload["session_id"] = result["terminal"]["agent"]["session"]["id"].clone();
        payload["prompt_id"] = json!(prompt);
        payload["rate_limits"] = rate_limits;
        self.report(result, "claude_statusline", None, payload);
    }

    /// Claude Code's `idle_prompt`: confirmed idle, the end of the turn.
    fn idle(&mut self, result: &Value) {
        let payload = json!({
            "hook_event_name":"Notification","notification_type":"idle_prompt",
            "session_id":result["terminal"]["agent"]["session"]["id"],
        });
        self.report(result, "claude_hook", Some("Notification"), payload);
    }

    fn ceiling(&mut self, account: &Value, percent: Value) {
        ok(self.read(
            "account.update",
            json!({"account_id":account,"limit_ceiling_percent":percent}),
        ));
    }

    fn share(&mut self, project: &str, percent: Value) {
        ok(self.read(
            "account.project.set",
            json!({"project_id":project,"auto_move":false,"allowed":[],"limit_share_percent":percent}),
        ));
    }

    fn tab_state(&mut self, result: &Value) -> Value {
        let id = &result["terminal"]["id"];
        let project = result["terminal"]["project_id"].clone();
        ok(self.read("terminal.list", json!({"project_id":project})))["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == *id)
            .unwrap()["state"]
            .clone()
    }

    /// Store a reading as the readers would, with one five-hour window.
    fn reading(&self, account: &Value, used: u32, resets_at: i64) {
        let reading = json!({
            "source":"claude_statusline","read_at":rfc3339(unix_seconds()),"verdict":"full",
            "windows":[{"name":"five_hour","used_percent":used,"resets_at":rfc3339(resets_at),
                        "window_minutes":null,"reached":false}],
        });
        self.db()
            .execute(
                "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, 1)
                 ON CONFLICT (account_id) DO UPDATE SET reading = excluded.reading",
                params![account.as_str().unwrap(), reading.to_string()],
            )
            .unwrap();
    }

    /// A second single-agent project beside the fixture's own, its paths in
    /// the same canonical form as the platform gave the first.
    fn second_project(&self) -> String {
        let db = self.db();
        let (path, git): (String, String) = db
            .query_row(
                "SELECT canonical_path, common_dir FROM projects WHERE id = ?1",
                [&self.project],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let second = format!("{}second", path.strip_suffix("fixture").unwrap());
        let second_git = git.replacen(&path, &second, 1);
        fs::create_dir_all(&second_git).unwrap();
        let id = Uuid::now_v7().to_string();
        // Role starts never compare file ids; the worktree registry does, through
        // git, and this fixture has no repository for it to read.
        db.execute("INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,state,added_at,updated_at)
            VALUES (?1,'second','Second',?2,?2,'fixture-second',?3,'fixture-second-git','ok',1,1)",
            params![id, second, second_git]).unwrap();
        id
    }

    /// `verify` for a role of another project: the fixture lists its own
    /// project's tabs.
    fn verify_in(&mut self, project: &str, result: &Value) {
        let own = std::mem::replace(&mut self.project, project.to_owned());
        self.verify(result, "startup");
        self.project = own;
    }

    fn start_in(&mut self, project: &str) -> Value {
        ok(self.write(
            "agent.start",
            json!({"project_id":project,"role":{"key":"agent","title":"Fixture role"},"client":"claude_code"}),
        ))
    }

    /// Weighted usage of a role in the current hour: input tokens weigh 20.
    fn usage(&self, result: &Value, account: &Value, input_tokens: i64) {
        let hour = unix_seconds() / 3600 * 3_600_000;
        let terminal = &result["terminal"];
        self.db().execute(
            "INSERT INTO usage_buckets (terminal_id, generation, session_id, model, hour, project_id, role_id,
               client, account_id, input_tokens, cache_read_tokens, cache_write_tokens, output_tokens, source)
             VALUES (?1, ?2, ?3, 'fixture-model', ?4, ?5, ?6, 'claude_code', ?7, ?8, 0, 0, 0, 'transcript')",
            params![
                terminal["id"].as_str().unwrap(),
                terminal["generation"].as_i64().unwrap(),
                terminal["agent"]["session"]["id"].as_str().unwrap(),
                hour,
                terminal["project_id"].as_str().unwrap(),
                result["role"]["id"].as_str().unwrap(),
                account.as_str().unwrap(),
                input_tokens,
            ],
        ).unwrap();
    }
}

#[test]
fn a_reading_over_the_ceiling_stops_the_role_at_its_turn_end_and_refuses_starts() {
    let (mut fixture, gates) = gated();
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let terminal = first["terminal"]["id"].clone();
    fixture.ceiling(&account, json!(90));
    gates.wait("account.gate_unknown", &terminal, 1);

    let reset = unix_seconds() + 3_600;
    fixture.statusline(
        &first,
        "over-ceiling",
        json!({"five_hour":{"used_percentage":95,"resets_at":reset}}),
    );
    let pending = gates.wait("account.gate_pending", &terminal, 1);
    assert_eq!(pending["reason"], "ceiling_reached");
    assert_eq!(pending["account_id"], account);
    assert_eq!(fixture.tab_state(&first), "running", "stopped mid-turn");

    fixture.idle(&first);
    gates.wait("account.gate_stop", &terminal, 1);
    gates.wait("notifications.gate_stop", &terminal, 1);
    let bound = Instant::now() + BOUND;
    while fixture.tab_state(&first) != "exited" {
        assert!(Instant::now() < bound, "the role did not stop");
        std::thread::sleep(Duration::from_millis(10));
    }

    let listed = ok(fixture.read("account.list", json!({})));
    let ceiling = &listed["accounts"][0]["ceiling"];
    assert_eq!(ceiling["state"], "at", "{listed}");
    assert_eq!(ceiling["window"], "five_hour");
    assert_eq!(ceiling["resets_at"], rfc3339(reset));

    let refused = fixture.relaunch(&first, "new", json!({}));
    let details = failed(refused, "account_unusable", false);
    assert_eq!(details["reason"], "ceiling_reached");
    assert_eq!(details["limit_percent"], 90);
    assert_eq!(details["window"], "five_hour");
    assert_eq!(details["resets_at"], rfc3339(reset));
    let resolved = fixture.read(
        "account.resolve",
        json!({"client":"claude_code","project_id":fixture.project}),
    );
    assert_eq!(
        failed(resolved, "account_unusable", false)["reason"],
        "ceiling_reached"
    );
}

#[test]
fn the_window_reset_lifts_the_ceiling() {
    let (mut fixture, _) = gated();
    let account = fixture.account();
    fixture.ceiling(&account, json!(90));
    fixture.reading(&account, 95, unix_seconds() + 3_600);
    let refused = fixture.write("agent.start", fixture.start_args());
    assert_eq!(
        failed(refused, "account_unusable", false)["reason"],
        "ceiling_reached"
    );
    // The vendor's reset time passed: the window restarts at 0%.
    fixture.reading(&account, 95, unix_seconds() - 1);
    let started = fixture.start();
    assert_eq!(
        started["terminal"]["agent"]["role_id"],
        started["role"]["id"]
    );
}

#[test]
fn an_unknown_reading_refuses_new_starts_but_never_stops_a_running_role() {
    let (mut fixture, gates) = gated();
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let terminal = first["terminal"]["id"].clone();
    // No reading yet, and the fixture's sign-in qualifies for no idle probe.
    fixture.ceiling(&account, json!(90));
    gates.wait("account.gate_unknown", &terminal, 1);
    fixture.idle(&first);
    let unknown = gates.wait("account.gate_unknown", &terminal, 2);
    assert_eq!(unknown["reason"], "ceiling_unknown");
    assert_eq!(gates.count("account.gate_stop"), 0);
    assert_eq!(fixture.tab_state(&first), "running");

    let refused = fixture.relaunch(&first, "new", json!({}));
    let details = failed(refused, "account_unusable", false);
    assert_eq!(details["reason"], "ceiling_unknown");
    assert_eq!(details["limit_percent"], 90);
    assert_eq!(fixture.tab_state(&first), "running");
    let listed = ok(fixture.read("account.list", json!({})));
    assert_eq!(listed["accounts"][0]["ceiling"]["state"], "unknown");
}

#[test]
fn an_unknown_share_refuses_new_starts_but_never_stops_a_running_role() {
    let (mut fixture, gates) = gated();
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let terminal = first["terminal"]["id"].clone();
    let project = fixture.project.clone();
    // No ceiling and no reading yet: the share cannot be told.
    fixture.share(&project, json!(50));
    let unknown = gates.wait("account.gate_unknown", &terminal, 1);
    assert_eq!(unknown["reason"], "share_unknown");
    assert_eq!(fixture.tab_state(&first), "running");

    let refused = fixture.relaunch(&first, "new", json!({}));
    let details = failed(refused, "account_unusable", false);
    assert_eq!(
        (
            &details["reason"],
            &details["limit_percent"],
            &details["account_id"]
        ),
        (&json!("share_unknown"), &json!(50), &account)
    );
    assert_eq!(fixture.tab_state(&first), "running");
    assert_eq!(gates.count("account.gate_stop"), 0);
}

#[test]
fn raising_the_ceiling_cancels_the_pending_stop_and_admits_starts() {
    let (mut fixture, gates) = gated();
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let terminal = first["terminal"]["id"].clone();
    fixture.ceiling(&account, json!(90));
    gates.wait("account.gate_unknown", &terminal, 1);
    let reset = unix_seconds() + 3_600;
    fixture.statusline(
        &first,
        "over-ceiling",
        json!({"five_hour":{"used_percentage":95,"resets_at":reset}}),
    );
    gates.wait("account.gate_pending", &terminal, 1);

    fixture.ceiling(&account, json!(99));
    gates.wait("account.gate_clear", &terminal, 1);
    fixture.idle(&first);
    gates.wait("account.gate_clear", &terminal, 2);
    assert_eq!(gates.count("account.gate_stop"), 0);
    assert_eq!(fixture.tab_state(&first), "running");
    let resolved = ok(fixture.read(
        "account.resolve",
        json!({"client":"claude_code","project_id":fixture.project}),
    ));
    assert_eq!(resolved["account"]["ceiling"]["state"], "under");
    assert_eq!(resolved["account"]["ceiling"]["percent"], 95);
}

#[test]
fn project_a_stops_at_its_share_while_project_b_on_all_limits_keeps_running() {
    let (mut fixture, gates) = gated();
    let account = fixture.account();
    let a_project = fixture.project.clone();
    let b_project = fixture.second_project();
    let a = fixture.start_in(&a_project);
    fixture.verify(&a, "startup");
    let b = fixture.start_in(&b_project);
    fixture.verify_in(&b_project, &b);
    let (a_terminal, b_terminal) = (a["terminal"]["id"].clone(), b["terminal"]["id"].clone());
    // The ceiling stays under; it makes B's checks visible as clear.
    fixture.ceiling(&account, json!(95));
    gates.wait("account.gate_unknown", &a_terminal, 1);
    gates.wait("account.gate_unknown", &b_terminal, 1);
    fixture.share(&a_project, json!(5));
    gates.wait("account.gate_unknown", &a_terminal, 2);
    fixture.share(&b_project, Value::Null);
    gates.wait("account.gate_unknown", &b_terminal, 2);
    // A 100 and B 900 weighted input tokens: at 80% used, A holds 8% and B 72%.
    fixture.usage(&a, &account, 5);
    fixture.usage(&b, &account, 45);

    fixture.statusline(
        &b,
        "shared-account",
        json!({"five_hour":{"used_percentage":80,"resets_at":unix_seconds() + 3_600}}),
    );
    let pending = gates.wait("account.gate_pending", &a_terminal, 1);
    assert_eq!(pending["reason"], "share_reached");
    gates.wait("account.gate_clear", &b_terminal, 1);

    fixture.idle(&a);
    fixture.idle(&b);
    gates.wait("account.gate_stop", &a_terminal, 1);
    gates.wait("notifications.gate_stop", &a_terminal, 1);
    gates.wait("account.gate_clear", &b_terminal, 2);
    let bound = Instant::now() + BOUND;
    while fixture.tab_state(&a) != "exited" {
        assert!(Instant::now() < bound, "project A did not stop");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fixture.tab_state(&b), "running");
    assert_eq!(gates.count("account.gate_stop"), 1);

    let shares = |fixture: &mut Fixture, project: &str| {
        ok(fixture.read("account.project.get", json!({"project_id":project})))["shares"][0].clone()
    };
    let a_share = shares(&mut fixture, &a_project);
    assert_eq!(
        (
            &a_share["account_id"],
            &a_share["state"],
            &a_share["percent"]
        ),
        (&account, &json!("at"), &json!(8))
    );
    let b_share = shares(&mut fixture, &b_project);
    assert_eq!(
        (&b_share["state"], &b_share["percent"]),
        (&json!("none"), &json!(72))
    );
    let refused = fixture.relaunch(&a, "new", json!({}));
    let details = failed(refused, "account_unusable", false);
    assert_eq!(details["reason"], "share_reached");
    assert_eq!(
        (&details["limit_percent"], &details["percent"]),
        (&json!(5), &json!(8))
    );
}
