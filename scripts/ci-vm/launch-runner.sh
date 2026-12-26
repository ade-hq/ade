#!/usr/bin/env bash
# The guest agent delivers GitHub's single-job JIT configuration on stdin.
set +x
set -euo pipefail
[[ $EUID == 0 ]]
umask 077
ulimit -c 0
scripts=$(cd "$(dirname "$0")" && pwd)
if [[ ${1:-} == --preflight ]]; then
  bash "$scripts/probe-listener-network.sh"
  # Exercise the listener's own settings write, with no credential in the envelope.
  jit=$(jq -nc '{".runner":("{\"Ephemeral\":true,\"DisableUpdate\":true}" | @base64)}' | base64 -w0)
else
  if ! normalized=$(
    exec 2>/dev/null
    base64 --decode | jq -cer '
      select(type == "object" and (.".runner" | type) == "string") as $envelope |
      ($envelope[".runner"] | @base64d | fromjson | select(type == "object")) as $settings |
      ($settings | if has("Ephemeral") then "Ephemeral"
        elif has("ephemeral") then "ephemeral" else null end) as $key |
      (if $key == null then null else $settings[$key] end) as $flag |
      if $flag == true or (($flag | type) == "string" and ($flag | ascii_downcase) == "true") then
        ["accepted", ($envelope | .[".runner"] = ($settings |
          del(.ephemeral, .disableUpdate) | .Ephemeral = true | .DisableUpdate = true | tojson | @base64) |
          tojson | @base64)]
      else
        ["refused", (if $key == null then "missing" else ($flag | type) end)]
      end | @tsv
    '
  ); then
    echo 'The one-job runner settings envelope was invalid.' >&2
    exit 1
  fi
  IFS=$'\t' read -r outcome field < <(printf '%s\n' "$normalized")
  unset normalized
  if [[ $outcome == refused ]]; then
    case $field in
      array | boolean | missing | null | number | object | string)
        printf 'The one-job runner flag was refused. Type: %s\n' "$field" >&2
        ;;
      *) echo 'The one-job runner settings envelope was invalid.' >&2 ;;
    esac
    exit 1
  fi
  [[ $outcome == accepted && -n $field ]] || exit 1
  jit=$field
  unset field
fi
cd /opt/ci-runner
install -d -o runner -g runner -m 0700 /var/lib/ci-runner
# Keep the live installation in the disposable guest. GitHub's listener
# writes dotfiles beside it, so root owns the copy until just before launch.
cp -a --reflink=auto . /var/lib/ci-runner/
chown -R runner:runner /var/lib/ci-runner
cd /var/lib/ci-runner
# The runner may write its session files, but cannot replace its worker while
# listening. The outer supervisor discards this VM after the single session.
mount --bind "$PWD/bin" "$PWD/bin"
mount -o remount,bind,ro "$PWD/bin"

echo 'The one-job runner configuration was accepted.'
export ACTIONS_RUNNER_INPUT_JITCONFIG=$jit
unset jit
# Forward only fixed startup messages. In particular, do not persist or
# forward configuration values or arbitrary listener exception messages.
shopt -s lastpipe
listening=false
status=0
runuser -u runner -- ./bin/Runner.Listener run </dev/null 2>&1 |
  while IFS= read -r line; do
    case $line in
      *'Connected to GitHub'*) echo 'The runner connected to GitHub.' ;;
      *'Listening for Jobs'*)
        listening=true
        echo 'The runner is listening for one job.'
        printf '\n%s\n' 'CI runner readiness: listening' >/dev/ttyS0
        ;;
      *'Running job:'*)
        echo 'The runner started its job.'
        printf '\n%s\n' 'CI runner readiness: job started' >/dev/ttyS0
        ;;
    esac
  done || status=$?
if ! $listening; then
  shopt -s nullglob
  logs=(_diag/Runner_*.log)
  awk -f "$scripts/runner-startup-error.awk" "${logs[@]}" </dev/null >&2
  if [[ ${1:-} == --preflight ]] && (( status != 0 )) &&
    runuser -u runner -- test -O .runner &&
    runuser -u runner -- test -w .runner &&
    runuser -u runner -- test -w _diag &&
    runuser -u runner -- mkdir _work &&
    ! runuser -u runner -- test -w bin; then
    echo 'The listener wrote its owned settings and diagnostics with bin read-only.'
    exit 0
  fi
  if (( status == 0 )); then status=1; fi
fi
exit "$status"
