#!/usr/bin/env bash
# Builds the dif-stats WebAssembly package for JavaScript.
# Usage: scripts/build-stats-wasm.sh [out-dir]
# Needs: rustup target add wasm32-unknown-unknown
#        cargo install wasm-bindgen-cli --version <the pin in the crate> --locked
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
crate="$root/cli/crates/dif-stats-wasm"
out="${1:-$crate/pkg}"

pin="$(sed -n 's/^wasm-bindgen = "=\(.*\)"$/\1/p' "$crate/Cargo.toml")"
have="$(wasm-bindgen --version 2>/dev/null | awk '{print $2}' || true)"
if [ "$have" != "$pin" ]; then
  echo "wasm-bindgen-cli $pin is required, found '${have:-none}'." >&2
  echo "Run: cargo install wasm-bindgen-cli --version $pin --locked" >&2
  exit 1
fi

cargo build --manifest-path "$root/cli/Cargo.toml" -p dif-stats-wasm \
  --release --locked --target wasm32-unknown-unknown

rm -rf "$out"
mkdir -p "$out"
wasm-bindgen --target web --out-dir "$out" --out-name dif_stats \
  "$root/cli/target/wasm32-unknown-unknown/release/dif_stats_wasm.wasm"

# The module holds its own bytes. It reads no file and no URL,
# so one file loads in Node, Deno and a bundler.
{
  echo 'import { initSync } from "./dif_stats.js";'
  echo
  printf 'const wasm = "%s";\n' "$(base64 < "$out/dif_stats_bg.wasm" | tr -d '\n')"
  echo
  echo 'initSync({ module: Uint8Array.from(atob(wasm), (c) => c.charCodeAt(0)) });'
  echo
  echo 'export * from "./dif_stats.js";'
} > "$out/index.js"
echo 'export * from "./dif_stats.js";' > "$out/index.d.ts"

cp "$crate/package.json" "$crate/README.md" "$out/"
cp "$root/cli/crates/dif-stats/LICENSE-MIT" "$root/cli/crates/dif-stats/LICENSE-APACHE" "$out/"
echo "Built $out"
