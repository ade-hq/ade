# RPM phone UI publisher

The `ade-phone-ui.timer` user unit scans the ten latest successful `rpm.yml` push runs on `ade-hq/ade` main every five minutes. To preview the scan, run `bash scripts/publish-rpm-phone-ui.sh --dry-run` from the repository. The preview reads GitHub and the public phone site. Each result names the RPM run, source commit, core build ID and HTTP status.

The service needs an existing GitHub CLI login, Git, tar, curl, flock, Node and Bun. It also needs the release operator's SSH alias for the static host with noninteractive SSH and sudo. The service uses the workstation queue when configured with its `gate-run.mjs` path. It exports each missing build's exact commit with `git archive` into the service state directory, installs its locked dependencies and publishes the bundle. It removes the export after the build and clears any interrupted export at the start of the next scan.

Install from the merged source as the release operator. Create `$HOME/.config/ade-phone-ui/publisher.env` with these settings. Supply absolute paths and the SSH alias for the host that serves the phone UI.

| Setting                   | Value                                                                      |
| ------------------------- | -------------------------------------------------------------------------- |
| `ADE_PHONE_UI_REPO`        | Path to the existing ADE Git checkout                                      |
| `ADE_PHONE_UI_SSH_HOST`    | SSH alias for publishing                                                   |
| `ADE_PHONE_UI_STATUS_FILE` | Path to the operations status document                                     |
| `ADE_PHONE_UI_GATE_RUN`    | Path to the workstation's `gate-run.mjs` with `--queue-only`, if available  |

The status document needs this row under Scheduled jobs and watchers. The service updates the last result and timestamp after every activation.

```markdown
| RPM phone UI publisher (ADE-68) | systemd user unit `ade-phone-ui.service` | Every five minutes | none | Awaiting installation | development | pending |
```

```fish
install -d ~/.local/lib/ade-phone-ui ~/.config/ade-phone-ui ~/.config/systemd/user
install -m 0644 scripts/publish-rpm-phone-ui.sh scripts/publish-phone-ui.sh ~/.local/lib/ade-phone-ui/
install -m 0644 scripts/systemd/ade-phone-ui.service scripts/systemd/ade-phone-ui.timer ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now ade-phone-ui.timer
```

Use `systemctl --user list-timers ade-phone-ui.timer` to see the next activation and `journalctl --user -u ade-phone-ui.service` to see each build and its verification result. A failed scan appears in `systemctl --user status ade-phone-ui.service` and the status row. The next scan retries builds still missing. Use `systemctl --user disable --now ade-phone-ui.timer` to stop future scans.
