#!/usr/bin/env bash
# Probe for the strip of a core that still closes (ADE-1004), on its own branch only.
set -uo pipefail
failed=0
change() {
  python3 - "$1" "$2" "$3" <<'PY' || exit 1
import sys
name, old, new = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
}
browser() {
  bun run e2e:browser --retries=0 --reporter=list "$@" > run.log 2>&1; local status=$?; echo "exit $status"
  sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE "^BAR|^ +(✓|✘|x|ok|-) |^ +[0-9]+ (passed|failed|skipped)|Error:|^ +Expected|^ +Received|^ +> +[0-9]+ [|]" | cut -c1-600 | head -260
  return $status
}
s=ui/e2e/start-reason.spec.ts
b=ui/e2e/core-build.spec.ts
mkdir -p frames
echo "=== THE CASE AND THE OLDER ONES, webkit"; browser --project=webkit $s $b || failed=1
echo "=== THE OLDER ONES, chromium"; browser --project=chromium $s $b || failed=1
echo "=== HALF the strip has no row of its own"
change ui/src/shell/shell.css '.topbar-demo:has([data-core="waiting-for-previous"]) {' '.topbar-demo:has([data-core="none"]) {'
bun run build > /dev/null 2>&1 || failed=1
if browser --project=webkit $b -g "startup explains the previous"; then echo "HALF PROVES NOTHING"; failed=1; else echo "HALF RED"; fi
git checkout -q HEAD -- ui
echo "=== HALF the two sentences spread over the strip"
change ui/src/core/core.css '.core-status[data-core="waiting-for-previous"] p {
  flex: 0 1 auto;' '.core-status[data-core="waiting-for-previous"] p {
  flex: 1 1 14rem;'
bun run build > /dev/null 2>&1 || failed=1
if browser --project=chromium $b -g "one text of two sentences"; then echo "HALF PROVES NOTHING"; failed=1; else echo "HALF RED"; fi
git checkout -q HEAD -- ui
cat scripts/ci/strip-bar.ts scripts/ci/strip-start.ts >> $s
# The held try tells the page that it waits for the previous core, as the desktop does.
change $s '          if (test.mode === "hold")
' '          if (test.mode === "hold" && test.failure.cause === "previous_core")
            callbacks.get((args as { waiting: { id: number } }).waiting.id)?.({ index: 0, message: true });
          if (test.mode === "hold")
'
cat scripts/ci/strip-bar.ts scripts/ci/strip-build.ts >> $b
change $b 'restarts.push("restart");' 'restarts.push("restart"); throw new Error("fixture: the core did not restart");'
echo "=== HALF a core of another build and one that did not restart have no row of their own"
change ui/src/shell/shell.css '  [data-core="other-build"],
  [data-core="restart-failed"],
' ''
bun run build > /dev/null 2>&1 || failed=1
browser --project=webkit $b -g PROBE
if grep -aqE "^ +3 failed" <(sed -E 's/\x1b\[[0-9;]*m//g' run.log); then echo "HALF RED"; else echo "HALF PROVES NOTHING"; failed=1; fi
git checkout -q HEAD -- ui/src; bun run build > /dev/null 2>&1 || failed=1
echo "=== MEASURED"
browser --project=webkit $s $b -g PROBE || failed=1
find artifacts/browser -name 'strip-*.png' -exec cp {} frames/ \;
ls frames
exit "$failed"
