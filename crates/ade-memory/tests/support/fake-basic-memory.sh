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

# Every path this program writes goes into FAKE_BM_WRITES first: the test explains each change in
# his config folder by this list and fails on any change it does not explain.
logw() { echo "$1" >> "${FAKE_BM_WRITES:-/dev/null}"; }

# projects.txt is the fake's model of his config.json entries and rows.txt of his database rows,
# both as `name|path` lines.
write_config() {
  tmp="$cfg/.config.json.tmp"
  logw "$tmp"
  {
    printf '{"projects": {'
    sep=""
    if [ -f "$cfg/projects.txt" ]; then
      while IFS='|' read -r n p; do
        printf '%s"%s": {"path": "%s", "mode": "local"}' "$sep" "$n" "$p"
        sep=", "
      done < "$cfg/projects.txt"
    fi
    printf '}, "auto_update": false, "database_backend": "sqlite"'
    root="$FAKE_BM_PROJECT_ROOT"
    if [ -f "$cfg/root.txt" ]; then root=$(cat "$cfg/root.txt"); fi
    if [ -n "$root" ]; then printf ', "project_root": "%s"' "$root"; fi
    printf '}\n'
  } > "$tmp"
  logw "$cfg/config.json"
  mv "$tmp" "$cfg/config.json"
}

if [ "$1" = project ] && [ "$2" = add ]; then
  name="$3"
  case "$name" in
    */*|..|.) exit 1 ;;
  esac
  folder="$4"
  [ "$5" = "--local" ] || { echo "missing --local" >&2; exit 2; }
  # The vendor's own writes are allowed: the test locks the folder against everyone else.
  [ -d "$cfg" ] && chmod -R u+w "$cfg" 2>/dev/null
  mkdir -p "$cfg"
  if [ -n "$FAKE_BM_PROJECT_ROOT" ]; then
    # The effective destination: `<project_root>/<name>` with links resolved, below the resolved root.
    root=$(readlink -f "$FAKE_BM_PROJECT_ROOT") || exit 1
    target="$root/$name"
    # BSD readlink -f requires the final component to exist.
    if [ -e "$target" ] || [ -L "$target" ]; then
      target=$(readlink -f "$target") || exit 1
    fi
    case "$target" in
      "$root"/*) folder="$target" ;;
      *) echo "outside project_root" >&2; exit 1 ;;
    esac
  fi
  # A database row of this name with no config entry is adopted with its own path.
  row=$(grep "^$name|" "$cfg/rows.txt" 2>/dev/null | head -n 1)
  if [ -n "$row" ] && ! grep -q "^$name|" "$cfg/projects.txt" 2>/dev/null; then
    folder=${row#*|}
    adopted=1
  fi
  mkdir -p "$folder"
  echo "folder: $folder" >> "${FAKE_BM_RECORD:-/dev/null}"
  logw "$folder"
  count=0
  if [ -f "$cfg/runs" ]; then count=$(cat "$cfg/runs"); fi
  count=$((count + 1))
  logw "$cfg/runs"
  echo "$count" > "$cfg/runs"
  registered="$folder"
  if [ -n "$FAKE_BM_REGISTER_AS" ]; then registered="$FAKE_BM_REGISTER_AS"; fi
  # Another of his processes rewrites config.json without the new entry, for the first N runs.
  if [ "$count" -gt "${FAKE_BM_DROP:-0}" ]; then
    logw "$cfg/projects.txt"
    echo "$name|$registered" >> "$cfg/projects.txt"
  elif [ -n "$FAKE_BM_RIVAL" ]; then
    # ... and that process set a `project_root` in the meantime.
    logw "$cfg/root.txt"
    echo "$cfg/rival-root" > "$cfg/root.txt"
  fi
  if [ -z "$adopted" ]; then
    logw "$cfg/rows.txt"
    echo "$name|$folder" >> "$cfg/rows.txt"
  fi
  write_config
  logw "$cfg/basic-memory.log"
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
