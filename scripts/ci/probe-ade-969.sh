#!/usr/bin/env bash
# Probe for ADE-969, on its own branch only.
set -uo pipefail
failed=0
run() {
  echo "=== $*"
  cargo test --locked -p ade-core "$@" > run.log 2>&1
  local status=$?
  echo "exit $status"
  grep -aE "^test result|^test .*(FAILED|paid_sign_in|a_key|key_pays)" run.log
  if ((status)); then
    if grep -q '^error' run.log; then grep -aA14 '^error' run.log | head -200; fi
    sed -n '/^failures:/,$p' run.log | grep -aE "^---- |panicked at|assertion |left|right|waiting for|error|^    |code" | cut -c1-600 | head -260
    failed=1
  fi
}
# The old case of ADE-835 with its six ways of signing in: every line it prints, and the whole panic.
rounds() {
  for round in 1 2 3; do
    echo "=== round $round"
    cargo test --locked -p ade-core --features sandbox --lib -- --nocapture --test-threads=1 \
      a_new_core_starts_no_key_by_the_time > run.log 2>&1
    echo "exit $?"
    grep -q '^error' run.log && grep -aA14 '^error' run.log | head -60
    grep -aE "ran:|^test result" run.log | cut -c1-700
    grep -aA12 "panicked at" run.log | cut -c1-2500
  done
}
T=crates/ade-core/src/ipc/control/tests/account_plan
# Product files as this commit has them, under the cases of the head.
product_of() {
  local file
  for file in $(git diff --name-only "$1" HEAD -- crates/ade-core/src | grep -vE '/tests/|/tests\.rs'); do
    if git cat-file -e "$1:$file" 2>/dev/null; then git checkout -q "$1" -- "$file" || exit 1; fi
  done
}
# What becomes of a token on each road that nobody presses. It prints and judges nothing.
roads() {
  cat scripts/ci/token-limit_move.txt >> $T/standing/limit_move.rs
  cat scripts/ci/token-restart.txt >> $T/standing/restart.rs
  cat scripts/ci/token-paid_sign_in.txt >> $T/paid_sign_in.rs
  cargo test --locked -p ade-core --features sandbox --lib --no-fail-fast -- --nocapture --test-threads=1 \
    token_road the_plan_names_no_account a_new_core_starts_no_key_by_the_time a_key_is_no_way_back_by_the_time \
    > run.log 2>&1
  echo "exit $?"
  grep -q '^error' run.log && grep -aA14 '^error' run.log | head -120
  grep -aoE "ROAD .*" run.log | cut -c1-600
  grep -aE "^test result|^test .*\.\.\.|panicked at" run.log | cut -c1-300
  grep -aA8 "panicked at" run.log | cut -c1-700 | head -60
}
case $PART in
mend)
  new="a_reset_sends_an_agent_on_where_a_token_is_stored a_reset_writes_the_line_to_a_dialogue_where_a_token_is_stored an_automatic_move_takes_nobody_to_an_account_with_a_token the_page_of_the_plan_shows"
  for round in 1 2 3; do run --features sandbox --lib -- $new paid_sign_in key_pays; done
  cargo clippy --locked --workspace --all-targets -- -D warnings || failed=1
  cargo clippy --locked -p ade-core --all-targets --features test-loopback,sandbox -- -D warnings || failed=1
  head=$failed
  echo "=== RED 1: the page, on the head before the review"
  product_of 3c118277353b195deea042fa3228228e5de065dd
  run --features sandbox --lib -- the_page_of_the_plan_shows
  git checkout -q HEAD -- crates
  echo "=== RED 2: a token taken for a key"
  sed -i 's/=> Payer::Token,$/=> Payer::Key,/' crates/ade-core/src/wire/accounts.rs
  git diff --stat
  run --features sandbox --lib -- $new
  git checkout -q HEAD -- crates
  echo "=== RED 3: a move takes an account with a token"
  sed -i 's/SignInState::SignedIn if live.method.as_deref() == Some(method) => {}/SignInState::SignedIn if [Some(method), Some("oauth_token")].contains(\&live.method.as_deref()) => {}/' \
    crates/ade-core/src/accounts/moves.rs
  git diff --stat
  run --features sandbox --lib -- an_automatic_move_takes_nobody_to_an_account_with_a_token
  git checkout -q HEAD -- crates
  echo "the head by itself: $head"
  failed=$head
  ;;
roads_head) roads ;;
roads_main) product_of 7d3466f6343ac44b7504b7973346231c6ac5bb36; roads ;;
review_head)
  for round in 1 2 3; do run --features sandbox --lib -- paid_sign_in key_pays; done
  ;;
review_red)
  # The two new cases on the head before this commit.
  product_of 3c118277353b195deea042fa3228228e5de065dd
  run --features sandbox --lib -- a_start_by_name_where_a_key_pays_keeps the_page_of_the_plan_shows
  git checkout -q HEAD -- crates
  # One paid method of each client, not the first, taken for a plan: each has to be seen by itself.
  sed -i 's/^            Some("none") => Payer::Plan,$/            Some("none" | "amazonBedrock" | "third_party") => Payer::Plan,/' \
    crates/ade-core/src/wire/accounts.rs
  git diff --stat
  run --features sandbox --lib -- a_reset_sends_no_agent_on a_reset_sends_no_codex_agent_on
  failed=0
  ;;
old_part_one) git checkout -q 1c0925e00baa8bd58f920ca95e168b528c6904be -- crates && rounds ;;
old_before_words) git checkout -q c127d606c5dda2a99ba7d6cd37946f36e7807d7c -- crates && rounds ;;
old_head) rounds ;;
library) run --features sandbox --lib -- account_plan:: ;;
stores) run --features sandbox --lib -- store:: usage:: pick:: accounts:: wire:: ipc::tests introduction:: --skip account_plan:: ;;
rest)
  run --features sandbox --lib -- --skip account_plan:: --skip store:: --skip usage:: --skip pick:: \
    --skip accounts:: --skip wire:: --skip ipc::tests --skip introduction::
  ;;
files)
  names=()
  for file in crates/ade-core/tests/*.rs; do names+=(--test "$(basename "$file" .rs)"); done
  run --features test-loopback,sandbox --no-fail-fast "${names[@]}"
  ;;
clippy)
  cargo clippy --locked --workspace --all-targets -- -D warnings || failed=1
  cargo clippy --locked -p ade-core --all-targets --features test-loopback,sandbox -- -D warnings || failed=1
  ;;
unit) bun run test:ui || failed=1 ;;
browser)
  bash scripts/browser-e2e.sh --retries=0 --reporter=list --project=chromium ui/e2e/self-restart.spec.ts || failed=1
  ;;
red | red_first | red_memory)
  if [[ $PART == red_first ]]; then BEFORE=98f84420c; fi
  if [[ $PART == red_memory ]]; then BEFORE=e6a2122039ce03b2235ef8079c86dc489ad02de4; fi
  # The cases on the product as main has it: each has to fail as a test, not as a build.
  files=$(git diff --name-only "$BEFORE" HEAD -- crates/ade-core/src ui/src | grep -vE '/tests/|/tests\.rs|\.test\.ts')
  echo "$files"
  for file in $files; do
    if git cat-file -e "$BEFORE:$file" 2>/dev/null; then git checkout -q "$BEFORE" -- "$file" || exit 1; fi
  done
  if [[ $PART == red_memory ]]; then
    run --features sandbox --lib -- a_key_that_the_client_named_on_one_road unreadable_limits_leave_the_word
    exit 0
  fi
  if [[ $PART == red_first ]]; then
    run --features sandbox --lib -- a_restart_asks_for_the_limits_first a_folder_without_the_question
    exit 0
  fi
  run --features sandbox --lib -- paid_sign_in a_key_pays projects_settings_choose_a_key signed_in_with_a_key
  bun run test:ui billing-text 2>&1 | tail -60
  failed=0
  ;;
esac
exit "$failed"
