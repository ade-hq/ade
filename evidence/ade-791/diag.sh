# The dead-server case, repeated, until one run fails; its events and screens are printed.
set -uo pipefail
name=a_dead_move_target_leaves_the_source_and_resume_keeps_its_server_session
mkdir -p receipts
for i in 1 2 3 4 5 6; do
  rm -f /tmp/ade791-events.log
  status=0
  "$CASES" --ignored --nocapture --exact "$name" > "receipts/run-$i.log" 2>&1 || status=$?
  cp /tmp/ade791-events.log "receipts/events-$i.log" 2>/dev/null || true
  echo "== run $i status $status"
  if [[ $status != 0 ]]; then
    grep -m3 -A2 'panicked at' "receipts/run-$i.log" | cut -c1-600
    echo "== screens"
    awk '/^DIAG/{on=1} on; /^DIAG end/{on=0}' "receipts/run-$i.log" |
      awk '/^DIAG/ || /^screen of/{show=1} /^\{/{show=0} show' | cut -c1-200
    echo "== events"
    grep -v '"session\.\(text\|reasoning\)\.delta"' "receipts/events-$i.log" | cut -c1-700
    exit 1
  fi
done
