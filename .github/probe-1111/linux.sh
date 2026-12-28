#!/usr/bin/env bash
set -euo pipefail
probe_root=$1
printf %s disposable-fixture | gnome-keyring-daemon --daemonize --unlock --components=secrets \
  --control-directory="$probe_root/keyring" >/dev/null
gdbus wait --session --timeout=10 org.freedesktop.secrets
gdbus call --session --dest org.freedesktop.secrets --object-path /org/freedesktop/secrets \
  --method org.freedesktop.Secret.Service.SetAlias default \
  /org/freedesktop/secrets/collection/login >/dev/null
exec "$2" "$3" "$4" "$probe_root/claude" "$5" "$6" "$probe_root/scratch"
