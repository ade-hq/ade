#!/bin/sh
set -eu

# ADE's per-launch config passes the same binary, source, and event to the hook.
forwarder=$1
source=$2
shift 2
exec "$forwarder" --ade-hook "$source" "$@"
