#!/usr/bin/env bash
# Thirty openings of each kind, alone or beside other cases, with the machine watched meanwhile.
set -uo pipefail
mkdir -p out
OUT="$PWD/out"
flags=(); [[ $SCENE == release ]] && flags=(--release)
target=(--lib) name=ade_core; [[ $SCENE == claude-adapter ]] && target=(--test claude_adapter) name=claude_adapter
cargo test --locked -p ade-core "${target[@]}" --features sandbox "${flags[@]}" --no-run --message-format=json > "$OUT/build.json" || exit 1
BIN=$(jq -r 'select(.executable != null and .target.name == "'$name'") | .executable' "$OUT/build.json" | tail -1 | tr -d '\r')
rm "$OUT/build.json"
[[ $RUNNER_OS == Windows ]] && { OUT=$(cygpath -m "$OUT"); BIN=$(cygpath -u "$BIN"); }
test -x "$BIN" || exit 1
tables="$PWD/.github/probe-907/table.mjs"
cd crates/ade-core

folder=${TMPDIR:-/tmp}
if [[ $RUNNER_OS == Windows ]]; then
  folder=$(cygpath -m "$TEMP")
  mkdir -p /c/canary /d/canary
  folder="C:/canary;D:/canary"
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
\LogicalDisk(C:)\Disk Write Bytes/sec
\LogicalDisk(D:)\Disk Write Bytes/sec
\LogicalDisk(C:)\Disk Writes/sec
\LogicalDisk(D:)\Disk Writes/sec
C
  printf '%s\n' '\Process(*)\IO Data Bytes/sec' '\Process(*)\% Processor Time' > "$OUT/processes.txt"
  typeperf -cf "$(cygpath -w "$OUT/counters.txt")" -si 1 -f CSV -o "$(cygpath -w "$OUT/counters.csv")" -y > /dev/null 2>&1 & watch1=$!
  typeperf -cf "$(cygpath -w "$OUT/processes.txt")" -si 5 -f CSV -o "$(cygpath -w "$OUT/processes.csv")" -y > /dev/null 2>&1 & watch2=$!
else
  { nproc; free -m; df -hT "$folder"; lsblk; } > "$OUT/machine.txt" 2>&1
  vmstat -t 1 > "$OUT/vmstat.txt" & watch1=$!
  (while sleep 1; do echo "$(date +%s%3N) $(tr '\n' '|' < /proc/diskstats | tr -s ' ')"; done) > "$OUT/diskstats.txt" & watch2=$!
fi
touch "$OUT/started"
touch "$OUT/canary-goes-on"
PROBE_CANARY="$OUT/canary-goes-on" PROBE_FOLDERS="$folder" \
  "$BIN" --exact store::database::tests::probe_canary --nocapture > "$OUT/canary.txt" 2>&1 & canary=$!

measure() { # name, rounds
  ADE_OPEN_PROBE="$OUT/$1.jsonl" PROBE_ROUNDS=$2 "$BIN" --exact store::database::tests::probe_openings --nocapture > "$OUT/$1.log" 2>&1
  echo "$1: exit $? at $(date -u +%T)"; grep PROBE "$OUT/$1.log" | sort | uniq -c
}
# The same machine alone, to set the rest against.
[[ $SCENE == claude-adapter ]] || measure before 5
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
  claude-adapter)
    # Four passes with the files on each drive, by turns, on one machine.
    for round in 1 2 3 4; do
      for drive in d c; do
        mkdir -p "/$drive/t$round"
        at=$(date -u +%T); log="$OUT/$drive-$round.log"
        TEMP="${drive^}:\\t$round" TMP="${drive^}:\\t$round" ADE_OPEN_PROBE="$OUT/$drive.jsonl" "$BIN" > "$log" 2>&1
        echo "drive $drive round $round from $at to $(date -u +%T): exit $?, $(grep '^test result' "$log")"
        grep -E 'FAILED$|not ready|Elapsed' "$log" | cut -c1-300
      done
    done ;;
esac
rm -f "$OUT/canary-goes-on"; wait "$canary"
kill "$watch1" "$watch2" 2> /dev/null
[[ $RUNNER_OS == Windows ]] && taskkill //F //IM typeperf.exe > /dev/null 2>&1
# What was written on C meanwhile, by folder. Four levels name the owner without the whole tree.
if [[ $RUNNER_OS == Windows ]]; then
  timeout 240 find /c/Users /c/ProgramData /c/Windows/Temp /c/Windows/System32/config /c/Windows/Prefetch \
    -newer "$OUT/started" -type f -printf '%s %p\n' 2> /dev/null > "$OUT/written-on-c.txt"
  echo "--- files on C written since the start, KB and number by folder"
  awk '{size = $1; sub(/^[0-9]+ /, ""); n = split($0, part, "/"); key = ""
        for (i = 2; i < n && i <= 8; i++) key = key "/" part[i]
        kb[key] += size / 1024; count[key]++}
       END {for (key in kb) printf "%d %d %s\n", kb[key], count[key], key}' "$OUT/written-on-c.txt" | sort -rn | head -40
fi
cat "$OUT/machine.txt"
node "$tables" "$OUT"
exit 0
