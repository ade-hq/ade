#!/usr/bin/env bash
# Probe for ADE-871, on its own branch only. It ends red when a run of the head is red, and when a
# broken head stays green.
set -uo pipefail

src=crates/ade-core/src
bad=0

build() {
  cargo test --locked -p ade-core --features sandbox --lib --no-run \
    --message-format=json-render-diagnostics > build.json || exit 1
  bin=$(node -e 'const fs = require("fs");
    for (const line of fs.readFileSync("build.json", "utf8").split("\n").filter(Boolean)) {
      const { executable, profile } = JSON.parse(line);
      if (executable && profile?.test) console.log(executable.replaceAll("\\", "/"));
    }')
  [[ -f $bin ]] || { echo "no test binary: $bin"; exit 1; }
}

run() {
  (cd crates/ade-core && "$bin" "$2" > ../../run.log 2>&1)
  local status=$?
  echo "=== $PART $1: exit $status"
  grep -a "^test result" run.log
  grep -a "^test ipc.*\.\.\. " run.log | sed 's/^test .*::account_plan::/  /' | sort
  ((status)) && sed -n '/^failures:/,$p' run.log |
    grep -aE "^---- |panicked at|assertion |left|right|waiting for |choice|generation|^    |^\[" |
    head -150
  if [[ $1 == head-* ]]; then
    ((status)) && bad=1
  else
    ((status)) || bad=1
  fi
  return 0
}

module=account_plan::standing::stopped_work::own_stops::after_a_try::

# Clippy alone, in a job of its own that answers first.
if [[ $PART == check ]]; then
  cargo clippy --locked -p ade-core --features sandbox --all-targets -- -D warnings
  exit
fi

build
run head-module "$module"
for round in $(seq 1 8); do
  run "head-kept-$round" "${module}the_try_kept_for_a_reset"
done

echo "=== $PART: bad=$bad"
exit $bad
