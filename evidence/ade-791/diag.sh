# The dead-server case, three at a time as the whole suite loads the machine, until one fails.
set -uo pipefail
name=a_dead_move_target_leaves_the_source_and_resume_keeps_its_server_session
mkdir -p receipts
rm -f /tmp/ade791-events.log
rounds=2
[[ $ADE_OPENCODE_VERSION == 2.4.1 ]] && rounds=8
for round in $(seq 1 $rounds); do
  pids=()
  for k in 1 2 3; do
    "$CASES" --ignored --nocapture --exact "$name" > "receipts/run-$round-$k.log" 2>&1 &
    pids+=($!)
  done
  failed=()
  for k in 1 2 3; do
    wait "${pids[$((k - 1))]}" || failed+=("$k")
  done
  cp /tmp/ade791-events.log receipts/events.log 2>/dev/null || true
  echo "== round $round, failed: ${failed[*]:-none}"
  if ((${#failed[@]})); then
    for k in "${failed[@]}"; do
      log="receipts/run-$round-$k.log"
      grep -m3 -A2 'panicked at' "$log" | cut -c1-600
      echo "== screens of run $round-$k"
      awk '/^DIAG/ || /^screen of/{show=1} /^\{/{show=0} show' "$log" | cut -c1-200
      session=$(grep -m1 -o '"id": "ses_[A-Za-z0-9]*' "$log" | grep -o 'ses_.*')
      echo "== events of $session"
      grep -F "$session" receipts/events.log | grep -v '"session\.\(text\|reasoning\)\.delta"' | cut -c1-500
    done
    exit 1
  fi
done
