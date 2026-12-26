#!/usr/bin/env bash
# Called by the worker before it loads any workflow steps or environment.
set -euo pipefail
[[ $# == 5 ]] || exit 1
event=$1 repository=$2 ref=$3 sha=$4 payload=$5
[[ $event == push && $repository == ade-hq/ade && $sha =~ ^[0-9a-f]{40}$ ]]
case $ref in
  refs/heads/real/ci-linux-probe) ;;
  refs/heads/main | refs/heads/full/* | refs/heads/real/*) exit 1 ;;
  refs/heads/?*) ;;
  *) exit 1 ;;
esac
[[ -f $payload ]]
# A push identifies its head repository in .repository. If an explicit head
# repository is supplied, require it to agree too.
/usr/bin/jq -e --arg repo "$repository" --arg ref "$ref" --arg sha "$sha" '
  .repository.full_name == $repo and .repository.fork == false and
  .ref == $ref and .after == $sha and .deleted == false and
  .pull_request == null and
  (if has("head_repository") then .head_repository.full_name == $repo else true end)
' "$payload" >/dev/null 2>&1
