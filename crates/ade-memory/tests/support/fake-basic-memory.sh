#!/bin/sh
# A stand-in for the vendor's `basic-memory` program, for tests only. It records how it was started
# (arguments, the environment it cares about, whether stdin and stdout are terminals) in the file
# FAKE_BM_RECORD, and does in BASIC_MEMORY_CONFIG_DIR what the contract says the real one does.
cfg="$BASIC_MEMORY_CONFIG_DIR"

{
  echo "run: $*"
  if [ -t 0 ]; then echo "stdin_tty=1"; else echo "stdin_tty=0"; fi
  if [ -t 1 ]; then echo "stdout_tty=1"; else echo "stdout_tty=0"; fi
  env | grep -E '^(BASIC_MEMORY_|HF_HUB_OFFLINE=|FASTEMBED_CACHE_PATH=|ADE_MEMORY_)' | sort | sed 's/^/env: /'
  echo "end"
} >> "${FAKE_BM_RECORD:-/dev/null}"

write_config() {
  tmp="$cfg/.config.json.tmp"
  {
    printf '{"projects": {'
    sep=""
    if [ -f "$cfg/projects.txt" ]; then
      while read -r n; do
        printf '%s"%s": {"path": "%s/notes/%s", "mode": "local"}' "$sep" "$n" "$cfg" "$n"
        sep=", "
      done < "$cfg/projects.txt"
    fi
    printf '}, "auto_update": false, "database_backend": "sqlite"'
    if [ -n "$FAKE_BM_PROJECT_ROOT" ]; then printf ', "project_root": "%s"' "$FAKE_BM_PROJECT_ROOT"; fi
    printf '}\n'
  } > "$tmp"
  mv "$tmp" "$cfg/config.json"
}

if [ "$1" = project ] && [ "$2" = add ]; then
  name="$3"
  folder="$4"
  [ "$5" = "--local" ] || { echo "missing --local" >&2; exit 2; }
  # The vendor's own writes are allowed: the test locks the folder against everyone else.
  [ -d "$cfg" ] && chmod -R u+w "$cfg" 2>/dev/null
  mkdir -p "$cfg"
  if [ -n "$FAKE_BM_PROJECT_ROOT" ]; then folder="$FAKE_BM_PROJECT_ROOT/$name"; fi
  mkdir -p "$folder"
  echo "folder: $folder" >> "${FAKE_BM_RECORD:-/dev/null}"
  count=0
  if [ -f "$cfg/runs" ]; then count=$(cat "$cfg/runs"); fi
  count=$((count + 1))
  echo "$count" > "$cfg/runs"
  # Another of his processes rewrites config.json without the new entry, for the first N runs.
  if [ "$count" -gt "${FAKE_BM_DROP:-0}" ]; then echo "$name" >> "$cfg/projects.txt"; fi
  write_config
  echo "row $name" >> "$cfg/memory.db"
  echo "run $count" >> "$cfg/basic-memory.log"
  chmod -R a-w "$cfg"
  exit 0
fi

if [ "$1" = mcp ] && [ "$2" = "--project" ]; then
  name="$3"
  notes=$(tr -d '\n ' < "$cfg/config.json" | grep -o "\"$name\":{[^}]*}" | sed 's/.*"path":"\([^"]*\)".*/\1/' | head -n 1)
  [ -n "$notes" ] || { echo "No project found named: $name" >&2; exit 3; }
  mkdir -p "$notes"
  while IFS= read -r line; do
    cmd=${line%% *}
    rest=${line#* }
    case "$cmd" in
      write)
        title=${rest%% *}
        text=${rest#* }
        printf '%s\n' "$text" > "$notes/$title.md"
        echo ok
        ;;
      read)
        if [ -f "$notes/$rest.md" ]; then cat "$notes/$rest.md"; else echo notfound; fi
        ;;
      search)
        found=$(grep -l -F -- "$rest" "$notes"/*.md 2>/dev/null | sed 's|.*/||; s|\.md$||')
        if [ -n "$found" ]; then echo "$found"; else echo none; fi
        ;;
      *) echo unknown ;;
    esac
  done
  exit 0
fi

echo "unexpected arguments: $*" >&2
exit 2
