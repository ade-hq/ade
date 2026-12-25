#!/usr/bin/env bash
# Probe (ADE-750), never merged. Four roles after a restart of the core, with the mend. Each case is
# a process of its own, four at most beside each other. A case that is red is printed whole.
set -uo pipefail
out=$RUNNER_TEMP/probe
case=ipc::control::tests::account_plan::standing::probe_750::four_roles_after_a_restart
mkdir -p "$out"
bin=$(cargo test --locked -p ade-core --features sandbox --lib --no-run --message-format=json |
  jq -r 'select(.executable != null and (.target.name | test("^ade[-_]core$")) and (.target.kind | index("lib")) and .profile.test) | .executable' | tail -1)
[ -x "$bin" ] || { echo "PROBE750 no test program"; exit 1; }

one() { # <round> <the case for PROBE750>
  local round=$1 log
  shift
  log="$out/$1-$round.log"
  PROBE750="$*" timeout 1200 "$bin" --ignored --exact "$case" --nocapture > "$log" 2>&1
  echo "PROBE750 exit $?" >> "$log"
}
export -f one
export out case bin
tell() { # <log>
  local name
  name=$(basename "$1" .log)
  if grep -q "^test result: ok. 1 passed" "$1"; then
    grep -a "PROBE750" "$1" | sed "s/^PROBE750/PROBE750 $name:/"
  else
    echo "PROBE750 $name: RED, whole:"
    cat "$1"
  fi
}

cd crates/ade-core || exit 1
# name question_ms status_ms undated line copy_ms earlier twice until_s
old=600000
quick="S0.1 100 100 0 0 $old 0 0 60"
SECONDS=0
one alone $quick
tell "$out/S0.1-alone.log"
grep -q "RESULT 4 of 4 up" "$out/S0.1-alone.log" || { echo "PROBE750 the control is red"; exit 1; }
for name in "E2a 100 100 0 0 20000 0 0 150" "E2a-line 100 100 0 1 20000 0 0 150" \
  "E2b 100 100 1 0 $old 0 0 240" "E2b-line 100 100 1 1 $old 0 0 240" \
  "S14 14000 100 0 0 $old 0 0 150" "S16 16000 100 0 0 $old 0 0 180" \
  "C14 14000 14000 0 0 $old 0 0 240" "C16 16000 16000 0 0 $old 0 0 240"; do
  for round in 1 2 3; do echo "$round $name"; done
done > "$out/list"
# shellcheck disable=SC2016
xargs -P 4 -L 1 bash -c 'one "$@"' _ < "$out/list"
while read -r round name _; do tell "$out/$name-$round.log"; done < "$out/list"
echo "PROBE750 end: $(wc -l < "$out/list") runs in ${SECONDS}s, $(cat "$out"/*.log | grep -c '^test result: ok. 1 passed') green with the control"
