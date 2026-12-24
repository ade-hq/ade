#!/usr/bin/env bash
# PROBE ADE-614, never merged: the four repaired cases twenty times in a row, each round a
# process of its own, and the first red ends it.
set -euo pipefail
features=$1
for round in $(seq 20); do
  echo "PROBE ADE-614 round $round of 20 ($features)"
  cargo test --locked -p ade-core --features "$features" --lib -- --nocapture \
    a_window_used_up_again_is_read_once \
    an_inbox_answer_that_is_not_written \
    engine_install_from_a_model_can_be_cancelled_and_retried \
    a_repository_of_its_own_in_a_build_folder
done
echo "PROBE ADE-614: 20 rounds green ($features)"
