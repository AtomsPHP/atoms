#!/usr/bin/env bash
# Dependencies are installed in setup. All test traffic uses loopback.
set -euo pipefail
cd "$(dirname "$0")/.."
rust_dir="$PWD"
worker="$rust_dir/../cloudflare/worker"
export CARGO_NET_OFFLINE=true
export WRANGLER_SEND_METRICS=false
export WRANGLER_HIDE_BANNER=true
export CLOUDFLARE_CF_FETCH_ENABLED=false
target="$(cargo metadata --locked --offline --no-deps --format-version 1 | node -pe 'JSON.parse(require("fs").readFileSync(0)).target_directory')"
export CARGO_TARGET_DIR="$target"

cargo test --locked --workspace --all-features
cargo test --locked -p atoms-callbacks --all-features --test route redis_shared_nonce_claim_has_expiry -- --ignored --exact
cargo build --locked -p atoms-example -p atoms-packager
cargo build --locked -p atoms-callbacks --example callback_fixture
cargo build --release --locked -p atoms-counter --target wasm32-unknown-unknown
node "$worker/scripts/build-bundle.mjs"
node callbacks/tests/interop.mjs

stage="$(mktemp -d)"
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$stage/test"
cp -R "$worker/src" "$worker/release" "$worker/wrangler.jsonc" "$stage/"
cp "$worker/test/http-worker.js" "$stage/test/"
ln -s "$worker/node_modules" "$stage/node_modules"
ln -s "$worker/.php-wasm" "$stage/.php-wasm"
mv "$stage/src/bundle.generated.js" "$stage/src/php.generated.js"
packager="$target/debug/atoms-packager"
"$packager" pack counter/atom.json "$target/wasm32-unknown-unknown/release/atoms_counter.wasm" "$stage/counter.atmr"
(
    export PATH="$target/debug:$PATH"
    ../packages/cli/bin/atoms build --root example --out "$stage/cli-build"
    ../packages/cli/bin/atoms validate "$stage/cli-build/counter.atmr"
    cmp "$stage/counter.atmr" "$stage/cli-build/counter.atmr"
)
"$packager" stage "$stage/counter.atmr" --worker "$stage"
node "$worker/test/rust-conformance.mjs" "$stage"
"$packager" stage "$stage/counter.atmr" --worker "$stage" --php "$stage/src/php.generated.js"
node "$worker/test/rust-conformance.mjs" "$stage" --mixed
node "$worker/test/rust-packaging.mjs"
