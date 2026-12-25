#!/usr/bin/env bash
# Probe for ADE-829, on its own branch only: one case of 816, with and without the mend of its race,
# "core library tasks, loopback".
set -uo pipefail

build() {
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run \
  --message-format=json-render-diagnostics |
  node -e 'let out = "";
    process.stdin.on("data", (d) => (out += d)).on("end", () => {
      for (const line of out.split("\n").filter(Boolean)) {
        const { executable, profile } = JSON.parse(line);
        if (executable && profile?.test) console.log(executable);
      }
    });'
}
export out
out=$(mktemp -d)
new=$(build)
[[ -x $new ]] || { echo "no test binary: $new"; exit 1; }
cp "$new" "$out/new"
git apply -R scripts/ci/probe-ade-829.patch || exit 1
old=$(build)
[[ -x $old ]] || { echo "no test binary: $old"; exit 1; }
cp "$old" "$out/old"
git apply scripts/ci/probe-ade-829.patch || exit 1
cd crates/ade-core

case=a_move_cut_short_by_the_end_of_the_core_is_told_at_the_next_start
export name
name=$("$out/new" "$case" --list 2>/dev/null | sed -n 's/: test$//p')
[[ $name == *"::$case" ]] || { echo "no case: $name"; exit 1; }

one() {
  local build=$1 run=$2 log status
  log=$out/$build.$run.log
  "$out/$build" "$name" --exact --nocapture > "$log" 2>&1
  status=$?
  {
    echo "=== $build run $run: exit $status"
    if ((status)); then
      grep -a -A4 "panicked" "$log" | head -12
    fi
  } > "$log.short"
}
export -f one

load=()
for _ in $(seq "$(nproc)"); do
  yes > /dev/null &
  load+=($!)
done
for build in old new; do
  seq 50 | xargs -P 4 -I{} bash -c "one $build {}"
done
kill "${load[@]}"

for build in old new; do
  echo "$build: $(grep -l "exit 0$" "$out/$build".*.short | wc -l) of 50 green"
  cat "$out/$build".*.short | grep -v ": exit 0$" | head -60
done
! grep -q "exit [1-9]" "$out"/new.*.short
