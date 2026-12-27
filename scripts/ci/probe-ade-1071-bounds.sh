#!/usr/bin/env bash
set -euo pipefail

case_name=ipc::control::tests::account_plan::standing::stopped_work::no_account::the_limit_tab_follows_a_successor_without_a_retry_date
mode=${1:?Name the subscription mode}
case "$mode" in
  natural) unset ADE_1071_ORDER ;;
  replay) export ADE_1071_ORDER=update-first ;;
  *) exit 2 ;;
esac
export ADE_1071_TRACE=1

mkdir -p ade1071-logs
log="ade1071-logs/$mode.log"
status=0
"$ADE_1071_BINARY" "$case_name" --exact --nocapture >"$log" 2>&1 || status=$?
cat "$log"
grep -Fx 'running 1 test' "$log"
grep -F 'ADE1071 plan save begins at ' "$log"
grep -F 'ADE1071 trace ended at ' "$log"
if [[ "$mode" == replay ]]; then
  grep -F 'ADE1071 replaying update ' "$log"
fi
exit "$status"
