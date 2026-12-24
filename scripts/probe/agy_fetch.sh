#!/usr/bin/env bash
# Fetches the named versions from the vendor and checks each hash. Runs nothing of them.
set -euo pipefail
scratch=$1; shift
one() {
  read -r _ tool hash url < <(grep "^$2 " "$(dirname "$(readlink -f "$0")")/agy_versions.txt")
  mkdir -p "$1/agy/$2"
  curl -fsSL --retry 2 --max-time 150 -o "$1/agy/$2.tar.gz" "$url"
  echo "$hash  $1/agy/$2.tar.gz" | "$tool" --check --strict
  tar -xzf "$1/agy/$2.tar.gz" -C "$1/agy/$2" --no-same-owner antigravity
  rm "$1/agy/$2.tar.gz"
}
pids=()
for version in "$@"; do one "$scratch" "$version" & pids+=("$!"); done
for pid in "${pids[@]}"; do wait "$pid"; done
