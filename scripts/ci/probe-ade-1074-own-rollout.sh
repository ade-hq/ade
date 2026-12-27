#!/usr/bin/env bash
set -euo pipefail

plan=ipc::control::tests::account_plan
core=crates/ade-core/src
base=1558632391eef46c91302987327f6d72eb1c0f61
mode=$1
billing="$core/accounts/billing_route.rs"
dialogue="$core/dialogue/codex.rs"
accounts="$core/accounts/moves.rs"

test_case() {
  cargo test --locked -p ade-core --features "$FEATURES" --lib "$plan::$1" -- --exact --nocapture
}

case "$mode" in
  current)
    test_case shared_codex_home::a_by_plan_relaunch_continues_the_adopted_codex_conversation_on_its_own_account
    ;;
  base)
    git fetch --depth=1 origin "$base"
    restore=("$billing" "$dialogue" "$accounts" "$core/pty/lifecycle/roles/recovery.rs")
    trap 'git restore --source=HEAD -- "${restore[@]}"' EXIT
    git restore --source="$base" -- "${restore[@]}"
    test_case shared_codex_home::a_by_plan_relaunch_continues_the_adopted_codex_conversation_on_its_own_account
    ;;
  links|database|shared)
    trap 'git restore --source=HEAD -- "$billing" "$dialogue" "$accounts"' EXIT
    node --input-type=module - "$mode" "$billing" "$dialogue" "$accounts" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const [mode, billing, dialogue, accounts] = process.argv.slice(2);
function change(path, before, after) {
  const original = readFileSync(path, "utf8");
  if (original.split(before).length !== 2) throw Error(`Expected one match in ${path}`);
  writeFileSync(path, original.replace(before, after));
}
if (mode === "links") {
  change(billing, "Some(paths),", "None,");
  change(dialogue, "} else if kind.is_file()\n", "} else if (kind.is_file() || (kind.is_symlink() && path.is_file()))\n");
}
if (mode === "database") {
  change(billing, "sqlite_provider(database, id).map(|openai| openai.unwrap_or(true))", "Some(true)");
}
if (mode === "shared") {
  change(accounts, "CodexResumeStore::Plain => CodexResumeStore::Adopted,", "CodexResumeStore::Plain => CodexResumeStore::Legacy,");
}
JS
    case "$mode" in
      links)
        failures=0
        test_case adopted_codex_recovery::an_adopted_codex_reboot_refuses_a_rollout_linked_outside_its_home || failures=1
        test_case adopted_codex_recovery::an_adopted_codex_reboot_refuses_a_sessions_directory_linked_outside_its_home || failures=1
        exit "$failures"
        ;;
      database)
        test_case adopted_codex_recovery::an_adopted_codex_reboot_refuses_a_different_provider_in_its_database
        ;;
      shared)
        test_case adopted_codex_recovery::an_adopted_codex_home_keeps_its_conversation_after_a_reboot
        ;;
    esac
    ;;
esac
