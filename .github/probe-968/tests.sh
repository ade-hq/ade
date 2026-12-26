#!/usr/bin/env bash
# Every test program of ade-core but the library's own, to the end, read by name.
# $1: plain or loopback, the two builds of the quick.
set -uo pipefail
mkdir -p out
export OUT="$PWD/out"
case $1 in
  plain) features=sandbox ;;
  loopback) features=test-loopback,sandbox ;;
  *) exit 2 ;;
esac
code=0
# A program that needs the loopback is named only where the build has it, or Cargo refuses them all.
cargo metadata --locked --no-deps --format-version 1 | jq -r --arg build "$1" '.packages[]
  | select(.name == "ade-core") | .targets[] | select(.kind | index("test"))
  | select($build == "loopback" or ((."required-features" // []) | index("test-loopback") | not))
  | "--test=\(.name)"' | tr -d '\r' > "$OUT/programs.txt"
test -s "$OUT/programs.txt" || exit 1
mapfile -t programs < "$OUT/programs.txt"
cargo test --locked -p ade-core --features "$features" --bins "${programs[@]}" --no-fail-fast > "$OUT/tests.log" 2>&1 || code=$?
tr -d '\r' < "$OUT/tests.log" | sed 's/\x1b\[[0-9;]*m//g' > "$OUT/tests.txt"
echo "TESTS $1 exit $code"
echo "FILES of the folder without a program that ran:"
for file in crates/ade-core/tests/*.rs; do
  grep -qF "Running tests/$(basename "$file") " "$OUT/tests.txt" || echo "  $(basename "$file")"
done
echo "PROGRAMS:"
awk '/^ +Running /{name=$2; if (name=="unittests") name=$3} /^test result/{print name": "$0}' "$OUT/tests.txt"
echo "RED:"
grep -E "^test .* \.\.\. FAILED$" "$OUT/tests.txt" | sort
echo "GREEN by name: $(grep -cE '^test .* \.\.\. ok$' "$OUT/tests.txt")"
echo "WINDOW CLOSE:"; grep -E "^test role_tabs::window_close::" "$OUT/tests.txt"
echo "WHY:"
grep -E "^thread '.*panicked at" -A5 "$OUT/tests.txt" | cut -c1-260 | head -120
grep -E "^error" -A8 "$OUT/tests.txt" | head -40
exit $code
