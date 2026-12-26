#!/usr/bin/env bash
set -euo pipefail

module=ipc::control::tests::project_branches::
trap 'git restore -- crates/ade-core/src/git/project_branches.rs crates/ade-core/src/git/runner.rs crates/ade-core/src/tasks/policy.rs crates/ade-core/src/ipc/mod.rs' EXIT
node .github/probe-844-mutate.mjs core

red() {
  local mutation=$1 name="$module$2"
  local log="$RUNNER_TEMP/$mutation.log"
  echo "::group::Remove $mutation, require $name to fail"
  if ADE_844_MUTATION="$mutation" cargo test --locked -p ade-core --features test-loopback,sandbox \
    --lib "$name" -- --exact 2>&1 | tee "$log"; then
    echo "The mutated case passed"
    return 1
  fi
  grep -F "test $name ... FAILED" "$log" || return 1
  grep -F 'panicked at crates/ade-core/src/ipc/control/tests/project_branches.rs:' "$log" || return 1
  echo "::endgroup::"
}

status=0
red remote-identity duplicate_remote_branches_fetch_one_ref || status=1
red target-remote the_target_round_trips_with_its_remote || status=1
red full-search branch_search_reaches_long_names_beyond_the_first_two_hundred || status=1
red remote-deadline a_silent_remote_does_not_hide_local_refs_or_a_remote_that_answered || status=1
red offline-rows an_offline_project_keeps_its_local_and_tracking_branches || status=1
red noninteractive git_uses_the_configured_ssh_command_without_password_prompts || status=1
red detached-rows a_detached_checkout_lists_local_branches || status=1
red no-remote-rows a_checkout_without_remotes_lists_local_branches || status=1
red fetch-result failed_preparation_leaves_the_old_target_and_creates_no_tracking_ref || status=1
red phone-grants branch_catalogue_requires_hello_and_phone_fetch_requires_policy_write || status=1
red complete-evidence preparation_needs_a_complete_answer_to_say_a_remote_branch_is_gone || status=1
exit "$status"
