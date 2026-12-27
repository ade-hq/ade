#!/usr/bin/env bash
# The English frames of two tabs of an agent that adehq holds back (ADE-1004), on its own branch only.
set -uo pipefail
spec=ui/e2e/reopened-agents.spec.ts
sed -i -E 's/\bru\.(windowClose|waiting)\b/en.\1/g; s/"ade\.ui\.language\.v1", "ru"/"ade.ui.language.v1", "en"/; s/-ru-390\.png/-en-390.png/' "$spec"
git diff -U0 -- "$spec" | grep "^[-+]"
bun run e2e:browser --project=chromium --retries=0 --reporter=list "$spec" -g "a hidden payer|unknown limits" > run.log 2>&1; status=$?
sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE "^ +(✓|✘|x|ok|-) |^ +[0-9]+ (passed|failed|skipped)|Error:|^ +Expected|^ +Received|^ +> +[0-9]+ [|]" | cut -c1-600
echo "exit $status"
grep -qaE "^ +2 passed" run.log || status=1
mkdir -p frames; find artifacts/browser -name 'ade-1004-*.png' -exec cp {} frames/ \;; ls frames
exit "$status"
