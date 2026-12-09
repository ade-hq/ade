# ADE CI VM

How the maintainers' self-hosted Linux runners, `ade-ci-01` and `ade-ci-02`, are prepared. No GitHub-hosted runner runs ADE's workflows. Until hosted CI is in place, `ade-hq/ade` has no runner and GitHub Actions is turned off there: the gate runs in the maintainers' development repository on the same tree before each update of `ade-hq/ade`. The steps below apply to `ade-hq/ade` once hosted CI is set up.

## Order and ownership

1. A maintainer creates each runner VM from a Fedora Server 44 image: no GPU, one job at a time, outbound HTTPS only, no public route to it.
2. A maintainer copies `provision.sh` to the VM and runs it as root. On the runner that serves the demo stand it takes the network allowed to reach the stand, `provision.sh <network/prefix>`; on the other it takes `--without-stand`. It installs Fedora packages and pinned tools, creates the unprivileged `runner` user, sets subordinate UID and GID ranges, enables lingering for rootless Podman, and installs rustup under that user. The repository's `rust-toolchain.toml` selects the toolchain, components and Windows and macOS cross targets. Cargo binaries are in `/home/runner/.cargo/bin`.
3. A repository admin supplies a short-lived repository registration token on stdin to `runner.sh install <name>` as root on the VM. Keep the token out of command arguments, shell history, files and logs. The official runner reads it through `ACTIONS_RUNNER_INPUT_TOKEN`. Both VMs register with `self-hosted`, `linux`, `x64` and `ade-ci`. The script adds `ade-stand` on `ade-ci-01` and starts the service as the unprivileged `runner` user.
4. A repository admin checks self-hosted billing, enables Actions, and checks the runners and the workflow. Repository rules require `gate` on `main`. The local hook below is not a server-side enforcement mechanism.

For step 3, copy `runner.sh` to `/usr/local/sbin/ade-runner.sh` on the VM with root ownership and executable permissions. The VM's login user needs passwordless sudo (check with `sudo -n true`); the pipe requires it. With `<host>` an SSH host entry for the VM, run:

```sh
gh api -X POST repos/ade-hq/ade/actions/runners/registration-token --jq .token | ssh <host> sudo -n /usr/local/sbin/ade-runner.sh install ade-ci-01
```

For `ade-ci-02`, use its SSH host and pass `ade-ci-02`. Registration requires the runner name.

Installation also sets the runner's job-started hook (`/usr/local/lib/ade/job-started.sh`, through `ACTIONS_RUNNER_HOOK_JOB_STARTED` in the runner's `.env`). It fails every job before its first step unless the job comes from a push or from a pull request whose head is in `ade-hq/ade` itself, the two events the workflow policy allows. A pull request from a fork can edit the workflow file and drop the workflow's own guard, but not this hook. On a runner installed before the hook existed, `runner.sh hook` adds it and restarts the service. On SELinux hosts, installation configures a persistent `bin_t` file-context rule for `runsvc.sh` and restores its label before startup. The pinned version and checksum cover the initial download. Runner auto-update remains enabled.

## Rebuild and health

Rebuild from a fresh authorized clone and repeat the ordered steps. Deregister the old runner first when possible. On the VM check the service with `systemctl status 'actions.runner.*'`, inspect the runner in repository settings, and check `bun --version`, `gitleaks version`, `cargo-deny --version`, and `runuser -u runner -- /home/runner/.cargo/bin/rustup show`. Confirm the gate and a headless Weston or Xvfb job on the VM after Actions is enabled; package installation alone proves neither. The official Playwright image and job-specific compositor setup belong to the workflow, not this provisioning script. Apple cross checks may require an SDK for individual crates.

To remove, a repository admin obtains a repository **removal** token and supplies it on stdin to `runner.sh remove` on the VM as root. It attempts to stop and uninstall the service even if it is already absent, deletes the `runsvc.sh` SELinux file-context rule and restores its default label if the file exists and SELinux is enabled, then deregisters the runner; the directory is retained for inspection. If registration or removal fails, inspect state before retrying and do not expose token values.

## Merge guard

In the merging maintainer's checkout only, enable the hook with `git config core.hooksPath .githooks`. Before pushing main, set `ADE_REVIEWED_SHA` to the full SHA actually approved by the reviewer. The hook checks each main push, rejects deletion, and requires the advertised remote SHA to be a known ancestor of the pushed commit. A direct dry run is `node scripts/merge-guard.mjs --dry-run <head> <reviewed-sha>`. It prints a fast-forward merge command when the latest `gate` check succeeded on the exact reviewed head, the worktree is clean, and the GitHub Actions job ran on `ade-ci-01` or `ade-ci-02` with `self-hosted` and `ade-ci` labels outside the GitHub-hosted runner group. The maintainer supplies the reviewer attestation. A merge commit created after a branch gate requires its own gate before push. The repository rules enforce the required check on GitHub.

## Pinned downloads

Release links and hashes read 2026-12-08 from the official release asset metadata or Rust's official checksum file. Fedora packages come from configured Fedora repositories; rustup verifies its downloaded toolchains with upstream checksums.

| Artifact              | Version | SHA-256                                                            | Release                                                                                        |
| --------------------- | ------- | ------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------- |
| runner Linux x64      | 2.338.2 | `baebf204307bac6193480852732f0aba2ae97b6c5597c244f4d5558390147c40` | https://github.com/actions/runner/releases/tag/v2.338.2                                        |
| gitleaks Linux x64    | 8.30.1  | `551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb` | https://github.com/gitleaks/gitleaks/releases/tag/v8.30.1                                      |
| cargo-deny Linux musl | 0.22.3  | `f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c` | https://github.com/EmbarkStudios/cargo-deny/releases/tag/0.22.3                                |
| Bun Linux x64         | 1.4.5   | `94559b3b528995a49452f9f2404cec74f2efd7d06e0a000a8cd214b02c3666eb` | https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5                                         |
| rustup-init Linux x64 | 1.29.3  | `b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55` | https://static.rust-lang.org/rustup/archive/1.29.3/x86_64-unknown-linux-gnu/rustup-init.sha256 |

Tauri Fedora package reference: https://v2.tauri.app/start/prerequisites/. Runner input behavior: https://github.com/actions/runner/blob/v2.338.2/src/Runner.Listener/CommandSettings.cs.

## Stand

After a green gate on a push to `main`, the publish job runs on the runner labelled `ade-stand`. It rebuilds the UI at the same commit with the pinned tools and lockfile, checks the bundle digest against the gate's build, and publishes it with `scripts/publish-stand.sh`.
