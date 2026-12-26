//! An agent stands at a limit on an account where a model has used up its own week (ADE-881).
use super::*;

/// Fable's week is full, and so is the five-hour window.
fn both_full(core: &Core, account: &Account, five_hour: i64, week: i64) {
    let window = |name: &str, reset: i64, minutes: u32| {
        json!({"name": name, "used_percent": 100, "resets_at": timestamp(reset),
               "window_minutes": minutes, "reached": true})
    };
    let mut fable = window("seven_day_scoped.1", week, 10_080);
    fable["model"] = json!("Fable");
    let at = now();
    let reading = json!({"source": "claude_usage_control", "read_at": timestamp(at),
        "verdict": "full", "windows": [window("five_hour", five_hour, 300), fable]});
    let changed = core.db().execute(
        "UPDATE account_readings SET reading = ?2, read_at = ?3 WHERE account_id = ?1",
        params![account.id, reading.to_string(), at],
    );
    assert_eq!(changed.unwrap(), 1);
}

/// Event: an Opus and a Fable agent stand at the five hours of one account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_waits_for_the_reset_of_its_own_model() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let opus = Role::limited(&core, &mut owner, &pair, "opus").await;
    let fable = Role::limited(&core, &mut owner, &pair, "fable").await;
    let (session, week) = (now() + 60 * MINUTE, now() + 48 * 60 * MINUTE);
    under_lock(&core, || {
        for (role, model) in [(&opus, "claude-opus-5-5"), (&fable, "claude-fable-5-2")] {
            let named = "UPDATE roles SET model = ?1 WHERE id = ?2";
            let changed = core.db().execute(named, params![model, role.id.as_str()]);
            assert_eq!(changed.unwrap(), 1);
        }
        both_full(&core, &pair.first, session, week);
    });
    wait("the resets that the agents wait for", || {
        (awaited(&core, &opus)? == (session, false) && awaited(&core, &fable)? == (week, false))
            .then_some(())
    })
    .await;
}

/// Event: the session goes on and its status line tells the numbers of all models. It has no window
/// of a single one, so a used-up week of one stays, with the time at which it was read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_status_line_leaves_the_used_up_week_of_a_model() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let mut role = Role::limited(&core, &mut owner, &pair, "worker").await;
    let (session, week) = (now() + 60 * MINUTE, now() + 48 * 60 * MINUTE);
    under_lock(&core, || both_full(&core, &pair.first, session, week));
    let before = stored(&core, &pair.first);
    resumed::used_up(&core, &mut role, session).await;
    let told = wait("the numbers of the status line", || {
        let reading = stored(&core, &pair.first);
        (reading["source"] == "claude_statusline").then_some(reading)
    })
    .await;
    let windows = told["windows"].as_array().unwrap();
    let kept = windows.iter().find(|one| one["model"] == "Fable");
    let kept = kept.unwrap_or_else(|| panic!("Fable's week is gone: {told}"));
    assert_eq!(kept["read_at"], before["read_at"], "{told}");
    assert_eq!(kept["resets_at"], json!(timestamp(week)), "{told}");
    let session = windows.iter().find(|one| one["name"] == "five_hour");
    assert!(session.unwrap().get("read_at").is_none(), "{told}");
}
