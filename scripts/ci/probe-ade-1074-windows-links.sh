#!/usr/bin/env bash
set -euo pipefail

billing=crates/ade-core/src/accounts/billing_route.rs
dialogue=crates/ade-core/src/dialogue/codex.rs
plan=ipc::control::tests::account_plan::adopted_codex_recovery
if [[ $1 == links ]]; then
  node --input-type=module - "$billing" "$dialogue" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const [billing, dialogue] = process.argv.slice(2);
function change(path, before, after) {
  const original = readFileSync(path, "utf8").replaceAll("\r\n", "\n");
  if (original.split(before).length !== 2) throw Error(`Expected one match in ${path}`);
  writeFileSync(path, original.replace(before, after));
}
change(billing, "Some(paths),", "None,");
change(dialogue, "} else if kind.is_file()\n", "} else if (kind.is_file() || (kind.is_symlink() && path.is_file()))\n");
JS
fi
failed=0
for name in \
  an_adopted_codex_reboot_refuses_a_rollout_linked_outside_its_home \
  an_adopted_codex_reboot_refuses_a_sessions_directory_linked_outside_its_home; do
  cargo test --locked -p ade-core --features "$FEATURES" --lib "$plan::$name" -- --exact --nocapture || failed=1
done
exit "$failed"
