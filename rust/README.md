# Atoms for Laravel for Rust

The native application runs Laravel for Rust 0.1.1. The Rust Atom runs in a separate Wasm instance inside its SQLite-backed Durable Object. The example handler can call either the PHP Counter or RustCounter. Each call to an ID runs under the same Worker turn mutex used by PHP Atoms.

| Directory | Build target and responsibility |
| --- | --- |
| `wire` | Shared serde boundary types, dates and exact signed integer encoding |
| `client` | Native HTTP transport interface, invocation, destruction and ticket issuance |
| `laravel`, `callbacks` | Native provider, HTTP client, callback receiver, queue, nonce stores and CLI wrappers |
| `example` | Native Laravel application using the provider and injected client |
| `guest`, `counter` | Guest SDK and RustCounter for `wasm32-unknown-unknown` |
| `harness` | Native SQLite and fake host operations for guest tests |
| `packager` | Native tool for validating, packaging and staging precompiled modules |

The workspace pins Rust 1.100.1, the Wasm target and the dependency lockfile. The tested Worker uses Wrangler 4.165.0 and workerd 1.20261118.1.

## Install from crates.io

Starting with 0.12.1, the Rust crates use the same version as the Atoms CLI and Worker. If your app uses the original 0.1.0 crates, update its Atoms dependency requirements together.

Use `cargo add atoms-laravel` in a Laravel for Rust app, or `cargo add atoms-client` for the framework-independent client. Install the packaging command with `cargo install --locked atoms-packager`.

In the crate that implements your Atom, add the Wasm SDK with `cargo add atoms-guest`. For native tests, run `cargo add --dev atoms-harness`. Create a fresh `Harness` with your SQL migrations and a callback that supplies fake host responses, then pass `harness.context(atom_type, id)` to your guest handler.

Deploying Rust Atoms requires matching versions of `atoms/cli` and `@atomsphp/runtime-cloudflare`. Version 0.12.0 introduced `--rust-bundle` and Rust guest ABI 1. The checkout instructions below build and use those components from source.

## Run the RustCounter application

These commands start in the repository root. Install rustup, Node.js 24, npm, Composer and PHP with the extensions required by the root lockfile. The explicit Cargo build compiles the guest. Packaging reads the resulting Wasm, the embedded descriptor and the SQL migrations.

```sh
composer install
npm ci --prefix cloudflare/worker
cd rust
cargo build --locked -p atoms-example -p atoms-packager
cargo build --locked --release -p atoms-counter --target wasm32-unknown-unknown
export PATH="$PWD/target/debug:$PATH"
../packages/cli/bin/atoms build --root example
../packages/cli/bin/atoms validate example/.atoms/build/counter.atmr
```

From `rust/example`, scaffold the runtime built from this checkout. The archive includes the Rust ABI marker required by the packager. Newer source checkouts can use a different release number in the archive filename.

```sh
cd example
npm run --prefix ../../cloudflare/worker package:runtime -- --pack-destination "$PWD/.atoms"
tar -xzf .atoms/atomsphp-runtime-cloudflare-*.tgz -C .atoms
node .atoms/package/bin/atoms-runtime-cloudflare.mjs init atoms-worker
npm ci --prefix atoms-worker
touch .env
../../packages/cli/bin/atoms dev --env local
```

The dev command generates a shared secret for the app and local Worker. In a second shell in `rust/example`, start the application. In a third shell, invoke the handler twice. A fresh ID returns 7 and then 14.

```sh
APP_URL=http://127.0.0.1:8000 ATOMS_COUNTER_TYPE=RustCounter ../target/debug/atoms-example serve --host 127.0.0.1 --port 8000
```

```sh
curl -X POST http://127.0.0.1:8000/counters/first/7
curl -X POST http://127.0.0.1:8000/counters/first/7
```

With the dev Worker stopped, the following command exercises the selected environment's production packaging path locally.

```sh
../../packages/cli/bin/atoms deploy --env local --dry-run
```

With PHP Atoms and Rust guest crates in the configured source directory, the same commands include both. To deploy a particular set of saved artifacts, pass the PHP bundle and manifest along with one or more Rust artifacts.

```sh
../../packages/cli/bin/atoms deploy --env local --bundle path/to/bundle.tar.gz \
    --manifest path/to/manifest.json --rust-bundle .atoms/build/counter.atmr --dry-run
```

For standalone staging, generate the PHP bundle into a separate file in the Worker’s `src` directory using its existing translator. Run `../../packages/cli/bin/atoms stage .atoms/build/counter.atmr --worker atoms-worker --php atoms-worker/src/php.generated.js`. Each artifact supplies one type. The stage command accepts multiple artifacts, refuses duplicate types and switches the generated entry after validating all inputs.

## Verify the integration

From the repository root, install the locked PHP and Worker dependencies as above. Install SQLite development headers and a local `redis-server` for the database and atomic Redis claim tests. Fetch Cargo dependencies during setup, then run the offline test script.

```sh
(cd rust && cargo fetch --locked)
rust/tests/check.sh
```

The script runs the application with Laravel’s HTTP fake, checks the shared callback cases, runs the live PHP and Rust guest fixtures under workerd, exercises eviction and hibernation, and dry-runs a deployment. The schema check uses the same persisted SQLite database across four local Worker versions. A deliberately failed migration rolls back. The corrected migration applies once and the earlier guest can still read the expanded schema.

See the [native application example](example/README.md), [callback configuration](callbacks/README.md), [guest ABI](../cloudflare/docs/runtime-spec.md#rust-wasm-guest-abi-1) and [adapter capabilities](../docs/adapters.md#laravel-for-rust).
