#!/usr/bin/env bash
set -euo pipefail

step=$1
arm=$2
case "$arm" in
  *-native) features=sandbox ;;
  *-loopback) features=test-loopback,sandbox ;;
  *) exit 2 ;;
esac

node scripts/check-public.mjs
bun install --frozen-lockfile
bun run build

args=(--locked -p ade-core --features "$features")
if [[ $step == compile ]]; then
  cargo clippy "${args[@]}" --tests -- -D warnings
  exit
fi

[[ $step == cases ]]
out=artifacts/ade-1088-joined-core
mkdir -p "$out"
log="$out/core.log"
set +e
cargo test "${args[@]}" --no-fail-fast 2>&1 | tee -i "$log"
code=${PIPESTATUS[0]}
set -e

if [[ $arm == windows-* ]]; then
  node --input-type=module - "$log" "$code" <<'JS'
import fs from 'node:fs';
import { LIST, parts, readList } from './scripts/ci/windows-tests.mjs';
const [log, code] = process.argv.slice(2);
const result = parts[1].read({ log: fs.readFileSync(log, 'utf8'), exit: Number(code) });
const { known, flaky } = readList(fs.readFileSync(LIST, 'utf8'));
const unexpected = result.failures.filter((name) => !known.has(name) && !flaky.has(name));
console.log(`${result.passed} passed; ${result.failures.length} failed; ${unexpected.length} new`);
for (const problem of result.problems) console.log(problem);
for (const name of unexpected) console.log(`New failure: ${name}`);
if (result.problems.length || unexpected.length) process.exitCode = 1;
JS
else
  exit "$code"
fi
