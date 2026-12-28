#!/usr/bin/env bash
set -euo pipefail
ip link set lo up
test -z "$(ip -o link show up | awk -F': ' '$2 != "lo" { print $2 }')"
test -z "$(ip -4 route show default)"
test -z "$(ip -6 route show default)"
failed=0
for row in claude:2.1.345 claude:2.1.358 codex:0.178.0 codex:0.180.0; do
  kind=${row%:*}
  version=${row#*:}
  sudo -u "$1" -- env -i PATH=/usr/bin:/bin "$2" "$3" "$4" "$kind" "$version" "$5/$row" || failed=1
done
exit "$failed"
