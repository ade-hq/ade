#!/usr/bin/env bash
set -euo pipefail

phase=$1
evidence="$GITHUB_WORKSPACE/evidence/$phase"
checkout="$RUNNER_TEMP/final-frames-$phase"
mkdir -p "$evidence"

layout_capture=46a7046b7f8f6bfb2967ce9ff2fe97d2addf27ee
default_capture=ea98144898c892eecca605cd1acea20b80a2ba77
layout_spec=ui/e2e/role-form-layout.spec.ts
start_spec=ui/e2e/start-account.spec.ts
default_spec=ui/e2e/ade-927-default-model-frames.spec.ts
refresh_spec=ui/src/clients/model-options.test.ts

case "$phase" in
  refresh-before)
    git worktree add --detach "$checkout" e0cad835de755483926a9ecfe824d313f44a7efe
    git show "$DEFAULT_HEAD:$refresh_spec" > "$checkout/$refresh_spec"
    cd "$checkout"
    bun install --frozen-lockfile
    if bun run test:ui "$refresh_spec" -t 'a throttled project refresh|an uncached project refresh' 2>&1 |
      tee "$evidence/unit.log"; then
      echo "Previous revision passed the scoped refresh cases" >&2
      exit 1
    fi
    grep -F '3 failed' "$evidence/unit.log"
    grep -F 'AssertionError' "$evidence/unit.log"
    exit
    ;;
  layout)
    git worktree add --detach "$checkout" "$LAYOUT_HEAD"
    git show "$layout_capture:$layout_spec" > "$checkout/$layout_spec"
    # Keep the exact head's assertions and append only the supplementary frames.
    git diff d27f380afb2235b5c7ae990cf097c2e8cbec70c6 "$layout_capture" -- "$start_spec" |
      git -C "$checkout" apply
    ;;
  default)
    git worktree add --detach "$checkout" "$DEFAULT_HEAD"
    git show "$default_capture:$default_spec" > "$checkout/$default_spec"
    if [[ "$FRAME_BROWSER" == webkit ]]; then
      cat "$GITHUB_WORKSPACE/scripts/ci/ade-927-throttle-frames.ts.inc" >> "$checkout/$layout_spec"
    fi
    ;;
  *) printf 'Unknown frame phase %s\n' "$phase" >&2; exit 2 ;;
esac

cd "$checkout"
bun install --frozen-lockfile
bun run build
browser() {
  bun run e2e:browser --project="$FRAME_BROWSER" --workers=2 --reporter=list "$@"
}
keep_artifacts() {
  if [[ -d artifacts/browser ]]; then cp -a artifacts/browser "$evidence/"; fi
}
trap keep_artifacts EXIT

case "$phase/$FRAME_BROWSER" in
  layout/chromium)
    browser "$layout_spec" 2>&1 | tee "$evidence/frames.log"
    grep -F '10 passed' "$evidence/frames.log"
    ;;
  layout/webkit)
    browser "$layout_spec" "$start_spec" --grep 'role form frames and geometry|ADE-926 (replace|waiting) at|A model menu that fits under its field|A short model menu opens above without moving|On a phone the footer under a menu above|A model list is cut when rows come|A model menu that does not fit|A model menu keeps the side|A refused refresh is said beside the button' 2>&1 |
      tee "$evidence/frames.log"
    ;;
  default/chromium)
    browser "$default_spec" 2>&1 | tee "$evidence/frames.log"
    grep -F '14 passed' "$evidence/frames.log"
    ;;
  default/webkit)
    bun run test:ui "$refresh_spec" 2>&1 | tee "$evidence/unit.log"
    browser "$default_spec" "$layout_spec" --grep '390x844|project default before and after throttle' 2>&1 | tee "$evidence/frames.log"
    grep -F '4 passed' "$evidence/frames.log"
    ;;
esac
