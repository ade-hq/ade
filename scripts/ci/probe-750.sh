#!/usr/bin/env bash
# Probe (ADE-750), never merged. Four roles after a restart of the core, on the branch of ADE-715 and
# on main. Each case is a process of its own, four at most beside each other. A case that is red is
# printed whole.
set -uo pipefail
main=296fa6e811dc72a3f6c85fc47c41d32e47d6325c
here=$PWD
out=$RUNNER_TEMP/probe
case=ipc::control::tests::account_plan::standing::probe_750::four_roles_after_a_restart
probe=crates/ade-core/src/ipc/control/tests/account_plan/standing
mkdir -p "$out"

git fetch -q --depth 1 origin "$main" && git worktree add -q --detach "$RUNNER_TEMP/main" "$main" || exit 1
cp "$probe/probe_750.rs" "$RUNNER_TEMP/main/$probe/"
# The two bases have the same recovery.rs, so main gets the one with the marks.
cp crates/ade-core/src/pty/lifecycle/roles/recovery.rs "$RUNNER_TEMP/main/crates/ade-core/src/pty/lifecycle/roles/"
sed -i 's/^mod missing_package;$/&\nmod probe_750;/' "$RUNNER_TEMP/main/$probe.rs"
cp -r ui/dist "$RUNNER_TEMP/main/ui/"

# A target folder for each: in a shared one the two programs have the same name.
build() { # <folder> <name>
  (cd "$1" && CARGO_TARGET_DIR="$1/target" cargo test --locked -p ade-core --features sandbox --lib --no-run --message-format=json) |
    jq -r 'select(.executable != null and (.target.name | test("^ade[-_]core$")) and (.target.kind | index("lib")) and .profile.test) | .executable' |
    tail -1 > "$out/$2.bin"
  [ -x "$(cat "$out/$2.bin")" ] || { echo "PROBE750 no test program for $2"; exit 1; }
}
build "$here" 715
build "$RUNNER_TEMP/main" main
[ "$(cat "$out/715.bin")" != "$(cat "$out/main.bin")" ] || { echo "PROBE750 one program for both"; exit 1; }

one() { # <base> <round> <the case for PROBE750>
  local base=$1 round=$2 log
  shift 2
  log="$out/$base-${1}-$round.log"
  PROBE750="$*" timeout 1200 "$(cat "$out/$base.bin")" --ignored --exact "$case" --nocapture > "$log" 2>&1
  echo "PROBE750 exit $?" >> "$log"
}
export -f one
export out case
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
one 715 alone $quick
tell "$out/715-S0.1-alone.log"
grep -q "RESULT 4 of 4 up" "$out/715-S0.1-alone.log" || { echo "PROBE750 the control is red"; exit 1; }

# E2 with a status line, whose numbers the first run did not get into the core. S: the question is
# slow. C: the question and `auth status` are. E1: a client asked for the limits at the start of the
# core still works in the folder.
for name in "E2a-line 100 100 0 1 20000 0 0 150" "E2a-twice-line 100 100 0 1 $old 0 1 150" \
  "E2b-line 100 100 1 1 $old 0 0 240" \
  "S5 5000 100 0 0 $old 0 0 90" "S14 14000 100 0 0 $old 0 0 150" "S16 16000 100 0 0 $old 0 0 180" \
  "C5 5000 5000 0 0 $old 0 0 150" "C14 14000 14000 0 0 $old 0 0 240" "C16 16000 16000 0 0 $old 0 0 240" \
  "E1-5 5000 100 0 0 $old 1 0 90" "E1-14 14000 100 0 0 $old 1 0 150" "$quick"; do
  for base in 715 main; do
    for round in 1 2 3; do echo "$base $round $name"; done
  done
done > "$out/list"
# shellcheck disable=SC2016
xargs -P 4 -L 1 bash -c 'one "$@"' _ < "$out/list"
while read -r base round name _; do tell "$out/$base-$name-$round.log"; done < "$out/list"
echo "PROBE750 end: $(wc -l < "$out/list") runs in ${SECONDS}s, $(cat "$out"/*.log | grep -c '^test result: ok. 1 passed') green with the control"
