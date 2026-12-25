#!/usr/bin/env bash
# Takes one guard out of the merged product at a time and runs the cases that must see it.
# A step passes only when the file changed and exactly the expected cases turned red.
set -uo pipefail

card='waiting role on a person|one agent waiting on a person|says nothing of a missing account'
starts='a waiting role on a person'\''s own server starts with no account at all'
names='the one agent waiting on a person'\''s own server names its model'
note='a role on a person'\''s own server says nothing of a missing account'

run() { # label file python-old python-new expected...
  local label=$1 file=$2 old=$3 new=$4
  shift 4
  git checkout -q -- ui/src
  OLD=$old NEW=$new python3 -I - "$file" <<'PY' || { echo "::error title=$label::the guard was not found"; return 1; }
import os, sys
path = sys.argv[1]
text = open(path, encoding="utf-8").read()
assert text.count(os.environ["OLD"]) == 1
open(path, "w", encoding="utf-8").write(text.replace(os.environ["OLD"], os.environ["NEW"]))
PY
  git diff --stat
  bun run build > /dev/null || return 1
  bun run e2e:browser --project=chromium --workers="$(nproc)" --reporter=list \
    ui/e2e/local-role-tab.spec.ts ui/e2e/local-server.spec.ts -g "$card" > run.log 2>&1
  local code=$?
  grep -E '✓|✘|passed|failed|Error:|Expected|Received' run.log | head -40
  local want got
  want=$#
  got=$(grep -cE '^ +✘ ' run.log)
  if [[ $code == 0 || $got != "$want" ]]; then
    echo "::error title=$label::expected $want red cases, got $got (exit $code)"
    return 1
  fi
  local title
  for title in "$@"; do
    grep -E '^ +✘ ' run.log | grep -qF "$title" || { echo "::error title=$label::not red: $title"; return 1; }
  done
  echo "RED AS WANTED: $label"
}

status=0
run "lacksModel asks an own-server role" ui/src/core/waiting-launch.ts \
  '!role.model && !role.local;' '!role.model;' "$starts" "$names" || status=1
run "a row of an own server asks for an account" ui/src/core/waiting-launch.ts \
  'if (always || role().local || !accounts' 'if (always || !accounts' "$starts" || status=1
run "the account note stays on an own server" ui/src/core/CoreRoleForm.tsx \
  'if (local()) return undefined;
    const details =' 'const details =' "$note" || status=1
run "the account panel stays on an own server" ui/src/core/CoreRoleForm.tsx \
  'unnamed.forget();
                    setSettingUp(undefined);' 'unnamed.forget();' "$note" || status=1

git checkout -q -- ui/src
bun run build > /dev/null
bun run e2e:browser --project=chromium --workers="$(nproc)" --reporter=list \
  ui/e2e/local-role-tab.spec.ts ui/e2e/local-server.spec.ts -g "$card" || status=1
exit $status
