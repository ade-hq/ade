#!/usr/bin/env bash
set -euo pipefail

module=ipc::control::tests::project_branches::
trap 'git restore -- crates/ade-core/src/git/project_branches.rs crates/ade-core/src/git/runner.rs crates/ade-core/src/ipc/dispatch.rs' EXIT
node .github/probe-844-review-core.mjs

red() {
  local mutation=$1 name=$2 evidence=$3
  local log="$RUNNER_TEMP/$mutation.log"
  echo "::group::Remove $mutation, require $name to fail"
  if ADE_844_MUTATION="$mutation" cargo test --locked -p ade-core --features test-loopback,sandbox     --lib "$name" -- --exact 2>&1 | tee "$log"; then
    echo "The mutated case passed"
    return 1
  fi
  grep -F "test $name ... FAILED" "$log" || return 1
  grep -F "$evidence" "$log" || return 1
  echo "::endgroup::"
}

status=0
gone="${module}a_complete_remote_answer_retires_only_the_gone_tracking_branches"
red partial-gone "$gone" 'partial answer retains origin/' || status=1
red keep-gone "$gone" "complete answer hides stale remote branches" || status=1
red saved-gone "$gone" 'the saved remote target stays listed as gone' || status=1
red commit-order "$gone" 'local-older' || status=1
red local-gone "$gone" 'right: "gone"' || status=1
red reopen-refresh "${module}a_silent_remote_does_not_hide_local_refs_or_a_remote_that_answered" 'a completed refresh is kept' || status=1
red inherited-askpass "${module}listing_and_fetching_remove_inherited_askpass_programs" 'neither listing nor fetching prompts' || status=1
red live-event "${module}a_remote_answer_reaches_only_the_subscribed_window_with_branch_capability" 'the subscribed window receives the first branch refresh event' || status=1
red symbolic-ref "${module}real_git_lists_and_fetches_one_branch_from_a_detached_checkout" 'symbolic refs are excluded' || status=1
red reason 'git::project_branches::tests::branch_fetch_classifies_git_and_ssh_refusals' 'Connection timed out' || status=1
red read-only-prepare "${module}branch_catalogue_requires_hello_and_phone_fetch_requires_policy_write" 'right: "permission_denied"' || status=1
red old-prepare "${module}branch_catalogue_requires_hello_and_phone_fetch_requires_policy_write" 'right: "unknown_op"' || status=1
exit "$status"
