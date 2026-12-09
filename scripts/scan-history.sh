#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
if [[ $(git rev-parse --is-shallow-repository) != false ]]; then
  echo "Gitleaks requires full Git history" >&2
  exit 1
fi
exec gitleaks git --config "$root/.gitleaks.toml" --redact=100 --log-opts=HEAD .
