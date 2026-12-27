#!/usr/bin/env bash
# The core cases of a reopened window and of its close (ADE-1004) on the runner's own system.
set -euo pipefail
exec cargo test --locked -p ade-core --features test-loopback,sandbox --no-fail-fast --lib -- \
  unpressed::reopened:: account_plan::window_close:: the_restore_of_the_window_looks \
  the_restored_summary_says store::closing:: a_close_beside_a_silent_client \
  an_answer_after_the_passes an_answer_too_late_for_a_stop an_answer_that_still_reaches_the_store \
  a_question_that_stays_silent a_stop_waits_for_a_question \
  a_late_client_answer_during_an_orderly_stop --nocapture
