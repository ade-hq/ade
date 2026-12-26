#!/usr/bin/env bash
# The guest agent delivers GitHub's single-job JIT configuration on stdin.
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

jit=$(
  base64 --decode |
    jq -ce '
      .[".runner"] |= (
        @base64d | fromjson |
        if (.Ephemeral // .ephemeral) == true then
          del(.disableUpdate) | .DisableUpdate = true
        else error("expected a one-job runner") end |
        tojson | @base64
      )
    ' |
    base64 -w0
) 2>/dev/null
[[ -n $jit ]]
export ACTIONS_RUNNER_INPUT_JITCONFIG=$jit
unset jit
exec runuser -u runner -- ./bin/Runner.Listener run
