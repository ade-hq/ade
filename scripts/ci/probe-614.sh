#!/usr/bin/env bash
# PROBE ADE-614, never merged: the new order of llama.cpp's view with the gap widened, twenty times.
set -euo pipefail
for round in $(seq 20); do
  echo "PROBE ADE-614 round $round of 20"
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib -- --nocapture --test-threads=1 \
    engine_install_from_a_model_can_be_cancelled_and_retried \
    probe_614_an_installed_engine_is_in_the_same_view
done
echo "PROBE ADE-614: 20 rounds green"
