#!/usr/bin/env bash
# A namespace `probe` with loopback alone, where the vendors' names lead to the stand-in.
set -euo pipefail
mkdir -p "$STAND" "$WORK"
cd "$STAND"
names=(api.anthropic.com platform.claude.com claude.ai claude.com console.anthropic.com
  mcp-proxy.anthropic.com downloads.claude.ai statsig.anthropic.com opencode.ai models.opencode.ai models.dev)
san=$(printf 'DNS:%s,' "${names[@]}")
curve=(-newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes)
openssl req -x509 "${curve[@]}" -days 2 -subj '/CN=stand-in of one CI run' -keyout authority.key -out authority.crt \
  -addext 'basicConstraints=critical,CA:TRUE,pathlen:0' -addext 'keyUsage=critical,keyCertSign'
openssl req -new "${curve[@]}" -subj '/CN=api.anthropic.com' -keyout server.key -out server.csr
printf 'basicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\nsubjectAltName=%s\n' "${san%,}" > ext
openssl x509 -req -in server.csr -CA authority.crt -CAkey authority.key -CAcreateserial -days 2 -extfile ext -out server.crt
rm authority.key server.csr
sudo install -m 644 authority.crt /usr/local/share/ca-certificates/stand-in.crt
sudo update-ca-certificates
curl --fail --location --silent --show-error --retry 3 --proto '=https' https://models.opencode.ai/api.json -o api.json
curl --fail --location --silent --show-error --retry 3 --proto '=https' -o experimental.json \
  'https://models.opencode.ai/experimental/v2.0/api.json?type=chat,decision,image,video,realtime,embedding,transcription'

sudo ip netns add probe
sudo ip netns exec probe ip link set lo up
sudo ip netns exec probe sysctl -q -w net.ipv4.ip_unprivileged_port_start=443
sudo mkdir -p /etc/netns/probe
{
  echo "127.0.0.1 localhost $(hostname)"
  echo "127.0.0.1 ${names[*]}"
} | sudo tee /etc/netns/probe/hosts

sudo ip netns exec probe sudo -u "$(id -un)" env STAND="$STAND" \
  nohup python3 -I "$GITHUB_WORKSPACE/probe-ade-818/standin.py" > standin.log 2>&1 &
for _ in $(seq 50); do
  grep -q ready standin.log 2>/dev/null && break
  sleep 0.2
done
grep -q ready standin.log || { cat standin.log; exit 1; }
if sudo ip netns exec probe curl --silent --max-time 5 https://github.com > /dev/null; then
  echo '::error::the probe can reach the network'
  exit 1
fi
sudo ip netns exec probe curl --fail --silent --show-error https://api.anthropic.com/api/hello
echo
