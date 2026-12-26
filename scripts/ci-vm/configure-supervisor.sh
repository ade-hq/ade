#!/usr/bin/env bash
# Run inside the dedicated supervisor, never on a virtualization host.
set -euo pipefail
[[ $EUID == 0 && $(hostname) == ci-supervisor && $# == 1 ]] || exit 2
# shellcheck source=/dev/null
. "$1"
: "${UPSTREAM_DNS:?}" "${JOB_DNS:?}" "${JOB_CPUS:?}" "${JOB_RAM_MIB:?}"
: "${JOB_ADDRESS:?}" "${JOB_GATEWAY:?}" "${JOB_PREFIX:?}" "${PRIVATE_IPV4:?}" "${LAN_PROBE_ADDRESS:?}"
for address in "$UPSTREAM_DNS" "$JOB_DNS" "$JOB_ADDRESS" "$JOB_GATEWAY" "$LAN_PROBE_ADDRESS"; do
  [[ $address =~ ^[0-9]{1,3}(\.[0-9]{1,3}){3}$ ]]
done
[[ $JOB_PREFIX =~ ^[0-9]{1,2}$ && $PRIVATE_IPV4 =~ ^[0-9./,[:space:]]+$ ]]
[[ $JOB_CPUS =~ ^[1-9][0-9]*$ && $JOB_RAM_MIB =~ ^[1-9][0-9]*$ ]]
(( JOB_CPUS <= $(nproc) ))
(( JOB_RAM_MIB + 2048 < $(awk '/^MemTotal/ {print int($2 / 1024)}' /proc/meminfo) ))
[[ -c /dev/kvm ]]
getent passwd ci-vmm >/dev/null || useradd --system --no-create-home --shell /usr/sbin/nologin --groups kvm ci-vmm
install -d -m 0711 /var/lib/ci-vm
install -m 0600 "$1" /var/lib/ci-vm/config
tmp=$(mktemp)
trap 'rm -f -- "$tmp"' EXIT
cat >"$tmp" <<RULES
destroy table inet ci_egress
table inet ci_egress {
  set private_ipv4 {
    type ipv4_addr
    flags interval
    elements = { $PRIVATE_IPV4 }
  }
  chain prerouting {
    type filter hook prerouting priority -300; policy accept;
    iifname "ci-job" meta nfproto ipv6 counter drop
  }
  chain input {
    type filter hook input priority filter; policy drop;
    iifname "ci-job" counter drop
    iifname "lo" accept
    ct state established,related accept
    ip protocol udp udp sport 67 udp dport 68 accept
  }
  chain output {
    type filter hook output priority filter; policy drop;
    oifname "lo" accept
    ct state established,related accept
    ip protocol udp udp sport 68 udp dport 67 accept
    ip daddr $UPSTREAM_DNS meta l4proto { udp, tcp } th dport 53 accept
    ip daddr @private_ipv4 counter reject
    meta nfproto ipv4 tcp dport 443 accept
  }
  chain forward {
    type filter hook forward priority filter; policy drop;
    iifname "ci-job" ip saddr != $JOB_ADDRESS counter drop
    iifname "ci-job" ip daddr @private_ipv4 counter reject
    iifname "ci-job" ip daddr $JOB_DNS meta l4proto { udp, tcp } th dport 53 accept
    iifname "ci-job" meta nfproto ipv4 tcp dport 443 accept
    oifname "ci-job" ct state established,related accept
    iifname "ci-job" counter reject
  }
  chain postrouting {
    type nat hook postrouting priority srcnat; policy accept;
    ip saddr $JOB_ADDRESS oifname != "ci-job" masquerade
  }
}
RULES
nft -c -f "$tmp"
install -m 0600 "$tmp" /etc/nftables.conf
systemctl enable --now nftables
nft -f /etc/nftables.conf
echo 'net.ipv4.ip_forward = 1' >/etc/sysctl.d/60-ci-forward.conf
sysctl -p /etc/sysctl.d/60-ci-forward.conf >/dev/null
echo 'Supervisor network policy active'
