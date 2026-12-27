#!/usr/bin/env bash
set -euo pipefail

case "$1" in
  build)
    probe=$(git rev-parse HEAD)
    cp scripts/ci/ade-1000-codex-{keys.py,record.rs} "$RUNNER_TEMP"
    git fetch --no-tags --depth=1 origin "$ADE_BASE" "$ADE_HEAD"
    if [[ $VERSION == 0.178.0 ]]; then
      trees=(base head)
    else
      trees=(head base)
    fi
    for tree in "${trees[@]}"; do
      echo "::group::Build $tree"
      ref=$ADE_BASE
      if [[ $tree == head ]]; then ref=$ADE_HEAD; fi
      git checkout --detach "$ref"
      test "$(git rev-parse HEAD)" = "$ref"
      bun install --frozen-lockfile
      bun run build
      python3 "$RUNNER_TEMP/ade-1000-codex-keys.py" "$RUNNER_TEMP/ade-1000-codex-record.rs"
      git diff --check
      export CARGO_TARGET_DIR="$RUNNER_TEMP/target-$tree"
      /usr/bin/time -f "paired compile $tree wall_seconds=%e" \
        cargo test --locked -p ade-core --features test-loopback --test codex_real --no-run \
        --message-format=json-render-diagnostics > "$RUNNER_TEMP/build-$tree.json"
      cases=$(jq -r 'select(.target.name? == "codex_real" and .executable != null) | .executable' "$RUNNER_TEMP/build-$tree.json")
      [[ -x $cases ]]
      printf '%s\n' "$cases" > "$RUNNER_TEMP/cases-$tree"
      git restore -- crates/ade-core/tests/codex_real.rs
      echo "::endgroup::"
    done
    git checkout --detach "$probe"
    ;;
  compare)
    runtime="/run/user/$(id -u)"
    mkdir -p "$RUNNER_TEMP/scratch" "$RUNNER_TEMP/first-home"
    sudo unshare --net -- bash -c 'ip link set lo up && exec sudo -u "$0" -- env "$@"' "$(id -un)" \
      CI=true HOME="$HOME" PATH="$PATH" TMPDIR="$RUNNER_TEMP/scratch" RUNNER_TEMP="$RUNNER_TEMP" \
      XDG_RUNTIME_DIR="$runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$runtime/bus" \
      RUST_BACKTRACE=1 VERSION="$VERSION" ADE_CONTROL="$ADE_CONTROL" ADE_CODEX="$RUNNER_TEMP/codex/codex" \
      systemd-run --user --scope --quiet --collect -p Delegate=yes -- \
      bash "$PWD/scripts/ci/ade-1000-codex-paired.sh" isolated
    ;;
  isolated)
    if curl --silent --max-time 5 https://github.com > /dev/null; then
      echo '::error title=Wrong setup::the cases can reach the network'
      exit 1
    fi
    have=$(HOME="$RUNNER_TEMP/first-home" "$ADE_CODEX" --version)
    echo "the build says: $have"
    [[ $have == "codex-cli $VERSION" ]]
    cd crates/ade-core
    declare -A passed=([head]=0 [base]=0) failed=([head]=0 [base]=0)
    for round in {1..10}; do
      for tree in base head; do
        echo "::group::Codex $VERSION $tree round $round"
        cases=$(cat "$RUNNER_TEMP/cases-$tree")
        log="$RUNNER_TEMP/$tree-$round.log"
        status=0
        "$cases" --ignored --nocapture --test-threads=2 > "$log" 2>&1 || status=$?
        cat "$log"
        row=$(grep -E '^test result: (ok|FAILED)\. [0-9]+ passed; [0-9]+ failed;' "$log")
        [[ $row =~ ([0-9]+)\ passed\;\ ([0-9]+)\ failed ]]
        successes=${BASH_REMATCH[1]}
        failures=${BASH_REMATCH[2]}
        [[ $((successes + failures)) == 5 ]]
        if [[ $failures == 0 ]]; then [[ $status == 0 ]]; else [[ $status != 0 ]]; fi
        passed[$tree]=$((passed[$tree] + successes))
        failed[$tree]=$((failed[$tree] + failures))
        echo "::endgroup::"
      done
    done

    for tree in base head; do
      echo "Codex $VERSION $tree: ${passed[$tree]} passed and ${failed[$tree]} failed across 50 cases"
      python3 - "$RUNNER_TEMP" "$tree" <<'PY'
from pathlib import Path
from statistics import median
from sys import argv
import re
directory, tree = Path(argv[1]), argv[2]
for session in ("resume", "new"):
    for measure in ("stop_ms", "receipt_ms", "ready_ms"):
        values = [
            int(re.search(fr"{measure}=(\d+)", line)[1])
            for path in sorted(directory.glob(f"{tree}-*.log"))
            for line in path.read_text().splitlines()
            if line.startswith(f"paired timing {session} ")
        ]
        if values:
            print(f"{tree} {session} {measure}: n={len(values)} median={median(values):g} min={min(values)} max={max(values)}")
PY
    done

    if [[ $ADE_CONTROL != skip ]]; then
      echo '::group::Control: base starts without the 2'
      cases=$(cat "$RUNNER_TEMP/cases-base")
      log="$RUNNER_TEMP/drop-two.log"
      status=0
      ADE_CODEX_DROP_TWO=1 "$cases" --ignored --nocapture --exact \
        a_person_with_no_settings_of_their_own_gets_what_codex_does_by_itself > "$log" 2>&1 || status=$?
      cat "$log"
      [[ $status != 0 ]]
      grep -F 'before key 2 (withheld):' "$log"
      grep -F '› 1. Review hooks' "$log" | tail -1
      grep -F '2. Trust all and continue' "$log" | tail -1
      if grep -E 'before Enter:|t trust all · enter review · esc close|3 hooks need review before they can run' "$log"; then
        echo "::error::The withheld-2 control went into the hooks review page"
        exit 1
      fi
      grep -F 'timed out waiting: a session that can go on' "$log"
      grep -E '^test result: FAILED\. 0 passed; 1 failed;' "$log"
      echo '::endgroup::'
    fi
    [[ ${failed[base]} == 0 && ${failed[head]} == 0 ]]
    ;;
  *) exit 2 ;;
esac
