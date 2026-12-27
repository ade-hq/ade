#!/usr/bin/env bash
set -euo pipefail

: "${CI:?Run on GitHub Actions}"
: "${ADE_1023_ENGINE:?browser project required}"
run_page() {
  bun run e2e:browser --project "$ADE_1023_ENGINE" --reporter=line "$@"
}

mkdir -p artifacts/ade-1023-frames
cases='ADE-1023 |the stopped row keeps its long name|a stopped roster row shows launch progress|a stopped tab names the charge check|checking sign-in reports no answer from Antigravity|an account just signed in to is asked about extra charges|an unconfirmed Antigravity subscription explains|an Antigravity agent waiting for subscription proof says|the choice tells of a program that never shows who pays'
failed=0
if [[ "$ADE_1023_ENGINE" == chromium ]]; then
  bun run test:ui ui/src/waiting/payer.test.ts || failed=1
fi
run_page --grep "$cases" || failed=1
for scene in saved-role-charges approval-warning start-warning wizard-problem; do
  for language in ru en; do
    frame="artifacts/ade-1023-frames/$scene-$language-390.png"
    if [[ ! -s "$frame" ]]; then
      printf 'Missing frame %s\n' "$frame"
      failed=1
    fi
  done
done

# The product parent before the named-start commit shows the generic payer
# explanation. Keep the card, its reason and its live account in the fixture.
git restore --source=5ef036a624702df7b466090876870a7daf24d790 --worktree -- ui/src/core/approvals.ts
trap 'git restore --source=HEAD --worktree -- ui/src/core/approvals.ts' EXIT
bun run build
log=artifacts/ade-1023-adc-card-control.log
if run_page ui/e2e/ade-1023-approval-probe.spec.ts --grep 'approval card names Google Cloud ru$' 2>&1 | tee "$log"; then
  printf 'The approval warning control unexpectedly passed\n'
  failed=1
elif ! grep -F 'the approval explains the Google Cloud billing risk' "$log" ||
     ! grep -F 'toBeVisible()' "$log" ||
     ! grep -F 'Включён вход через Google Cloud:' "$log" ||
     ! grep -E '1 failed$' "$log"; then
  printf 'The approval warning control failed before its own assertion\n'
  failed=1
fi
exit "$failed"
