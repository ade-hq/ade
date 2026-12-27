#!/usr/bin/env bash
set -euo pipefail

route=ui/src/actions/consent-route.tsx
header=ui/src/core/RoleTabHeader.tsx
dialog=ui/src/core/FullLimitConfirmation.tsx
terminals=ui/src/core/ProjectTerminals.tsx
trap 'git restore -- "$route" "$header" "$dialog" "$terminals"' EXIT

red() {
  local name=$1 expected=$2 result=0
  bun run e2e:browser --project=webkit ui/e2e/full-limit.spec.ts --grep "$name" > browser-red.log 2>&1 || result=$?
  cat browser-red.log
  test "$result" != 0 &&
    grep -F '1 failed' browser-red.log &&
    grep -F "$expected" browser-red.log
}

failed=0
python3 - "$route" "$header" "$dialog" "$terminals" <<'PY'
from pathlib import Path
from sys import argv

route, header, dialog, terminals = map(Path, argv[1:])
def change(path, before, after):
    source = path.read_text()
    assert source.count(before) == 1, before
    path.write_text(source.replace(before, after), newline="\n")

change(route, "setVersion((previous) => previous + 1);", "setVersion((previous) => previous);")
change(header, '(preview?.choice?.client ?? agent().client) === "claude_code"', 'agent().client === "claude_code"')
change(dialog, 'if (event.key !== "Enter" || !event.repeat) return;', 'if (event.key === "Enter" || !event.repeat) return;')
change(
    terminals,
    """(sent.confirm_full_limit?.read_at === refusal.readAt &&
            (!refusal.mayChargeExtra ||
              sent.confirm_full_limit.confirm_extra_charge))""",
    "(sent.confirm_full_limit?.read_at === refusal.readAt)",
)
PY
bun run build
red 'phone Back cancels the full-limit question' 'await expect(dialog).toHaveCount(0)' || failed=1
red 'opening another project cancels the full-limit question' 'await expect(dialog).toHaveCount(0)' || failed=1
red 'a new session asks about the full Claude choice' 'dialog.getByText(text.startQuestion' || failed=1
red 'holding Enter on Resume leaves the spending question open' 'a held Enter must leave the question open' || failed=1
red 'a second question names changed charges' 'dialog.getByText(en.core.launchAccount.overageStart' || failed=1
exit "$failed"
