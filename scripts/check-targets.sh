#!/usr/bin/env bash
set -euo pipefail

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
