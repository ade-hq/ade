#!/usr/bin/env bash
set -euo pipefail

# ring (TLS) and blake3 (hashing), both through iroh for the remote endpoint of ADE-43a, compile C
# that includes headers from Apple's SDK (<TargetConditionals.h>, <assert.h>, <string.h>); the
# Linux runner has none. Both build without a sysroot with ring's own wasm32 flags, and a stub
# supplies what they read: two target macros, assert and three string declarations.
# The Apple checks only type-check: nothing is linked for macOS here.
# A fixed path keeps the flags, and so cargo's build cache, the same from run to run.
target_dir=${CARGO_TARGET_DIR:-target}
[[ $target_dir == /* ]] || target_dir="$(pwd)/$target_dir"
apple_stub="$target_dir/apple-check-stub"
mkdir -p "$apple_stub"
printf '#pragma once\n#define TARGET_OS_MAC 1\n#define TARGET_OS_OSX 1\n#define TARGET_OS_IPHONE 0\n' \
  >"$apple_stub/TargetConditionals.h"
printf '#pragma once\n#define assert(expression) ((void)0)\n' >"$apple_stub/assert.h"
printf '%s\n' '#pragma once' '#include <stddef.h>' \
  'void *memcpy(void *, const void *, size_t);' \
  'void *memset(void *, int, size_t);' \
  'int memcmp(const void *, const void *, size_t);' >"$apple_stub/string.h"
apple_cflags="-nostdlibinc -ffreestanding -DRING_CORE_NOSTDLIBINC=1 -isystem $apple_stub"
export CFLAGS_aarch64_apple_darwin="${CFLAGS_aarch64_apple_darwin:-$apple_cflags}"
export CFLAGS_x86_64_apple_darwin="${CFLAGS_x86_64_apple_darwin:-$apple_cflags}"

for target in x86_64-pc-windows-gnu aarch64-apple-darwin x86_64-apple-darwin; do
  libdir=$(rustc --print target-libdir --target "$target")
  if ! compgen -G "$libdir/libstd-*.rlib" >/dev/null; then
    if [[ ${CI:-} == true ]]; then
      echo "Required Rust target missing: $target" >&2
      exit 1
    fi
    echo "Skipping cross-check for $target: Rust target is not installed"
    continue
  fi

  if [[ $target == x86_64-pc-windows-gnu ]]; then
    cargo clippy --locked --workspace --all-targets --target "$target" -- -D warnings
  else
    # objc2's C helper requires a Mach-O compiler and archiver, with no Apple SDK.
    if [[ $(uname -s) != Darwin ]]; then
      export CC_aarch64_apple_darwin=${CC_aarch64_apple_darwin:-clang}
      export CC_x86_64_apple_darwin=${CC_x86_64_apple_darwin:-clang}
      export AR_aarch64_apple_darwin=${AR_aarch64_apple_darwin:-llvm-ar}
      export AR_x86_64_apple_darwin=${AR_x86_64_apple_darwin:-llvm-ar}
      # ade-core builds SQLite from its bundled C source, which needs the Apple SDK's headers.
      # With this, libsqlite3-sys takes the same bundled Rust bindings without compiling SQLite:
      # a check links nothing, and the native macOS job builds and links SQLite for real.
      export LIBSQLITE3_SYS_USE_PKG_CONFIG=1
    fi
    cargo check --locked --workspace --all-targets --target "$target"
    cargo clippy --locked --workspace --all-targets --target "$target" -- -D warnings
  fi
done
