#!/usr/bin/env bash
# Records every scenario of agy_record.py with one version, all at once, each in its own home.
# Called in a network namespace that holds only the loopback.
set -euo pipefail
scratch=$1 version=$2
record=$(dirname "$(readlink -f "$0")")/agy_record.py
agy=$scratch/agy/$version/antigravity
mkdir "$scratch/out" "$scratch/version-home"
said=$(HOME=$scratch/version-home AGY_CLI_DISABLE_AUTO_UPDATE=true timeout 30 "$agy" --version)
[[ $said == "$version" ]] || { echo "SETUP: $version says $said"; exit 1; }
pids=()
for scenario in plain tool_approval clear cancel thinking unknown_resume auth_401 quota_429; do
  timeout 420 python3 -I -u "$record" run "$agy" "$scratch" "$scenario" > "$scratch/out/$scenario.txt" 2>&1 &
  pids+=("$!")
done
failed=0
for pid in "${pids[@]}"; do wait "$pid" || failed=1; done
tail -n 5 "$scratch"/out/*.txt
[[ $failed == 0 ]]
python3 -I "$record" join "$scratch"
