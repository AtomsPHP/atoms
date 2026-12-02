# Laravel for Rust example

This native application uses `laravel-rust = 0.1.1` (imported as `laravel`) and Rust 1.100.1. Its handler takes an injected `Client` and binds the requested ID to the example’s typed `Counter` handle. The handle calls `Client::call` with the wire methods `increment` and `getValue`. The default wire type is the existing PHP `Counter`. Set `ATOMS_COUNTER_TYPE=RustCounter` to use the same handler with a Worker that includes the Rust guest. [Counter handle](src/counter.rs)

The framework provider registers typed settings and an async singleton. The sample overrides the endpoint with `with_config`. The Laravel HTTP client sends each request in application scope, so its fake can capture the exact method, URL, headers and body. The 0.1.1 release documents these conventions in `src/foundation/provider.rs`, `src/container/registrar.rs`, `tests/config.rs`, and `tests/http_client.rs`. [Published crate source](https://docs.rs/crate/laravel-rust/0.1.1/source/)

## Run the example

From the repository root, install the pinned Rust toolchain with rustup and run the fake first.

```sh
cd rust
cargo test --locked -p atoms-example --test interop handler_captures_the_php_counter_requests -- --exact
```

In another shell, start the PHP fixture from the repository root. The helper generates a new root secret for this local run.

```sh
cd cloudflare/worker
npm ci
ATOMS_BEARER_AUTH=required npm run dev:callback
```

From the `rust` directory, use the same root secret for the native application.

```sh
export ATOMS_BASE_URL=http://127.0.0.1:8787
export ATOMS_SHARED_SECRET="$(node -p "require('../cloudflare/worker/test/.dev-secret.json').sharedSecret")"
cargo test --locked -p atoms-example --test interop handler_calls_php_worker -- --ignored --exact
cargo test --locked -p atoms-example --test interop rust_ticket_opens_a_php_room_websocket -- --ignored --exact
APP_URL=http://127.0.0.1:8000 cargo run --locked -p atoms-example -- serve --host 127.0.0.1 --port 8000
```

Call the application from a separate shell.

```sh
curl -X POST http://127.0.0.1:8000/counters/first/7
```

A new counter returns `{"increment":7,"value":7}`. Running the call again on that ID adds another seven.

## Other checks

```sh
cd rust
cargo test --locked -p atoms-wire -p atoms-client -p atoms-example
# With ATOMS_BASE_URL and ATOMS_SHARED_SECRET set for the staged mixed or Rust Worker
cargo test --locked -p atoms-example --test interop handler_calls_rust_counter -- --ignored --exact
```

The client tags nested signed integers outside the JavaScript safe range on invocation. Use `#[serde(with = "atoms_wire::date")]` on an `OffsetDateTime` field to exchange PHP-compatible RFC 3339 strings with six fractional digits. The adapter rejects a date with sub-microsecond precision or a sub-minute UTC offset. Define DTO fields and enum backing values with serde. Use nonempty route segments. IDs containing slashes or Unicode are escaped independently. Literal `.` and `..` segments are rejected before the HTTP transport can normalize them. SQLite queries that read a wide INTEGER should select `CAST(column AS TEXT)` and parse the decimal in the guest. The `Vault` fixture exercises this for both signed limits.

The executable captures the caller's environment as the first statement in `main`. The `atoms:dev`, `atoms:deploy`, `atoms:status`, and `atoms:rollback` commands forward arguments to the native `atoms` executable on `PATH`, or the caller's `ATOMS_CLI_BIN` override. The CLI launches the pinned Wrangler installed in the Worker directory. Configure deployment credentials in the caller's environment. The CLI subprocess test injects distinct caller and dotenv values and checks the arguments, child environment, and logs.
