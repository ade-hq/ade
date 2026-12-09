#!/usr/bin/env bash
set -euo pipefail

# Keep cargo-deny's named MPL-2.0 exceptions out of normal runtime dependencies.
for target in x86_64-unknown-linux-gnu x86_64-pc-windows-gnu aarch64-apple-darwin x86_64-apple-darwin; do
  runtime=$(cargo tree --locked --workspace --target "$target" --edges normal,no-proc-macro --prefix none)
  if grep -E '^(cssparser|cssparser-macros|dtoa-short|selectors) v' <<<"$runtime"; then
    echo "A build-only MPL-2.0 exception appears in the Rust runtime graph for $target" >&2
    exit 1
  fi
done
exec cargo deny --locked check licenses bans sources
