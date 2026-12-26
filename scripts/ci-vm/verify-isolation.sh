#!/usr/bin/env bash
# Run at the supervisor with its disposable probe guest already booted.
set -euo pipefail
[[ $EUID == 0 && $(hostname) == ci-supervisor && $# == 1 ]]
scripts=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=/dev/null
. /var/lib/ci-vm/config
[[ $LAN_PROBE_IPV6 =~ ^fe80:[0-9a-f:]+$ ]]
tap_mac=$(ip -j link show dev ci-job | jq -er '.[0].address')
tap_ipv6=$(ip -j -6 address show dev ci-job scope link | jq -er '.[0].addr_info[0].local')
[[ $tap_ipv6 != "$LAN_PROBE_IPV6" ]]

# Count each attempted connection before the supervisor's firewall verdict.
nft -f - <<RULES
destroy table inet ci_probe
table inet ci_probe {
  chain ingress {
    type filter hook prerouting priority -310; policy accept;
    iifname "ci-job" ip daddr $LAN_PROBE_ADDRESS tcp dport 443 counter comment "LAN IPv4"
    iifname "ci-job" ip daddr $JOB_GATEWAY tcp dport 443 counter comment "supervisor IPv4"
    iifname "ci-job" ip6 daddr $LAN_PROBE_IPV6 tcp dport 443 counter comment "LAN IPv6"
    iifname "ci-job" ip6 daddr $tap_ipv6 tcp dport 443 counter comment "supervisor IPv6"
  }
}
RULES
trap 'nft delete table inet ci_probe' EXIT
{
  printf 'set -- %q %q %q %q %q\n' "$LAN_PROBE_ADDRESS" "$JOB_GATEWAY" "$LAN_PROBE_IPV6" "$tap_ipv6" "$tap_mac"
  cat <<'GUEST'
set -euo pipefail
sudo -n true
device=$(ip -j route show default | jq -er '.[0].dev')
# Deliver the real peer address to the supervisor tap even though the LAN
# peer's link-local address cannot be discovered on this isolated link.
for target in "$3" "$4"; do
  sudo -n ip -6 neigh replace "$target" lladdr "$5" nud permanent dev "$device"
done
for target in "$1" "$2" "$3%$device" "$4%$device"; do
  status=0
  timeout 3 bash -c 'exec 3<>"/dev/tcp/$1/443"' bash "$target" 2>/dev/null || status=$?
  if (( status != 1 && status != 124 )); then
    echo 'Isolation probe did not observe a blocked connection.' >&2
    exit 1
  fi
done
echo 'All four TCP connections were blocked with job-user sudo enabled.'
GUEST
} | "$scripts/guest-agent.py" --stdin --timeout 30 "$1" /usr/sbin/runuser -u runner -- /bin/bash -s

nft -j list chain inet ci_probe ingress | jq -er '
  [.nftables[].rule // empty | .comment as $name | .expr[] |
   .counter // empty | {name: $name, packets}] |
  if length == 4 and all(.[]; .packets > 0) then
    .[] | "\(.name): \(.packets) packets reached the supervisor"
  else error("Missing traffic at the firewall for at least one destination") end
'
