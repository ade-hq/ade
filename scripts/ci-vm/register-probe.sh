#!/usr/bin/env bash
# Run on the operator's machine using its existing GitHub login.
set +x
set -euo pipefail
[[ $# -ge 5 && $4 == -- ]] || {
  echo 'Usage: register-probe.sh GROUP_ID NAME LABEL -- REMOTE_COMMAND...' >&2
  exit 2
}
group=$1 name=$2 label=$3
shift 4
[[ $group =~ ^[1-9][0-9]*$ && $name =~ ^ci-probe-[a-z0-9-]+$ ]]
[[ $label == ci-linux-probe-a || $label == ci-linux-probe-b ]]

endpoint="orgs/ade-hq/actions/runner-groups/$group"
workflow='ade-hq/ade/.github/workflows/ci-linux-probe.yml@refs/heads/real/ci-linux-probe'
gh api "$endpoint" | jq -e --arg workflow "$workflow" '
  .name == "ci-linux" and .visibility == "selected" and
  .allows_public_repositories == true and .restricted_to_workflows == true and
  .selected_workflows == [$workflow]
' >/dev/null
gh api "$endpoint/repositories" | jq -e '
  .total_count == 1 and [.repositories[].full_name] == ["ade-hq/ade"]
' >/dev/null

jq -nc --argjson group "$group" --arg name "$name" --arg label "$label" \
  '{runner_group_id:$group, name:$name, labels:[$label], work_folder:"_work"}' |
  gh api --method POST orgs/ade-hq/actions/runners/generate-jitconfig --input - --jq .encoded_jit_config |
  "$@"
