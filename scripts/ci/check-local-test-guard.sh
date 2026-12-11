#!/usr/bin/env bash
# ADE-86: proves the guard that keeps tests off the owner's workstation (scripts/local-test-guard.*).
# A temporary HOME holds the marker file and CI is unset, as on that machine. Each test entry point
# must refuse with the guard's line and exit code 2 (cargo turns a runner's failure into its own
# code, so there the line and a failure stand for it); ADE_ALLOW_LOCAL_MEASURE must let through one
# named script or test file and nothing else. Nothing here starts more than one unit spec, and
# Playwright only lists tests.
#
#   bash scripts/ci/check-local-test-guard.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

home=$(mktemp -d)
out=$(mktemp)
phone_config=.tmp/phone-e2e.json
cleanup() {
  rm -rf -- "$home" "$out"
  [[ ${made_phone_config:-0} != 1 ]] || rm -f -- "$phone_config"
}
trap cleanup EXIT
mkdir -p "$home/.config/ade"
: >"$home/.config/ade/no-local-tests"

failures=0
fail() {
  echo "FAIL: $1" >&2
  sed 's/^/    /' "$out" | tail -n 15 >&2
  failures=$((failures + 1))
}

# run <label> <status: an exit code or "nonzero"> <text the output must hold> <command...>: the
# command runs as on the workstation, with the marker and no CI, and its output goes to $out.
run() {
  local label=$1 want=$2 text=$3 status=0
  shift 3
  env -u CI -u ADE_ALLOW_LOCAL_MEASURE -u ADE_LOCAL_TEST_GUARD_PASSED \
    HOME="$home" CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" \
    "$@" >"$out" 2>&1 || status=$?
  if [[ $want == nonzero ]]; then
    [[ $status -ne 0 ]] || { fail "$label: exit code 0, wanted a failure"; return; }
  elif [[ $status -ne $want ]]; then
    fail "$label: exit code $status, wanted $want"
    return
  fi
  sed -i $'s/\x1b\\[[0-9;]*m//g' "$out"
  grep -qF -- "$text" "$out" || { fail "$label: the output lacks: $text"; return; }
  echo "ok: $label"
}
# The same, with the output also free of a text (a run that must not have started).
run_without() {
  local label=$1 absent=$2
  shift 2
  run "$label" "$@"
  if grep -qF -- "$absent" "$out"; then fail "$label: the output holds: $absent"; fi
}
refused='ade-local-test-guard: refused'
allowed='allowed by ADE_ALLOW_LOCAL_MEASURE='
vitest=(node node_modules/vitest/vitest.mjs run --config ui/vite.config.ts)
playwright=(node node_modules/@playwright/test/cli.js test)

# Vitest.
run "vitest refuses" 2 "$refused" "${vitest[@]}"
run "vitest refuses one file with no escape" 2 "$refused" "${vitest[@]}" ui/src/registry.test.ts
run "vitest refuses another file than the named one" 2 "$refused" \
  env ADE_ALLOW_LOCAL_MEASURE=ui/src/registry.test.ts "${vitest[@]}" ui/src/strings.test.ts
run "vitest refuses two files" 2 "$refused" \
  env ADE_ALLOW_LOCAL_MEASURE=ui/src/registry.test.ts "${vitest[@]}" ui/src/registry.test.ts ui/src/strings.test.ts
run_without "vitest runs only the named file" "strings.test.ts" 0 "1 passed (1)" \
  env ADE_ALLOW_LOCAL_MEASURE=ui/src/registry.test.ts "${vitest[@]}" ui/src/registry.test.ts
grep -qF -- "$allowed" "$out" || fail "vitest runs only the named file: the log line is missing"

# Vitest and Playwright from the repository root, with no config option: the root configs guard too.
vitest_root=(node node_modules/vitest/vitest.mjs run)
run "vitest from the root refuses" 2 "$refused" "${vitest_root[@]}" ui/src/registry.test.ts
run "vitest from the root refuses with no file" 2 "$refused" "${vitest_root[@]}"
run_without "vitest from the root runs only the named file" "strings.test.ts" 0 "1 passed (1)" \
  env ADE_ALLOW_LOCAL_MEASURE=ui/src/registry.test.ts "${vitest_root[@]}" ui/src/registry.test.ts

# Playwright, both configs, through the CLI and through the script that wraps it.
run "playwright refuses" 2 "$refused" "${playwright[@]}" --config ui/playwright.config.ts
run "playwright refuses one file with no escape" 2 "$refused" "${playwright[@]}" --config ui/playwright.config.ts --list ui/e2e/projects.spec.ts
run "playwright refuses from the root with no config option" 2 "$refused" "${playwright[@]}" ui/e2e/projects.spec.ts
run "playwright refuses from the root with no file" 2 "$refused" "${playwright[@]}"
run_without "playwright from the root lists only the named file" "roles.spec.ts" 0 "projects.spec.ts" \
  env ADE_ALLOW_LOCAL_MEASURE=ui/e2e/projects.spec.ts "${playwright[@]}" --list ui/e2e/projects.spec.ts
run "playwright refuses another file than the named one" 2 "$refused" \
  env ADE_ALLOW_LOCAL_MEASURE=ui/e2e/projects.spec.ts "${playwright[@]}" --config ui/playwright.config.ts --list ui/e2e/roles.spec.ts
run "playwright refuses two files" 2 "$refused" \
  env ADE_ALLOW_LOCAL_MEASURE=ui/e2e/projects.spec.ts "${playwright[@]}" --config ui/playwright.config.ts --list ui/e2e/projects.spec.ts ui/e2e/roles.spec.ts
run_without "playwright lists only the named file" "roles.spec.ts" 0 "projects.spec.ts" \
  env ADE_ALLOW_LOCAL_MEASURE=ui/e2e/projects.spec.ts "${playwright[@]}" --config ui/playwright.config.ts --list ui/e2e/projects.spec.ts
grep -qF -- "$allowed" "$out" || fail "playwright lists only the named file: the log line is missing"

mkdir -p .tmp
if [[ ! -e $phone_config ]]; then
  echo '{"origin":"http://127.0.0.1:1"}' >"$phone_config"
  made_phone_config=1
fi
run "phone playwright config refuses" 2 "$refused" "${playwright[@]}" --config ui/playwright.phone.config.ts
run "phone playwright config lists only the named file" 0 "connection.spec.ts" \
  env ADE_ALLOW_LOCAL_MEASURE=ui/e2e-phone/connection.spec.ts "${playwright[@]}" --config ui/playwright.phone.config.ts --list ui/e2e-phone/connection.spec.ts

# The four e2e scripts stop at their top, and the escape names exactly one of them.
for script in browser-e2e desktop-smoke desktop-e2e phone-e2e; do
  run "scripts/$script.sh refuses" 2 "$refused" bash "scripts/$script.sh"
  run "scripts/$script.sh refuses when another script is named" 2 "$refused" \
    env ADE_ALLOW_LOCAL_MEASURE=scripts/not-this-one.sh bash "scripts/$script.sh"
  run "scripts/$script.sh passes the guard when named" 0 "$allowed" \
    env ADE_ALLOW_LOCAL_MEASURE="scripts/$script.sh" bash scripts/local-test-guard.sh --script "scripts/$script.sh"
done
# A named script's own Playwright run passes with no file argument: the script hands the escape on.
run "browser-e2e.sh runs Playwright when named" 0 "$allowed" \
  env ADE_ALLOW_LOCAL_MEASURE=scripts/browser-e2e.sh bash scripts/browser-e2e.sh --list --project=chromium ui/e2e/projects.spec.ts
run "CI set passes a script" 0 "ci-passed" \
  env CI=true bash -c 'bash scripts/local-test-guard.sh --script scripts/browser-e2e.sh && echo ci-passed'

# cargo test: the runner of .cargo/config.toml stops a test binary; cargo reports that as a failed test.
run_without "cargo test refuses" "running " nonzero "$refused" \
  cargo test --locked -p ade-platform --lib
binary=$(cargo test --locked -p ade-platform --lib --no-run --message-format=json |
  node -e 'let t="";process.stdin.on("data",d=>t+=d).on("end",()=>{for(const l of t.split("\n")){if(!l.startsWith("{"))continue;const m=JSON.parse(l);if(m.executable&&m.profile?.test&&m.target.kind.includes("lib"))console.log(m.executable)}})')
[[ -x $binary ]] || { echo "FAIL: no test binary of ade-platform found" >&2; exit 1; }
run "cargo test refuses when another binary is named" nonzero "$refused" \
  env ADE_ALLOW_LOCAL_MEASURE="$binary.other" cargo test --locked -p ade-platform --lib
run "cargo test starts the named binary" 0 "$allowed" \
  env ADE_ALLOW_LOCAL_MEASURE="$binary" cargo test --locked -p ade-platform --lib -- --list
run "the runner starts a binary that is not a test" 0 "ran" \
  bash scripts/local-test-guard.sh --cargo-runner /bin/echo ran

[[ $failures -eq 0 ]] || { echo "$failures check(s) of the local-test guard failed" >&2; exit 1; }
echo "The local-test guard holds."
