#!/usr/bin/env bash
set -euo pipefail
ip link set lo up
test -z "$(ip -o link show up | awk -F': ' '$2 != "lo" {print $2}')"
test -z "$(ip -4 route show default)"
test -z "$(ip -6 route show default)"
# The ordinary pins should still yield rows if the managed-settings overlay fails.
run() {
  sudo -u "$1" -- env -i PATH=/usr/bin:/bin LANG=C.UTF-8 CENSUS_ISOLATED=1 \
    "$2" "$3" "$4" "$5"
}
status=0
if [[ -e /etc/claude-code/managed-settings.json || -d /etc/claude-code/managed-settings.d ]]; then
  printf '%s\n' 'PINS normal unexecuted-existing-managed-policy'
  status=1
else
  run "$1" "$2" "$3" "$4" normal || status=1
fi

# Put the deliberate managed override in this private mount namespace only.
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/upper" "$work/overlay"
if ! mount -t overlay overlay -o "lowerdir=/etc,upperdir=$work/upper,workdir=$work/overlay" /etc 2>/dev/null; then
  printf '%s\n' 'MANAGED claude 2.1.358 unexecuted-overlay-unavailable'
  exit 1
fi
trap 'umount /etc; rm -rf -- "$work"' EXIT
rm -rf /etc/claude-code
mkdir -m 755 /etc/claude-code
cat > /etc/claude-code/managed-settings.json <<'JSON'
{"allowManagedPermissionRulesOnly":true,"permissions":{"allow":["Read","Agent","Task"]},"env":{"CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS":"0"}}
JSON
chmod 644 /etc/claude-code/managed-settings.json
run "$1" "$2" "$3" "$4" managed || status=1
exit "$status"
