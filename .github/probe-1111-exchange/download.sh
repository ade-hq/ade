#!/usr/bin/env bash
set -euo pipefail
root=$1
mkdir -p "$root"
while read -r kind version digest; do
  out="$root/$kind:$version"
  if [[ "$kind" == claude ]]; then
    url="https://downloads.claude.ai/claude-code-releases/$version/linux-x64/claude"
    curl --fail --location --silent --show-error --retry 3 --proto '=https' "$url" -o "$out"
    printf '%s  %s\n' "$digest" "$out" | sha256sum --check --strict
  else
    binary=codex-x86_64-unknown-linux-musl
    archive="$out.tar.gz"
    url="https://github.com/openai/codex/releases/download/rust-v$version/$binary.tar.gz"
    curl --fail --location --silent --show-error --retry 3 --proto '=https' "$url" -o "$archive"
    printf '%s  %s\n' "$digest" "$archive" | sha256sum --check --strict
    tar -xOzf "$archive" "$binary" > "$out"
  fi
  chmod 755 "$out"
done <<'PINS'
claude 2.1.345 ae700e8ead0ca546017716bb07d708b13647de63e0cb9218eed14f3ec59139d6
claude 2.1.358 b4867406bbf4053e627d466a46dde08b509962e4f0cd240deefc08ed440617d5
codex 0.178.0 0509630fd2a65c6dd96b3bb6fdd7e3922c78899b324be86748f6fc3535b8705f
codex 0.180.0 5e71d014a798f154f0bf569f7b3b580b6506ddc3981fadbe8c7947c9bb8ea008
PINS
