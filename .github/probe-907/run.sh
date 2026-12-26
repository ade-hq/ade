#!/usr/bin/env bash
# Thirty openings of each kind, alone or beside other cases, with the machine watched meanwhile.
set -uo pipefail
mkdir -p out
OUT="$PWD/out"
flags=(); [[ $SCENE == release ]] && flags=(--release)
cargo test --locked -p ade-core --lib --features sandbox "${flags[@]}" --no-run --message-format=json > "$OUT/build.json" || exit 1
BIN=$(jq -r 'select(.executable != null and .target.name == "ade_core") | .executable' "$OUT/build.json" | tail -1 | tr -d '\r')
rm "$OUT/build.json"
[[ $RUNNER_OS == Windows ]] && { OUT=$(cygpath -m "$OUT"); BIN=$(cygpath -u "$BIN"); }
test -x "$BIN" || exit 1
tables="$PWD/.github/probe-907/table.mjs"
cd crates/ade-core

folder=${TMPDIR:-/tmp}
if [[ $RUNNER_OS == Windows ]]; then
  folder=$(cygpath -m "$TEMP")
  [[ -d /d/ && $folder != [Dd]:* ]] && mkdir -p /d/canary && folder="$folder;D:/canary"
  powershell -NoProfile -Command '
    Get-CimInstance Win32_Processor | Select-Object Name, NumberOfLogicalProcessors | Format-List
    Get-Volume | Format-Table -AutoSize | Out-String -Width 200
    Get-PhysicalDisk | Format-Table FriendlyName, MediaType, Size -AutoSize | Out-String -Width 200
    Get-MpComputerStatus | Select-Object AMRunningMode, RealTimeProtectionEnabled, BehaviorMonitorEnabled, OnAccessProtectionEnabled | Format-List
    Get-MpPreference | Select-Object ExclusionPath, DisableRealtimeMonitoring | Format-List' > "$OUT/machine.txt" 2>&1
  cat > "$OUT/counters.txt" <<'C'
\Processor(_Total)\% Processor Time
\System\Processor Queue Length
\PhysicalDisk(_Total)\Current Disk Queue Length
\PhysicalDisk(_Total)\Avg. Disk sec/Write
\PhysicalDisk(_Total)\Avg. Disk sec/Read
\PhysicalDisk(_Total)\Disk Writes/sec
\PhysicalDisk(_Total)\Disk Bytes/sec
\Memory\Available MBytes
C
  printf '%s\n' '\Process(*)\IO Data Bytes/sec' '\Process(*)\% Processor Time' > "$OUT/processes.txt"
  typeperf -cf "$(cygpath -w "$OUT/counters.txt")" -si 1 -f CSV -o "$(cygpath -w "$OUT/counters.csv")" -y > /dev/null 2>&1 & watch1=$!
  typeperf -cf "$(cygpath -w "$OUT/processes.txt")" -si 5 -f CSV -o "$(cygpath -w "$OUT/processes.csv")" -y > /dev/null 2>&1 & watch2=$!
else
  { nproc; free -m; df -hT "$folder"; lsblk; } > "$OUT/machine.txt" 2>&1
  vmstat -t 1 > "$OUT/vmstat.txt" & watch1=$!
  (while sleep 1; do echo "$(date +%s%3N) $(tr '\n' '|' < /proc/diskstats | tr -s ' ')"; done) > "$OUT/diskstats.txt" & watch2=$!
fi
touch "$OUT/canary-goes-on"
PROBE_CANARY="$OUT/canary-goes-on" PROBE_FOLDERS="$folder" \
  "$BIN" --exact store::database::tests::probe_canary --nocapture > "$OUT/canary.txt" 2>&1 & canary=$!

measure() { # name, rounds
  ADE_OPEN_PROBE="$OUT/$1.jsonl" PROBE_ROUNDS=$2 "$BIN" --exact store::database::tests::probe_openings --nocapture > "$OUT/$1.log" 2>&1
  echo "$1: exit $? at $(date -u +%T)"; grep PROBE "$OUT/$1.log" | sort | uniq -c
}
# The same machine alone, to set the rest against.
measure before 5
case $SCENE in
  alone | release) measure alone 30 ;;
  v27-v28)
    touch "$OUT/go"
    (while [[ -f $OUT/go ]]; do
      "$BIN" profile_history_preserves_v27 profile_history_preserves_v28; done) > "$OUT/load.log" 2>&1 & load=$!
    measure beside 30
    rm "$OUT/go"; wait "$load"
    grep '^test result' "$OUT/load.log" ;;
  account-plan)
    # Every core these cases start writes its own opening. At least one whole pass, at the usual
    # number of threads.
    touch "$OUT/go"
    (while :; do
      ADE_OPEN_PROBE="$OUT/cores.jsonl" "$BIN" ipc::control::tests::account_plan::
      echo "pass ended at $(date -u +%T)"
      [[ -f $OUT/go ]] || break; done) > "$OUT/load.log" 2>&1 & load=$!
    sleep 20
    measure beside 30
    rm "$OUT/go"; wait "$load"
    grep -E '^test result|^pass ended|FAILED$|not ready' "$OUT/load.log" | cut -c1-300 ;;
esac
rm -f "$OUT/canary-goes-on"; wait "$canary"
kill "$watch1" "$watch2" 2> /dev/null
[[ $RUNNER_OS == Windows ]] && taskkill //F //IM typeperf.exe > /dev/null 2>&1
cat "$OUT/machine.txt"
node "$tables" "$OUT"
exit 0
