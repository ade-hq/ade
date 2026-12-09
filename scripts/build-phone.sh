#!/usr/bin/env bash
set -euo pipefail

build=${1:-}
if [[ ! "$build" =~ ^[a-zA-Z0-9][a-zA-Z0-9._+-]{0,127}$ ]]; then
  echo "Usage: bash scripts/build-phone.sh <core build id>" >&2
  exit 2
fi
[[ "$build" != *-dev+unknown ]] || build=dev

work="$PWD/.tmp"
site="$work/phone-site"
tool_dir="$work/phone-tools"
mkdir -p "$work" "$tool_dir" artifacts/phone
export TMPDIR="$work"

fetch_tool() {
  local url=$1 digest=$2 member=$3 output=$4
  if [[ ! -x "$output" ]]; then
    local archive
    archive=$(mktemp "$tool_dir/download.XXXXXX")
    curl --fail --silent --show-error --location --retry 2 --output "$archive" "$url" &&
      sha256sum --check --status <<< "$digest  $archive" &&
      tar --extract --gzip --to-stdout --file "$archive" "$member" > "$output" ||
      { rm -f "$archive" "$output"; return 1; }
    rm -f "$archive"
    chmod +x "$output"
  fi
}

# The CLI's version must agree with wasm-bindgen in Cargo.lock.
bindgen=0.2.130
bindgen_asset="wasm-bindgen-$bindgen-x86_64-unknown-linux-musl"
bindgen_cli="$tool_dir/wasm-bindgen-$bindgen"
fetch_tool "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$bindgen/$bindgen_asset.tar.gz" \
  9687f3bb551b9f66f37ed32a40d7913a00f7962db653054e56857bc306c3227f "$bindgen_asset/wasm-bindgen" "$bindgen_cli"

binaryen=130
opt="$tool_dir/wasm-opt-$binaryen"
fetch_tool "https://github.com/WebAssembly/binaryen/releases/download/version_$binaryen/binaryen-version_$binaryen-x86_64-linux.tar.gz" \
  0a18362361ad05465118cd8eeb72edaeec89de6894bc283576ef4e07aa3babcc "binaryen-version_$binaryen/bin/wasm-opt" "$opt"

target=wasm32-unknown-unknown
if [[ -z ${CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS:-} ]] &&
   ! compgen -G "$(rustc --print target-libdir --target "$target")/libstd-*.rlib" >/dev/null; then
  rustup target add "$target"
fi
cargo build --locked -p ade-phone --target "$target" --profile phone-wasm

node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --mode phone-loader \
  --outDir "$site" --emptyOutDir
mv "$site/phone.html" "$site/index.html"
node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --mode phone-app \
  --outDir "$site/ui/$build" --emptyOutDir

"$bindgen_cli" --target web --no-typescript --out-dir "$site" \
  "${CARGO_TARGET_DIR:-target}/$target/phone-wasm/ade_phone.wasm"
mv "$site/ade_phone_bg.wasm" "$work/ade-phone-unoptimized.wasm"
"$opt" -Os --all-features "$work/ade-phone-unoptimized.wasm" -o "$site/ade_phone_bg.wasm"

node --input-type=module - "$work/ade-phone-unoptimized.wasm" "$site/ade_phone_bg.wasm" <<'JS' | tee artifacts/phone/wasm-size.tsv
import { readFileSync } from "node:fs";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";

console.log("wasm\traw bytes\tgzip -9 bytes\tbrotli -11 bytes");
for (const [index, path] of process.argv.slice(2).entries()) {
  const wasm = readFileSync(path);
  const gzip = gzipSync(wasm, { level: 9 });
  const brotli = brotliCompressSync(wasm, { params: { [constants.BROTLI_PARAM_QUALITY]: 11 } });
  console.log([index === 0 ? "before wasm-opt" : "after wasm-opt", wasm.length, gzip.length, brotli.length].join("\t"));
}
JS
