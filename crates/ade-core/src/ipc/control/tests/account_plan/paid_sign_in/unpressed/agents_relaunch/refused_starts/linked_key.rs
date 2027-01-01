//! A refused start pressed again after its account became a linked key (ADE-924).
use super::*;

// Road 4 of the linked key: the press from the line is an ordinary start, so a key with no
// spending limit refuses it in the key's own words, and that refusal adds no line of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_start_pressed_again_on_a_linked_key_starts_nobody_and_leaves_no_row() {
    let mut scene = Scene::new(Asked::Relaunch).await;
    let role = json!({"key": "fresh", "title": "fresh"});
    scene.stands_at(Limit::UsedUp, now() + HOUR);
    let args = json!({"project_id": scene.case.project, "role": role,
        "client": "claude_code", "account_id": scene.case.own.id, "cwd": {"kind": "project"},
        "control": {"set": "worker"}, "prompt": FIRST_PROMPT});
    let answer = scene.pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(
        answer["error"]["details"]["reason"], "vendor_limit_reached",
        "{answer}"
    );
    scene.case.nobody_launched();
    let lines = lines_of(&scene.askers_tab().await);
    assert_eq!(
        lines.len(),
        1,
        "the new role's refusal is at the asker: {lines:?}"
    );
    let line = lines[0].clone();
    assert_eq!(line["new_role"], role, "{line}");

    // The limit is over, and meanwhile the account became a key with no spending limit.
    let own = &scene.case.own;
    own.reading(&scene.case.core, 20, now() + HOUR);
    key_without_limit::mark_key_without_limit(&scene.case.core, own);
    let start = new_role_start(&mut scene.page, &line).await;
    assert_eq!(start["role"], role, "{start}");
    assert_eq!(start["account_id"], scene.case.own.id, "{start}");
    let rows = |tabs: &[Value]| -> Vec<(Value, Vec<Value>)> {
        tabs.iter()
            .map(|tab| (tab["id"].clone(), lines_of(tab)))
            .collect()
    };
    let before = rows(&tabs(&mut scene.page, &scene.case.project).await);

    let pressed = scene
        .page
        .mutation("agent.start", start, Uuid::now_v7())
        .await;

    assert_eq!(pressed["ok"], false, "{pressed}");
    assert_eq!(pressed["error"]["code"], "account_unusable", "{pressed}");
    assert_eq!(
        pressed["error"]["details"]["reason"], "key_spending_off",
        "{pressed}"
    );
    assert_eq!(
        pressed["error"]["details"]["account_id"], scene.case.own.id,
        "{pressed}"
    );
    scene.case.nobody_launched();
    let after = rows(&tabs(&mut scene.page, &scene.case.project).await);
    assert_eq!(
        after, before,
        "the key's refusal left a row of its own or a tab for the new role"
    );
    assert!(
        after
            .iter()
            .flat_map(|(_, lines)| lines)
            .all(|line| line["reason"] != "key_spending_off"),
        "{after:?}"
    );
    linked_key_roads::assert_no_key_handed_out(&scene.case.core);
}
