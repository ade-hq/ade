#!/bin/sh
# A stand-in for a Python 3.12 interpreter and its venv and pip, for the provisioning test only. It
# records each call (arguments and the PIP_*, PYTHON* and Basic Memory variables it sees) in
# FAKE_PY_RECORD and creates what the real steps would leave: a venv with a python, and after the
# install the pinned program.
{
  echo "run"
  for a in "$@"; do printf 'arg: %s\n' "$(printf %s "$a" | tr '\n' '~')"; done
  env | grep -E '^(PIP_|HOME=|PYTHON|FASTEMBED_CACHE_PATH=|BASIC_MEMORY_)' | sort | sed 's/^/env: /'
  echo "end"
} >> "${FAKE_PY_RECORD:-/dev/null}"

case "$1" in
  -c)
    case "$2" in
      *sys.version_info*) [ "${FAKE_PY_OLD:-0}" = 1 ] && exit 3; exit 0 ;;
    esac
    ;;
  -m)
    case "$2" in
      venv)
        mkdir -p "$3/bin"
        cp "$0" "$3/bin/python"
        chmod +x "$3/bin/python"
        exit 0
        ;;
      pip)
        has_hashes=0; has_nodeps=0; lock=""
        prev=""
        for a in "$@"; do
          [ "$a" = "--require-hashes" ] && has_hashes=1
          [ "$a" = "--no-deps" ] && has_nodeps=1
          [ "$prev" = "-r" ] && lock="$a"
          prev="$a"
        done
        [ "$has_hashes" = 1 ] && [ "$has_nodeps" = 1 ] && [ -f "$lock" ] || exit 9
        printf '#!/bin/sh\nexit 0\n' > "$(dirname "$0")/basic-memory"
        chmod +x "$(dirname "$0")/basic-memory"
        exit 0
        ;;
    esac
    ;;
esac
exit 4
