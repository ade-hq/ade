#!/usr/bin/env bash
# One case many times, eight at once, so that the runner is as busy as in the whole suite.
# beside.sh new: the mended scene, 50 rounds, all of them must pass.
# beside.sh old: the scene before, up to 200 rounds or until three fell on the count. It says what it saw.
set -uo pipefail
arm=${1:?new or old}
case $arm in
  new) times=50 enough=0 ;;
  old) times=200 enough=3 ;;
  *) exit 2 ;;
esac
name=ipc::control::tests::account_plan::standing::beside::an_unpressed_resume_goes_to_the_spare_after_the_last_payer_read_turns_on
mkdir -p logs
program=$(cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run --message-format=json 2> logs/build.log |
  jq -r 'select(.reason == "compiler-artifact" and .profile.test and .executable != null and (.target.kind | index("lib"))) | .executable' | tail -n 1)
[[ -x $program ]] || { tail -n 60 logs/build.log; echo "::error::no test program"; exit 1; }
cd crates/ade-core || exit 1
logs=../../logs
ran=0 fell=0 counted=0 after=0
while ((ran < times)) && { ((enough == 0)) || ((counted < enough)); }; do
  batch=()
  for ((slot = 0; slot < 8 && ran < times; slot++)); do
    ran=$((ran + 1))
    batch+=("$ran")
    (
      code=0
      timeout 300 "$program" "$name" --exact --show-output > "$logs/$arm-$ran.log" 2>&1 || code=$?
      echo "$code" > "$logs/$arm-$ran.code"
    ) &
  done
  wait
  for round in "${batch[@]}"; do
    log=$logs/$arm-$round.log
    if ! grep -aqx 'running 1 test' "$log" || ! grep -aq '^test result: ' "$log"; then
      echo "::error::round $round has no end, code $(cat "$logs/$arm-$round.code")"
      tail -n 40 "$log"
      exit 1
    fi
    echo "round $round: code $(cat "$logs/$arm-$round.code"), $(grep -a '^ADE1105 COUNT' "$log")"
    [[ $(cat "$logs/$arm-$round.code") == 0 ]] && continue
    fell=$((fell + 1))
    echo "##### $arm, round $round fell"
    grep -aE '^ADE1105|panicked at|^assertion|^ +(left|right):' "$log" | cut -c1-600
    if grep -aqE '^ADE1105 COUNT ([2-9]|[1-9][0-9])' "$log" && grep -aA3 'panicked at .*beside\.rs' "$log" | grep -aq 'left == right'; then
      counted=$((counted + 1))
      grep -aqE '^ADE1105 COUNT .* after it [1-9]' "$log" && after=$((after + 1))
    fi
  done
done
echo "RESULT $arm: $ran rounds, fell $fell, $counted of them on the count, $after of these with a question after the old agent's exit"
if [[ $arm == new ]]; then
  ((fell == 0))
else
  # A fall by anything but the count is a red of its own.
  ((fell == counted))
fi
