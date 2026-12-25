#!/usr/bin/env bash
# Takes one new rule out of the product at a time and runs the cases that must see it.
# A step passes only when the file changed and exactly the expected cases turned red.
set -uo pipefail

all='place for the own server|twelve terminal rows under the words'
files=(ui/e2e/local-server.spec.ts ui/e2e/dialogue.spec.ts)
rows='keeps twelve terminal rows under the words of a person'

run() { # label file python-old python-new expected...
  local label=$1 file=$2 old=$3 new=$4
  shift 4
  git checkout -q -- ui/src
  OLD=$old NEW=$new python3 -I - "$file" <<'PY' || { echo "::error title=$label::the rule was not found"; return 1; }
import os, sys
path = sys.argv[1]
text = open(path, encoding="utf-8").read()
assert text.count(os.environ["OLD"]) == 1
open(path, "w", encoding="utf-8").write(text.replace(os.environ["OLD"], os.environ["NEW"]))
PY
  echo "== $label"
  git diff --stat
  bun run build > /dev/null || return 1
  bun run e2e:browser --project=webkit --workers="$(nproc)" --reporter=list \
    "${files[@]}" -g "$all" > run.log 2>&1
  local code=$?
  grep -E '✓|✘|passed|failed|Error:|Expected|Received|ADE-800 grid|visible:|rows:' run.log | head -60
  local want got title
  want=$#
  got=$(grep -cE '^ +✘ ' run.log)
  if [[ $code == 0 || $got != "$want" ]]; then
    echo "::error title=$label::expected $want red cases, got $got (exit $code)"
    return 1
  fi
  for title in "$@"; do
    grep -E '^ +✘ ' run.log | grep -qF "$title" || { echo "::error title=$label::not red: $title"; return 1; }
  done
  echo "RED AS WANTED: $label"
}

status=0
run "no place is kept for the switch" ui/src/clients/ClientChoice.tsx \
  'return { open, options, local, localPending };' \
  'return { open, options, local, localPending: () => false };' \
  'the role form keeps its place' 'the one agent keeps its place' \
  'the replacement keeps its place' "rows keep their place" || status=1
run "the short header says nothing of the server" ui/src/core/RoleTabHeader.tsx \
  '    if (agent().last_error === "local_server_retry")
      lines.push({ words: server.retrying, tone: "warn" });
' '' "$rows" || status=1
# The server's lines back in the header's row, under another class so that only the row
# measure can see them.
run "the server's lines take rows of the short window" ui/src/core/RoleTabHeader.tsx \
  '<Show when={props.compact} fallback={details()}>' \
  '<Show when={props.compact && local()}>
          <div>
            <div class="role-tab-notice">{server.source} · {local()!.model}</div>
            <div class="role-tab-notice">{server.small(local()!.model, 24000)}</div>
            <p class="role-tab-notice local-warning">{server.retrying}</p>
            <p class="role-tab-notice">{server.unknownContext}</p>
          </div>
        </Show>
        <Show when={props.compact} fallback={details()}>' "$rows" || status=1

git checkout -q -- ui/src
bun run build > /dev/null
echo "== the product as it is"
bun run e2e:browser --project=webkit --workers="$(nproc)" --reporter=list \
  "${files[@]}" -g "$all" || status=1
exit $status
