#!/usr/bin/env bash
# Poll the configured origin of a private bare repository. The operator seeds
# current with the holding page before starting the timer.
set -euo pipefail
if [[ $# != 2 || $1 != /* || $2 != /* || $EUID == 0 ]]; then
  echo 'Usage as the site user: publish-site.sh /absolute/repo.git /absolute/web-root' >&2
  exit 2
fi
repo=$1
root=$2
umask 022
mkdir -p "$root"/{releases,meta}
exec 9>"$root/.publish.lock"
flock -n 9 || exit 0

sha=
phase=remote
work=
stage=
status=$root/meta/status.json
write_status() {
  # Only fixed labels and a Git object id may appear on the public endpoint.
  jq -cn --arg result "$1" --arg sha "$sha" --arg phase "$phase" \
    '{result:$result,sha:$sha,phase:$phase,at:(now|todateiso8601)}' > "$status.tmp"
  mv -Tf "$status.tmp" "$status"
}
finish() {
  local rc=$?
  if (( rc != 0 )); then
    write_status failed || true
    case $phase in
      manifest|build|validate) printf '%s %s\n' "$sha" "$phase" > "$root/meta/failed" ;;
    esac
    printf 'Site publication failed during %s\n' "$phase" >&2
  fi
  if [[ -n $work ]]; then rm -rf -- "$work"; fi
  if [[ -n $stage ]]; then rm -rf -- "$stage"; fi
}
trap finish EXIT
trap 'exit 1' TERM INT

# An empty repository is normal. Network and authentication errors are not.
if ref=$(git -C "$repo" ls-remote --exit-code origin refs/heads/main 2>/dev/null); then
  sha=${ref%%[[:space:]]*}
  [[ $sha =~ ^[0-9a-f]{40}$ ]]
else
  rc=$?
  if (( rc != 2 )); then exit "$rc"; fi
  write_status waiting
  exit 0
fi
if [[ -f $root/meta/failed ]]; then
  read -r rejected reason < "$root/meta/failed"
  if [[ $rejected == "$sha" ]]; then
    phase=$reason
    write_status failed
    exit 0
  fi
  rm -f "$root/meta/failed"
fi
if [[ $(readlink "$root/current" || true) == releases/*-"$sha" && -s $root/current/index.html ]]; then
  phase=current
  write_status published
  exit 0
fi

phase=fetch
git -C "$repo" fetch --quiet --depth=1 --no-tags origin refs/heads/main 2>/dev/null
sha=$(git -C "$repo" rev-parse --verify 'FETCH_HEAD^{commit}')
work=$(mktemp -d)
git -C "$repo" archive "$sha" | tar -x -C "$work"
out=$work

phase=manifest
if [[ -e $work/package.json || -L $work/package.json ]]; then
  [[ -f $work/package.json && ! -L $work/package.json ]]
  build=$(jq -er 'if type != "object" then error("invalid manifest")
                  elif .scripts.build == null then "static"
                  elif (.scripts.build | type == "string" and length > 0) then "build"
                  else error("invalid build") end' "$work/package.json" 2>/dev/null)
  if [[ $build == build ]]; then
    [[ -f $work/bun.lock || -f $work/bun.lockb ]]
    # Package scripts can read the source tree, but not the deploy key,
    # previous releases, or other users' homes on the build machine.
    phase=build
    timeout -k 10s 600s bwrap --unshare-all --share-net --die-with-parent --new-session \
      --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
      --ro-bind /etc/resolv.conf /etc/resolv.conf --ro-bind /etc/hosts /etc/hosts \
      --proc /proc --dev /dev --tmpfs /tmp --dir /tmp/home --bind "$work" /work --chdir /work \
      --clearenv --setenv PATH /usr/local/bin:/usr/bin --setenv HOME /tmp/home \
      /bin/bash -ec 'bun install --frozen-lockfile && bun run build' >/dev/null 2>&1
    out=$work/dist
  fi
fi

phase=validate
[[ -d $out && ! -L $out && -f $out/index.html && ! -L $out/index.html && -s $out/index.html ]]
stage=$(mktemp -d "$root/.stage.XXXXXXXX")
rsync -rlp --exclude='.*' --exclude=node_modules --exclude=/_deploy \
  --exclude='*.pem' --exclude='*.key' --chmod=D755,F644 "$out/" "$stage/"
link=$(find "$stage" -type l -print -quit)
[[ -z $link ]]
chmod 755 "$stage"

phase=publish
release="releases/$(date -u +%Y%m%dT%H%M%S%N)-$sha"
mv -T "$stage" "$root/$release"
stage=
ln -sfn "$release" "$root/current.new"
mv -Tf "$root/current.new" "$root/current"
write_status published

# Keep the live directory and the four newest other releases, even after
# a clock correction. The separately seeded holding page is never pruned.
mapfile -t previous < <(find "$root/releases" -mindepth 1 -maxdepth 1 -type d \
  -name '[0-9]*-*' ! -path "$root/$release" -print | LC_ALL=C sort -r)
for old in "${previous[@]:4}"; do rm -rf -- "$old"; done
