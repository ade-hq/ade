import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [tree, arm] = process.argv.slice(2);
const tests = join(tree, "crates/ade-core/src/ipc/control/tests/account_plan");

if (arm === "windows-crash") {
  const path = join(tests, "standing/goes_on.rs");
  const source = readFileSync(path, "utf8");
  const dated = source.indexOf("async fn a_dated_stop_keeps_its_wait_when_restart_sees_room_asked_before_the_stop() {");
  const crash = source.indexOf("async fn a_crash_after_a_successful_turn_does_not_inherit_the_old_limit_date() {");
  const setupStart = source.indexOf("    let reset = now()", dated);
  const setupEnd = source.indexOf("    plan(&core,", setupStart);
  const crashStart = source.indexOf("    let (mut core, _vendor, mut owner, pair) = fixture().await;", crash);
  const crashEnd = source.indexOf("    let mut role = Role::limited", crashStart);
  if ([dated, crash, setupStart, setupEnd, crashStart, crashEnd].some(offset => offset === -1)) {
    throw new Error("missing dated or crash setup");
  }
  const setup = source.slice(setupStart, setupEnd)
    .replace("let (mut core, client,", "let (core, client,")
    .replaceAll("Told::Undated", "Told::Ago(0)");
  if (setup === source.slice(setupStart, setupEnd) || !setup.includes("Pair::claude")) {
    throw new Error("the dated setup must install the Windows stand-in before registration");
  }
  writeFileSync(path, source.slice(0, crashStart) + setup + source.slice(crashEnd));
} else {
  const path = join(tests, "standing.rs");
  const source = readFileSync(path, "utf8");
  const original = `async fn ends_a_turn_well(core: &Core, role: &mut Role) {
    role.reports("UserPromptSubmit", json!({"prompt": "Try once more"}))
        .await;
    role.reports("Stop", json!({"background_tasks": []})).await;
    wait("the end of the turn", || {
        (role.state(core) == "waiting_input").then_some(())
    })
    .await;
}`;
  if (source.split(original).length !== 2) throw new Error("expected one successful-turn helper");
  const withIds = original
    .replace('"prompt": "Try once more"', '"prompt": "Try once more", "prompt_id": "successful-after-room"')
    .replace('"background_tasks": []', '"background_tasks": [], "prompt_id": "successful-after-room"');
  const helper = arm === "delivery-without-id" ? original : withIds;
  const print = `
    let shared = core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    let state = store.claude_generation(role.terminal["id"].as_str().unwrap(),
        role.terminal["generation"].as_u64().unwrap()).unwrap().unwrap();
    let turn = serde_json::to_value(&state.turn).unwrap();
    println!("ADE996_AFTER_STOP {}", json!({"binding.limit": state.binding.limit,
        "turn.cut": turn["cut"], "done_at": turn["done_at"]}));
}`;
  writeFileSync(path, source.replace(original, helper.slice(0, -1) + print));
}
