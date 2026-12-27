#!/usr/bin/env bash
set -euo pipefail

: "${GITHUB_ACTIONS:?requires the hosted macOS job}"
: "${RUNNER_TEMP:?requires the hosted macOS job}"
[[ $GITHUB_ACTIONS == true && $(uname -s) == Darwin ]]
umask 077
scratch=$(mktemp -d "$RUNNER_TEMP/ade-keychain-probe.XXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
sw_vers
source_file=scripts/ci/ade-1073-keychain-mark.c
clang -Wall -Wextra -Werror -Wno-deprecated-declarations -DWRITER \
  -framework Security -framework CoreFoundation "$source_file" -o "$scratch/write-fixture"
clang -Wall -Wextra -Werror -Wno-deprecated-declarations \
  -framework Security -framework CoreFoundation "$source_file" -o "$scratch/read-attributes"

writer=$scratch/write-fixture
reader=$scratch/read-attributes
primary=$scratch/probe-primary.keychain
duplicate=$scratch/probe-duplicate.keychain
account=claude-code-user
default_service='Claude Code-credentials'
folder_service() {
  local digest
  digest=$(printf '%s' "$1" | shasum -a 256)
  printf 'Claude Code-credentials-%s' "${digest:0:8}"
}
service_a=$(folder_service /ade-fixture/account-a)
service_b=$(folder_service /ade-fixture/account-b)
[[ $service_a != "$service_b" ]]

observe() {
  local label=$1
  shift
  observation=$("$reader" "$@")
  printf '%s\n%s\n' "$label" "$observation"
}

stamp() {
  [[ $observation == *'OSStatus=0 matches=1 '* ]] || return 1
  [[ $observation =~ (created=[^[:space:]]+\ modified=[^[:space:]]+) ]] || return 1
  printf '%s' "${BASH_REMATCH[1]}"
}

printf '%s\n' 'Creating disposable Keychains and writing dummy items'
"$writer" create "$primary"
"$writer" create "$duplicate"
"$writer" add "$primary" "$default_service" "$account" 'dummy default'
"$writer" add "$primary" "$service_a" "$account" 'dummy A'
"$writer" add "$primary" "$service_b" "$account" 'dummy B'
"$writer" add "$primary" "$service_a" fixture-decoy 'dummy decoy'
"$writer" add "$duplicate" "$service_a" "$account" 'dummy duplicate'
sleep 1.1

observe 'default service' "$primary" "$default_service" "$account"
[[ $observation == *'unlocked=1'* && $observation == *'usable=1'* ]]
observe 'account A before any change' "$primary" "$service_a" "$account"
[[ $observation == *'usable=1'* ]]
before_a=$(stamp)
observe 'account A unchanged on the second read' "$primary" "$service_a" "$account"
[[ $(stamp) == "$before_a" ]]
observe 'account B before the write to A' "$primary" "$service_b" "$account"
before_b=$(stamp)
observe 'missing entry' "$primary" "$service_a-missing" "$account"
[[ $observation == *'OSStatus=-25300 matches=0 '* && $observation == *'usable=0'* ]]
observe 'two matching entries in the explicit query scope' "$primary" "$service_a" "$account" "$duplicate"
[[ $observation == *'OSStatus=0 matches=2 '* && $observation == *'usable=0'* ]]

"$writer" update "$primary" "$service_a" "$account" 'dummy A updated'
observe 'A updated across a clock boundary' "$primary" "$service_a" "$account"
updated_a=$(stamp)
[[ $updated_a != "$before_a" && ${updated_a%% *} == "${before_a%% *}" ]]
observe 'B still unchanged' "$primary" "$service_b" "$account"
[[ $(stamp) == "$before_b" ]]
sleep 1.1
"$writer" delete "$primary" "$service_a" "$account"
"$writer" add "$primary" "$service_a" "$account" 'dummy A replaced'
observe 'A replaced across a clock boundary' "$primary" "$service_a" "$account"
replaced_a=$(stamp)
[[ ${replaced_a%% *} != "${updated_a%% *}" ]]

printf '%s\n' 'Same-tick writes and the timestamp eligibility check'
"$writer" same-tick "$primary" "$service_a" "$account"
"$writer" lock "$primary"
observe 'locked Keychain with interaction disabled, raw query' "$primary" "$service_a" "$account"
[[ $observation == *'unlocked=0'* ]]
printf '%s\n' 'locked Keychain: the lock gate makes the mark unavailable'
