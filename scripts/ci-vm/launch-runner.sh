#!/usr/bin/env bash
# The guest agent delivers GitHub's single-job JIT configuration on stdin.
set +x
set -euo pipefail
[[ $EUID == 0 ]]
umask 077
ulimit -c 0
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

if ! jit=$(
  base64 --decode |
    jq -ce '
      if type != "object" or (.".runner" | type) != "string" then error("expected runner settings") else . end |
      .[".runner"] |= (
        @base64d | fromjson |
        if (.Ephemeral // .ephemeral) == true then
          del(.disableUpdate) | .DisableUpdate = true
        else error("expected a one-job runner") end |
        tojson | @base64
      )
    ' |
    base64 -w0
) 2>/dev/null || [[ -z $jit ]]; then
  echo 'The one-job runner configuration was refused.' >&2
  exit 1
fi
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
        ;;
      *'Running job:'*) echo 'The runner started its job.' ;;
      *'Runner is not configured.'*) echo 'The listener did not load its configuration.' >&2 ;;
      *'Unauthorized'* | *'not authorized'*) echo 'GitHub rejected the runner session.' >&2 ;;
      *'error'* | *'Error'* | *'Exception'*) echo 'The runner listener reported an error.' >&2 ;;
    esac
  done || status=$?
if ! $listening; then
  if grep -qF 'Runner OAuth token has been revoked. Shutting down.' _diag/Runner_*.log 2>/dev/null; then
    echo 'The runner stopped because its OAuth session was revoked.' >&2
  fi
  echo 'The runner exited before listening for a job.' >&2
  if (( status == 0 )); then status=1; fi
fi
exit "$status"
