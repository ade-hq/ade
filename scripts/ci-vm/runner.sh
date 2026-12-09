#!/usr/bin/env bash
set -euo pipefail
[[ $EUID == 0 ]] || { echo 'Run as root on the CI VM' >&2; exit 1; }
[[ $(uname -m) == x86_64 ]] || { echo 'Expected x86_64' >&2; exit 1; }
command -v runuser >/dev/null
id runner >/dev/null
runner_dir=/home/runner/actions-runner
selinux_path='/home/runner/actions-runner/runsvc\.sh'
has_fcontext() {
  FCONTEXT_PATH=$1 awk '$1 == ENVIRON["FCONTEXT_PATH"] { found=1 } END { exit !found }' <<< "$rules"
}
hook=/usr/local/lib/ade/job-started.sh
# The runner runs this before every job and fails the job on a non-zero exit.
# A fork's pull request can edit the workflow and drop its guard, not this
# file: only pushes and pull requests whose head is in the repository itself
# run on this machine, the two events the workflow policy allows.
install_hook() {
  install -d -m 0755 /usr/local/lib/ade
  cat > "$hook.tmp" <<'HOOK'
#!/usr/bin/env bash
set -euo pipefail
case ${GITHUB_EVENT_NAME:-} in
  push) exit 0 ;;
  pull_request)
    head=$(jq -r '.pull_request.head.repo.full_name // empty' "${GITHUB_EVENT_PATH:?}")
    if [[ -n $head && ${head,,} == "${GITHUB_REPOSITORY,,}" ]]; then exit 0; fi
    echo "Refused on this runner: the pull request head ${head:-(deleted fork)} is outside ${GITHUB_REPOSITORY:-the repository}" >&2
    exit 1 ;;
  *)
    echo "Refused on this runner: event ${GITHUB_EVENT_NAME:-unknown} does not run here" >&2
    exit 1 ;;
esac
HOOK
  chmod 0755 "$hook.tmp"
  mv -f "$hook.tmp" "$hook"
  touch "$runner_dir/.env"
  sed -i '/^ACTIONS_RUNNER_HOOK_JOB_STARTED=/d' "$runner_dir/.env"
  echo "ACTIONS_RUNNER_HOOK_JOB_STARTED=$hook" >> "$runner_dir/.env"
  chown runner:runner "$runner_dir/.env"
}
read_token() {
  if [[ -t 0 ]]; then
    IFS= read -rs ACTIONS_RUNNER_INPUT_TOKEN || true
    echo >&2
  else
    IFS= read -r ACTIONS_RUNNER_INPUT_TOKEN || true
  fi
}
case ${1:-} in
  install)
    (( $# == 2 )) || { echo 'Usage: runner.sh install <name>' >&2; exit 2; }
    name=$2
    case $name in
      ade-ci-01) labels=ade-ci,ade-stand ;;
      ade-ci-02) labels=ade-ci ;;
      *) echo 'Expected runner name ade-ci-01 or ade-ci-02' >&2; exit 2 ;;
    esac
    [[ ! -e $runner_dir/.runner ]] || { echo 'Runner already configured' >&2; exit 1; }
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    curl --fail --location --silent --show-error https://github.com/actions/runner/releases/download/v2.338.2/actions-runner-linux-x64-2.338.2.tar.gz -o "$work/runner.tar.gz"
    echo "baebf204307bac6193480852732f0aba2ae97b6c5597c244f4d5558390147c40  $work/runner.tar.gz" | sha256sum --check --status || { echo 'Runner checksum failed' >&2; exit 1; }
    install -d -o runner -g runner -m 0755 "$runner_dir"
    tar -xzf "$work/runner.tar.gz" -C "$runner_dir" --no-same-owner
    chown -R runner:runner "$runner_dir"
    if selinuxenabled; then
      rules=$(semanage fcontext -l -C)
      if has_fcontext "$selinux_path"; then
        semanage fcontext -m -t bin_t "$selinux_path"
      else
        semanage fcontext -a -t bin_t "$selinux_path"
      fi
    fi
    read_token
    [[ -n $ACTIONS_RUNNER_INPUT_TOKEN ]] || { echo 'Registration token required on stdin' >&2; exit 1; }
    export ACTIONS_RUNNER_INPUT_TOKEN
    export PATH="/home/runner/.cargo/bin:$PATH"
    cd "$runner_dir"
    runuser -u runner -- ./config.sh --unattended --url https://github.com/ade-hq/ade --name "$name" --labels "$labels"
    unset ACTIONS_RUNNER_INPUT_TOKEN
    install_hook
    ./svc.sh install runner
    if selinuxenabled; then
      restorecon "$runner_dir/runsvc.sh"
    fi
    ./svc.sh start
    echo 'Registered repository runner and started its systemd service'
    ;;
  remove)
    [[ -f $runner_dir/.runner ]] || { echo 'Runner is not configured' >&2; exit 1; }
    read_token
    [[ -n $ACTIONS_RUNNER_INPUT_TOKEN ]] || { echo 'Removal token required on stdin' >&2; exit 1; }
    export ACTIONS_RUNNER_INPUT_TOKEN
    export PATH="/home/runner/.cargo/bin:$PATH"
    cd "$runner_dir"
    ./svc.sh stop || true
    ./svc.sh uninstall || true
    if selinuxenabled; then
      rules=$(semanage fcontext -l -C)
      if has_fcontext "$selinux_path"; then
        semanage fcontext -d "$selinux_path"
      fi
      if [[ -e $runner_dir/runsvc.sh ]]; then
        restorecon "$runner_dir/runsvc.sh"
      fi
    fi
    runuser -u runner -- ./config.sh remove --unattended
    unset ACTIONS_RUNNER_INPUT_TOKEN
    echo 'Removed repository runner and its service; files remain for inspection'
    ;;
  hook)
    [[ -f $runner_dir/.runner ]] || { echo 'Runner is not configured' >&2; exit 1; }
    install_hook
    cd "$runner_dir"
    ./svc.sh stop
    ./svc.sh start
    echo 'Installed the job hook and restarted the runner service'
    ;;
  *) echo 'Usage: runner.sh install <name> | hook | remove (tokens on stdin)' >&2; exit 1 ;;
esac
