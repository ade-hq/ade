#!/usr/bin/env bash
set -euo pipefail

action=${1:?use prepare or cases}
arm=${2:?name the probe arm}
candidate=37b75e61adb76f196e0217e918a2c8dcc15a385f
baseline=78fe4c15dd0ddc6e39943e557915da90ec33f6e3
base=87e3ddbe3e3619ac6d27ed4262cd23a2b731cef3

prepare() {
  test "$(git rev-parse HEAD^)" = "$candidate"
  test "$(git rev-parse HEAD^^)" = "$baseline"
  test "$(git rev-parse HEAD^^^)" = "$base"
  git diff --exit-code "$candidate" HEAD -- crates app contracts docs ui
  git restore --source="$candidate" --worktree -- crates/ade-core
  case "$arm" in
    baseline) git restore --source="$baseline" --worktree -- crates/ade-core ;;
    candidate) ;;
    path-version)
      # Keep the selected binary and its file checks. Read and look up the version of PATH's
      # binary instead. Both reads must use that path or the final recheck would reject it.
      node --input-type=module <<'JS'
import { readFileSync, writeFileSync } from "node:fs";

const file = "crates/ade-core/src/accounts/model_catalog/codex.rs";
let source = readFileSync(file, "utf8");
for (const [before, after] of [
  [
    "        let observed = || {",
    "        let version_program = crate::accounts::detection::program(&service.platform, CLIENT, &env).ok_or(Why::Unsupported)?;\n        let observed = || {",
  ],
  [".observed(paths, CLIENT, &binary.path)", ".observed(paths, CLIENT, &version_program)"],
  ["                binary.path.clone(),", "                version_program.clone(),"],
]) {
  if (source.split(before).length !== 2) throw new Error(`Expected one occurrence of ${before}`);
  source = source.replace(before, after);
}
writeFileSync(file, source);
JS
      ;;
    *) echo "Unknown arm: $arm" >&2; return 1 ;;
  esac
  echo "ADE-1135 arm: $arm"
  git diff --stat "$candidate" -- crates/ade-core
}

run_case() {
  local target=$1 case_name=$2 expected=$3
  local log="probe-logs/$arm-${case_name##*::}.log"
  local status=0
  shift 3
  local -a target_args=(--lib)
  if [[ $target != lib ]]; then
    target_args=(--test "$target")
  fi
  cargo test --locked -p ade-core --features test-loopback,sandbox "${target_args[@]}" \
    "$case_name" -- --exact --nocapture 2>&1 | tee "$log" || status=$?
  grep -Eq '^running 1 test[[:space:]]*$' "$log" || return 1
  if [[ $expected == pass ]]; then
    [[ $status == 0 ]] && grep -Fq 'test result: ok. 1 passed; 0 failed; 0 ignored;' "$log"
    return
  fi
  [[ $status != 0 ]] || return 1
  grep -Fq 'test result: FAILED. 0 passed; 1 failed; 0 ignored;' "$log" || return 1
  for text in "$@"; do
    grep -Fq "$text" "$log" || return 1
  done
  printf 'Expected failure at its assertion: %s\n' "$case_name"
}

prepare
if [[ $action == prepare ]]; then
  exit 0
fi
[[ $action == cases ]]
mkdir -p probe-logs
plan=ipc::control::tests::account_plan
codex=$plan::shared_codex_home
start=$codex::the_plan_picks_codex_from_the_selected_npm_launchers_catalogue
version=$codex::the_selected_codex_does_not_accept_a_cache_of_the_path_wrappers_version

case "$arm" in
  baseline)
    run_case lib "$start" fail \
      "the plan did not pick the account from the selected Codex launcher's catalogue:" \
      '"model_unsupported"' '"account_model_unavailable"'
    ;;
  candidate)
    result=0
    run_case lib "$start" pass || result=1
    run_case lib "$version" pass || result=1
    run_case lib "$codex::the_codex_catalogue_is_read_when_two_paths_reach_the_same_launcher" pass || result=1
    run_case lib "$codex::the_path_catalogue_does_not_prove_a_different_codex_with_the_same_name" pass || result=1
    run_case lib "$plan::client_prompts::the_version_is_of_the_codex_that_a_start_takes" pass || result=1
    run_case lib "$codex::the_automatic_account_preview_leaves_a_cold_codex_catalogue_pending" pass || result=1
    run_case conformance accounts_registry::codex_catalogue_is_available_after_restart_without_account_detection pass || result=1
    run_case conformance accounts_registry::profile_recovery_ipc::only_negotiated_passive_reads_observe_cache_changes_without_starting_codex pass || result=1
    exit "$result"
    ;;
  path-version)
    run_case lib "$version" fail \
      "assertion \`left == right\` failed:" '"source":"vendor_cache"' 'right: "unsupported"'
    ;;
esac
