#!/usr/bin/env bash
set -euo pipefail

test "$(git show -s --format=%P HEAD)" = "$DIAGNOSTIC"
git diff --no-renames --name-only "$DIAGNOSTIC" HEAD > "$RUNNER_TEMP/changed"
printf '%s\n' \
  .github/workflows/probe-ade-1257.yml \
  scripts/ci/ade-1257-prepare.sh \
  scripts/ci/ade-1257-red.patch > "$RUNNER_TEMP/expected"
diff -u "$RUNNER_TEMP/expected" "$RUNNER_TEMP/changed"

git apply --check scripts/ci/ade-1257-red.patch
git apply scripts/ci/ade-1257-red.patch
test "$(git diff --name-only)" = "$CASE_SRC"

bash scripts/ci/hosted-setup.sh build keyring user-bus sandbox
mkdir -p ui/dist
printf '<!doctype html>\n' > ui/dist/index.html
