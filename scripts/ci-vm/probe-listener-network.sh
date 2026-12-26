#!/usr/bin/env bash
# Receive host names from the public GitHub Actions domain inventory.
set -euo pipefail
hosts=(github.com api.github.com codeload.github.com)
while IFS= read -r host; do
  [[ $host =~ ^[a-z0-9-]+\.actions\.githubusercontent\.com$ ]] || exit 2
  hosts+=("$host")
done
(( ${#hosts[@]} > 3 ))

check_host() {
  local host=$1 status=000
  if getent ahostsv4 "$host" >/dev/null &&
    status=$(curl -q -4 --noproxy '*' --proto '=https' --connect-timeout 4 --max-time 8 \
      --silent --output /dev/null --write-out '%{http_code}' "https://$host/") &&
    [[ $status =~ ^[1-5][0-9][0-9]$ ]]; then
    printf '%s TLS/443 HTTP %s\n' "$host" "$status"
  else
    printf '%s TLS/443 unreachable\n' "$host" >&2
    return 1
  fi
}
export -f check_host
# shellcheck disable=SC2016
printf '%s\n' "${hosts[@]}" | xargs -r -n 1 -P 8 bash -c 'check_host "$1"' _
