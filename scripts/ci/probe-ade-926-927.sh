#!/usr/bin/env bash
set -euo pipefail

phase=$1
evidence="$GITHUB_WORKSPACE/evidence/$phase"
checkout="$RUNNER_TEMP/ade-926-927-$phase"
mkdir -p "$evidence"

original_layout=f9b5676727969cf1ea29495f1b22d8d3158ce0b5
fixed_layout=d27f380afb2235b5c7ae990cf097c2e8cbec70c6
before_refresh=6d8b91f086b327ba9cfe94b169cf6e562345b894
before_atomic_refresh=288015f6f904481f3de69669689551f39dd19812
fixed_refresh=e0cad835de755483926a9ecfe824d313f44a7efe
before_frames=3d901233e27deeea59a6cc6c953801bd1ad00eef
after_frames=ea98144898c892eecca605cd1acea20b80a2ba77
layout_spec=ui/e2e/role-form-layout.spec.ts
frame_spec=ui/e2e/ade-927-default-model-frames.spec.ts
layout_case='touch targets on a phone|aligns its controls and keeps a changing hint'
refresh_case='a closed model field keeps its project default during a catalogue refresh'

case "$phase" in
  layout-before) revision=$original_layout ;;
  layout-after) revision=$fixed_layout ;;
  refresh-before) revision=$before_refresh ;;
  refresh-mixing) revision=$before_atomic_refresh ;;
  refresh-after) revision=$fixed_refresh ;;
  frames-before) revision=$before_frames ;;
  *) printf 'Unknown proof phase %s\n' "$phase" >&2; exit 2 ;;
esac
git worktree add --detach "$checkout" "$revision"
case "$phase" in
  layout-before) git show "$fixed_layout:$layout_spec" > "$checkout/$layout_spec" ;;
  refresh-after) git show "$after_frames:$frame_spec" > "$checkout/$frame_spec" ;;
esac
cd "$checkout"
bun install --frozen-lockfile
bun run build

browser() {
  bun run e2e:browser --project=webkit --workers=2 --reporter=list "$@"
}

keep_frames() {
  if [[ -d artifacts/browser ]]; then cp -a artifacts/browser "$evidence/"; fi
}
trap keep_frames EXIT

case "$phase" in
  layout-before)
    if browser --grep "$layout_case" "$layout_spec" 2>&1 | tee "$evidence/browser.log"; then
      echo "The layout assertions passed on the original base" >&2
      exit 1
    fi
    grep -F '2 failed' "$evidence/browser.log"
    grep -F 'fields have one touch-target height' "$evidence/browser.log"
    grep -F 'the local server inputs and button have touch targets on a phone' "$evidence/browser.log"
    grep -E 'toHaveAccessibleDescription|toBeGreaterThanOrEqual' "$evidence/browser.log"
    ;;
  layout-after)
    browser --grep "$layout_case" "$layout_spec" 2>&1 | tee "$evidence/browser.log"
    grep -F '2 passed' "$evidence/browser.log"
    ;;
  refresh-before)
    if browser --grep "$refresh_case" "$layout_spec" 2>&1 | tee "$evidence/browser.log"; then
      echo "The refresh assertion passed before the repair" >&2
      exit 1
    fi
    grep -F '1 failed' "$evidence/browser.log"
    grep -F "$refresh_case" "$evidence/browser.log"
    grep -F 'Expected:' "$evidence/browser.log" | grep -F 'Claude Sonnet 5.5 (1M)'
    grep -F 'Received:' "$evidence/browser.log" | grep -F 'Claude Haiku 5.5'
    ;;
  refresh-mixing)
    if browser --grep "$refresh_case" "$layout_spec" 2>&1 | tee "$evidence/browser.log"; then
      echo "The list and its timestamp stayed unchanged before the repair" >&2
      exit 1
    fi
    grep -F '1 failed' "$evidence/browser.log"
    grep -F "$refresh_case" "$evidence/browser.log"
    grep -F 'await expect(status).toHaveText(oldTime)' "$evidence/browser.log"
    ;;
  refresh-after)
    browser "$layout_spec" 2>&1 | tee "$evidence/browser.log"
    grep -F '5 passed' "$evidence/browser.log"
    cp -a artifacts/browser "$evidence/product-browser"
    browser --grep '390x844' "$frame_spec" 2>&1 | tee "$evidence/frames.log"
    grep -F '2 passed' "$evidence/frames.log"
    ;;
  frames-before)
    browser --grep '390x844' "$frame_spec" 2>&1 | tee "$evidence/frames.log"
    grep -F '2 passed' "$evidence/frames.log"
    ;;
esac
