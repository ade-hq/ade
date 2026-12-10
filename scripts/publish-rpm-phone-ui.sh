#!/usr/bin/env bash
set -euo pipefail

repository=ade-hq/ade
site=https://app.adehq.dev
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)

die() {
  echo "$*" >&2
  exit 1
}

record_status() (
  : "${ADE_PHONE_UI_STATUS_FILE:?Set ADE_PHONE_UI_STATUS_FILE to the ops status document}"
  : "${SERVICE_RESULT:?Run --record-status from the systemd service}"
  status_file=$ADE_PHONE_UI_STATUS_FILE
  staging=$(mktemp -d "${status_file}.XXXXXXXX")
  trap 'rm -rf -- "$staging"' EXIT
  cp --preserve=mode -- "$status_file" "$staging/original"
  stamp=$(date '+%F %T %z')
  if [[ $SERVICE_RESULT == success ]]; then
    result="Last scan passed"
  else
    result="Last scan failed ($SERVICE_RESULT). See the service journal."
  fi
  awk -F '|' -v result="$result" -v stamp="$stamp" '
    $2 == " RPM phone UI publisher (ADE-68) " {
      $6 = " " result " `journalctl --user -u ade-phone-ui.service` "
      $8 = " " stamp " "
      found++
    }
    { print }
    END { if (found != 1) exit 1 }
  ' OFS='|' "$staging/original" > "$staging/updated" || die "Expected one ADE-68 row in $status_file"
  chmod --reference="$staging/original" "$staging/updated"
  cmp -s "$staging/original" "$status_file" || die "The status document changed during the update"
  mv -T -- "$staging/updated" "$status_file"
)

rpm_build_id() {
  local run=$1 attempt=$2 sha=$3
  gh run view --repo "$repository" --attempt "$attempt" --log "$run" |
    awk -v commit="$sha" '
      /ADE_BUILD_COMMIT: [0-9a-f]+$/ {
        if ($NF != commit) mismatch = 1
        stamped = 1
      }
      /the RPM [[:alnum:]._-]+-[1-9][0-9]* upgrades [^ ]+ and every release below it$/ {
        sub(/^.*the RPM /, "")
        sub(/ upgrades.*$/, "")
        if (rpm && rpm != $0) mismatch = 1
        rpm = $0
      }
      END {
        if (!stamped || !rpm || mismatch) exit 1
        print rpm "+" substr(commit, 1, 12)
      }
    '
}

http_status() {
  curl --disable --silent --show-error --connect-timeout 5 --max-time 20 \
    --output /dev/null --write-out '%{http_code}' "$@"
}

publish() (
  local sha=$1 build=$2
  if ! git -C "$ADE_PHONE_UI_REPO" cat-file -e "$sha^{commit}" 2>/dev/null; then
    git -C "$ADE_PHONE_UI_REPO" fetch --no-tags --no-write-fetch-head \
      "https://github.com/$repository.git" refs/heads/main || exit 1
  fi
  trap 'rm -rf -- "$checkout" || exit 1' EXIT
  trap 'exit 143' TERM
  trap 'exit 130' INT
  mkdir -- "$checkout" || exit 1
  git -C "$ADE_PHONE_UI_REPO" archive "$sha" | tar -x -C "$checkout" || exit 1

  cd -- "$checkout" || exit 1
  export TMPDIR="$checkout/.tmp"
  mkdir -p -- "$TMPDIR" || exit 1
  build_command=(bash -c 'bun install --frozen-lockfile && bash "$@"' bash
    "$script_dir/publish-phone-ui.sh" "$build" "$ADE_PHONE_UI_SSH_HOST")
  if [[ -n ${ADE_PHONE_UI_GATE_RUN:-} ]]; then
    node "$ADE_PHONE_UI_GATE_RUN" --queue-only --wait 90 --deadline 300 -- "${build_command[@]}"
  else
    "${build_command[@]}"
  fi
)

case ${1:-} in
  --record-status)
    [[ $# == 1 ]] || die "Usage: $0 --record-status"
    record_status
    exit
    ;;
  --dry-run) [[ $# == 1 ]] || die "Usage: $0 [--dry-run]" ;;
  '')
    [[ $# == 0 ]] || die "Usage: $0 [--dry-run]"
    : "${STATE_DIRECTORY:?Run the installed ade-phone-ui.service}"
    : "${ADE_PHONE_UI_REPO:?Set ADE_PHONE_UI_REPO to the repository checkout}"
    : "${ADE_PHONE_UI_SSH_HOST:?Set ADE_PHONE_UI_SSH_HOST to the publisher SSH alias}"
    exec 9> "$STATE_DIRECTORY/publish.lock"
    flock -n 9 || die 'Another phone UI scan holds the publisher lock'
    checkout=$STATE_DIRECTORY/checkout
    # Clean up an interrupted scan even if every remaining bundle already exists.
    rm -rf -- "$checkout"
    ;;
  *) die "Usage: $0 [--dry-run]" ;;
esac

export GH_PROMPT_DISABLED=1 GIT_TERMINAL_PROMPT=0
runs=$(gh run list --repo "$repository" --workflow rpm.yml --branch main --event push \
  --limit 20 --json databaseId,attempt,headSha,conclusion \
  --jq '[.[] | select(.conclusion == "success")][:10][] | [.databaseId, .attempt, .headSha] | @tsv')
if [[ -z $runs ]]; then
  echo 'No successful main RPM runs found'
  exit 0
fi

failed=0
probe=$(date +%s)
while IFS=$'\t' read -r run attempt sha; do
  if [[ ! $run =~ ^[0-9]+$ || ! $attempt =~ ^[0-9]+$ || ! $sha =~ ^[0-9a-f]{40}$ ]]; then
    die 'Unexpected RPM run metadata from GitHub'
  fi
  context="RPM run $run attempt $attempt ($sha)"
  if ! build=$(rpm_build_id "$run" "$attempt" "$sha"); then
    echo "$context: could not read the build ID from the RPM log" >&2
    failed=1
    continue
  fi
  url="$site/ui/${build//+/%2B}/app.js"
  # Give discovery its own cache key so a missing build cannot cache a 404 at the viewer URL.
  if ! status=$(http_status --head "$url?publisher-check=$probe"); then
    echo "$context: could not check $build" >&2
    failed=1
    continue
  fi
  if [[ $status == 200 ]]; then
    if status=$(http_status --head "$url") && [[ $status == 200 ]]; then
      echo "$context: skip $build (HTTP 200)"
    else
      echo "$context: $build is published but the viewer URL returned HTTP $status" >&2
      failed=1
    fi
  elif [[ ${1:-} == --dry-run ]]; then
    echo "$context: would publish $build (HTTP $status)"
  else
    echo "$context: publishing $build (HTTP $status)"
    if ! publish "$sha" "$build"; then
      echo "$context: publishing $build failed" >&2
      failed=1
    else
      # A fresh upload can still read a cached 404 at the viewer URL, so retry briefly.
      verified=no
      for try in 1 2 3 4 5; do
        if status=$(http_status "$url") && [[ $status == 200 ]]; then
          echo "$context: verified $url (HTTP 200)"
          verified=yes
          break
        fi
        echo "$context: verification check $try for $url returned HTTP ${status:-unknown}" >&2
        [[ $try == 5 ]] || sleep 2
      done
      if [[ $verified != yes ]]; then
        echo "$context: verification failed for $url (HTTP ${status:-unknown})" >&2
        failed=1
      fi
    fi
  fi
done <<< "$runs"
exit "$failed"
