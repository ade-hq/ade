#!/usr/bin/env bash
set -euo pipefail

root=/srv/ade-stand
bundle=ui/dist
dry=0
target=

# The bundle is the only input copied into a public release. Reject hidden files,
# symlinks, source maps and unexpected file types instead of exposing them.
check_bundle() {
  [[ -d $bundle && ! -L $bundle && -f $bundle/index.html && ! -L $bundle/index.html ]] || { echo 'Missing built UI' >&2; exit 1; }
  while IFS= read -r -d '' entry; do
    relative=${entry#"$bundle"/}
    if [[ -L $entry || /$relative == */.* ]]; then
      echo "Unsafe bundle entry: $relative" >&2; exit 1
    fi
    if [[ -f $entry ]]; then
      case $relative in
        fonts/inter-OFL.txt|fonts/jetbrains-mono-OFL.txt|fonts/ade-terminal-icons-LICENSE.txt|fonts/ade-terminal-symbols-OFL.txt|*.html|*.js|*.css|*.svg|*.png|*.jpg|*.jpeg|*.webp|*.gif|*.ico|*.woff|*.woff2|*.ttf) ;;
        *) echo "Unexpected bundle file: $relative" >&2; exit 1 ;;
      esac
    elif [[ ! -d $entry ]]; then
      echo "Unexpected bundle entry: $relative" >&2; exit 1
    fi
  done < <(find "$bundle" -mindepth 1 -print0)
}

bundle_digest() {
  find "$bundle" -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | cut -d' ' -f1
}

# --check-bundle: the checks of a publication on the built UI, without a stand
# and without GitHub's variables; CI runs it on every full gate.
if [[ ${1:-} == --check-bundle && $# == 1 ]]; then
  check_bundle
  echo "Bundle ok: $(find "$bundle" -type f | wc -l) files, digest $(bundle_digest)"
  exit 0
elif [[ ${1:-} == --bundle-digest && $# == 1 ]]; then
  [[ -f $bundle/index.html ]] || { echo 'Missing built UI' >&2; exit 1; }
  bundle_digest
  exit 0
elif [[ ${1:-} == --dry-run && ${2:-} == --target && ${3:-} == main && $# == 3 ]]; then
  dry=1
  target=main
elif (( $# != 0 )); then
  echo 'Usage: publish-stand.sh [--dry-run --target main | --bundle-digest | --check-bundle]' >&2
  exit 2
fi
: "${GITHUB_REF:?}" "${GITHUB_SHA:?}" "${GITHUB_SERVER_URL:?}" "${GITHUB_REPOSITORY:?}" "${GITHUB_RUN_ID:?}"
if [[ $GITHUB_REF != refs/heads/* ]]; then
  echo 'Skip stand: ref is not a branch'
  exit 0
fi
branch=${GITHUB_REF#refs/heads/}
remote_head=$(git rev-parse --verify --quiet "refs/remotes/origin/$branch^{commit}") || {
  echo 'Skip stand: branch is absent from fetched remote refs'
  exit 0
}
if [[ $GITHUB_SHA != "$remote_head" ]]; then
  echo 'Skip stand: commit is not the fetched branch head'
  exit 0
fi
run_url="$GITHUB_SERVER_URL/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID"
if [[ -z $target ]]; then
  if [[ $branch == main ]]; then
    target=main
  else
    git rev-parse --verify refs/remotes/origin/main >/dev/null
    changed=$(git diff --name-only refs/remotes/origin/main...HEAD -- ui/)
    if [[ -z $changed ]]; then
      echo 'Skip stand: branch has no changes in ui/ against origin/main'
      exit 0
    fi
    slug=$(export LC_ALL=C; printf '%s' "$branch" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9]+/-/g; s/^-+//; s/-+$//' | cut -c1-40)
    hash=$(printf '%s' "$branch" | sha256sum | cut -c1-12)
    target="b/${slug:-branch}-$hash"
  fi
fi
check_bundle

release_id="$(date -u +%Y%m%dT%H%M%SZ)-${GITHUB_SHA:0:12}-${GITHUB_RUN_ID}-${GITHUB_RUN_ATTEMPT:-1}"
release="$root/releases/$target/$release_id"
time=$(date -u +'%Y-%m-%d %H:%M UTC')
export root target branch GITHUB_SHA run_url time
if (( ! dry )); then
  mkdir -p "$root/releases/$target" "$root/meta/b" "$root/b"
  exec 9>"$root/.publish.lock"
  flock 9
  [[ ! -e $release ]] || { echo 'Release already exists' >&2; exit 1; }
  mkdir "$release"
  cp -R --no-preserve=context,ownership "$bundle/." "$release/"
  link="$root/${target}.new.$$"
  ln -s "$(realpath --relative-to="$(dirname "$root/$target")" "$release")" "$link"
  mv -Tf "$link" "$root/$target"
  meta="$root/meta/$target.json"
  node -e 'const fs=require("fs"); const {branch,GITHUB_SHA,run_url,time}=process.env; fs.writeFileSync(process.argv[1],JSON.stringify({branch,commit:GITHUB_SHA,url:run_url,time}));' "$meta.tmp"
  mv -f "$meta.tmp" "$meta"
  for file in "$root"/meta/b/*.json; do
    [[ -f $file ]] || continue
    old_branch=$(node -e 'process.stdout.write(JSON.parse(require("fs").readFileSync(process.argv[1])).branch)' "$file")
    if ! git show-ref --verify --quiet "refs/remotes/origin/$old_branch"; then
      name=${file##*/}; name=${name%.json}
      rm -f "$root/b/$name" "$file"
      rm -rf "$root/releases/b/$name"
    fi
  done
  mapfile -t releases < <(find "$root/releases/$target" -mindepth 1 -maxdepth 1 -type d -printf '%f\n' | LC_ALL=C sort -r)
  for old in "${releases[@]:3}"; do rm -rf "$root/releases/$target/$old"; done
fi
printf 'Release: %s\nSymlink swap: %s -> %s (mv -T)\n' "$release" "$root/$target" "$release"
# Generate the same index in dry-run and publication mode; escape all metadata.
index=$(node <<'NODE'
const fs = require('fs');
const path = require('path');
const {root, target, branch, GITHUB_SHA, run_url, time} = process.env;
const read = p => { try { return JSON.parse(fs.readFileSync(p, 'utf8')); } catch (e) { if (e.code === 'ENOENT') return null; throw e; } };
const esc = s => String(s).replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const rows = new Map();
const main = read(path.join(root, 'meta/main.json'));
if (main) rows.set('main', main);
const dir = path.join(root, 'meta/b');
if (fs.existsSync(dir)) for (const name of fs.readdirSync(dir).filter(n => n.endsWith('.json')).sort()) rows.set('b/' + name.slice(0,-5), read(path.join(dir,name)));
rows.set(target, {branch, commit:GITHUB_SHA, url:run_url, time});
let html = '<!doctype html>\n<html lang="ru"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>adehq: стенд</title></head><body><main><h1>adehq: стенд</h1>\n';
for (const [key, row] of [...rows].sort(([a],[b]) => a === 'main' ? -1 : b === 'main' ? 1 : a.localeCompare(b))) {
  html += `<p><a href="${esc(key)}/">${esc(key === 'main' ? 'Основная версия' : row.branch)}</a><br>Коммит: ${esc(row.commit)}<br>Время: ${esc(row.time)}<br><a href="${esc(row.url)}">Запуск gate</a></p>\n`;
}
console.log(html + '</main></body></html>');
NODE
)
if (( dry )); then
  printf 'Index that would be written:\n%s\n' "$index"
else
  printf '%s\n' "$index" > "$root/index.html.tmp"
  mv -f "$root/index.html.tmp" "$root/index.html"
fi
