#!/usr/bin/env bash
set -euo pipefail

build=${1:-}
host=${2:-}
if [[ $# != 2 || ! "$build" =~ ^[a-zA-Z0-9][a-zA-Z0-9._+-]{0,127}$ || -z "$host" ]]; then
  echo "Usage (from the matching source tree): bash scripts/publish-phone-ui.sh <core build id> <ssh destination>" >&2
  exit 2
fi
if [[ "$build" == dev || "$build" == *-dev+unknown ]]; then
  echo "Publish a release build with a unique core build id" >&2
  exit 2
fi
if [[ ! -f ui/vite.config.ts || ! -f node_modules/vite/bin/vite.js ]]; then
  echo "Run from the matching source tree after installing its locked dependencies" >&2
  exit 2
fi

mkdir -p .tmp
work=$(mktemp -d "$PWD/.tmp/phone-publish.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
export TMPDIR="$work"
node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --mode phone-app \
  --outDir "$work/ui" --emptyOutDir
test -s "$work/ui/app.js"
test -s "$work/ui/app.css"

# Extract on the destination filesystem so the final rename exposes the whole build at once.
install_ui=$(cat <<'BASH'
set -euo pipefail
root=/srv/ade-app
destination="$root/ui/$1"
stage=$(mktemp -d "$root/staging/ui.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
tar --extract --file - --directory "$stage" --no-same-owner --no-same-permissions
test -s "$stage/app.js"
test -s "$stage/app.css"
chmod 0755 "$stage"
mv -nT -- "$stage" "$destination"
if [[ -d "$stage" ]] && ! diff -qr -- "$stage" "$destination"; then
  echo "Build $1 already exists with different files" >&2
  exit 1
fi
BASH
)
printf -v remote_command 'sudo -n bash -c %q bash %q' "$install_ui" "$build"
tar --create --file - --directory "$work/ui" . |
  ssh -o BatchMode=yes -T -- "$host" "$remote_command"
printf 'Published /ui/%s/\n' "$build"
