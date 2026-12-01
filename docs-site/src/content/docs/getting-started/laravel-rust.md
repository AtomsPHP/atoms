---
title: Laravel for Rust quickstart
description: Call PHP or Rust Atoms, receive signed callbacks, mint WebSocket tickets, and run deployment commands from a Laravel for Rust application.
---

A Laravel for Rust (`laravel-rust = 0.1.1`) application can call existing PHP Atoms and [Rust-authored Atoms](/guides/rust-atoms/) by type and ID, destroy instances, receive signed callbacks, dispatch typed Laravel jobs, issue WebSocket tickets, and forward CLI commands to `atoms`.

A complete runnable sample lives in [`rust/example/`](https://github.com/AtomsPHP/atoms/tree/main/rust/example).

## Prerequisites and installation

- Rust `1.100.1` via `rustup` (MSRV `1.99`, edition `2024`)
- `laravel-rust` `0.1.1` (imported as `laravel`)
- Composer 2, PHP 8.3–8.6, and Node.js 22.12.0 or later for `atoms/cli` and the Cloudflare Worker runtime

Add `atoms-laravel` to your Laravel for Rust application (or `atoms-client` for a framework-independent Rust application):

```bash
cargo add atoms-laravel
```

Enable the `database` (or `database-sqlite`) and/or `redis` feature on `atoms-laravel` if your application receives callbacks:

```toml title="Cargo.toml"
[dependencies]
laravel = { package = "laravel-rust", version = "=0.1.1", default-features = false }
atoms-laravel = { version = "0.12.1", features = ["database-sqlite"] }
serde = { version = "1", features = ["derive"] }
serde_json = { version = "1", features = ["arbitrary_precision"] }
```

To run a local Worker or deploy from this project, install `atoms/cli` and scaffold `atoms-worker/` with `@atomsphp/runtime-cloudflare` as described in [Install](/getting-started/install/#initialize-the-project). If you also package and deploy Rust-authored Atoms, install the packager with `cargo install --locked atoms-packager`; see [Rust Atoms](/guides/rust-atoms/#compile-pack-and-validate).

## Register the provider

Capture the caller's environment as the first statement in `main()` before `Application::configure()` runs. This preserves shell and CI credentials before Laravel loads `.env`, so the CLI wrappers behave identically to `vendor/bin/atoms`:

```rust title="src/main.rs"
fn main() -> std::process::ExitCode {
    atoms_laravel::commands::CallerEnv::capture();
    my_app::configure().run()
}
```

Register `AtomsServiceProvider` in your application builder:

```rust title="src/lib.rs"
use atoms_laravel::{AtomsConfig, AtomsServiceProvider, Client};
use axum::extract::Path;
use laravel::{
    Application,
    container::Inject,
    foundation::ApplicationBuilder,
    http::{HeaderMap, Json},
};
use serde_json::{Value, json};

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_providers(|providers| {
            providers.add(AtomsServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.post("/counters/{id}/{by}", increment_and_read);
            });
        })
}
```

`AtomsServiceProvider` registers `AtomsConfig`, binds `Client` as an async singleton backed by Laravel's HTTP client, mounts the callback route, and adds the `atoms:dev`, `atoms:deploy`, `atoms:status`, and `atoms:rollback` commands.

### Configuration

`AtomsServiceProvider` reads these environment variables by default:

| Variable | Default | Purpose |
|---|---|---|
| `ATOMS_ENDPOINT` | `http://127.0.0.1:8787` | Base URL of the local or deployed Atoms Worker |
| `ATOMS_SHARED_SECRET` | — | Base64-encoded 32-byte [shared secret](/guides/secrets/#the-shared-secret) (required) |
| `ATOMS_SHARED_SECRET_PREVIOUS` | unset | Previous shared secret accepted during key rotation |
| `ATOMS_MANIFEST_HASH` | unset | Optional `X-Atoms-Manifest-Hash` header sent on invocations |

You can override any field on `AtomsConfig` (including `retry`) inside `.with_config(...)`:

```rust
.with_config(|config, env| {
    if let Some(endpoint) = env.get("ATOMS_BASE_URL") {
        config.section_mut::<AtomsConfig>().endpoint = endpoint;
    }
})
```

An invalid or missing `ATOMS_SHARED_SECRET` (or invalid `ATOMS_SHARED_SECRET_PREVIOUS`) fails client or callback resolution with [ATOMS-E105](/reference/errors/#atoms-e105).

## Call an Atom

Inject `Client` in any route handler with `Inject<Client>`. The same client calls both PHP Atoms and Rust-authored Atoms by wire type name and ID:

```rust
async fn increment_and_read(
    client: Inject<Client>,
    Path((id, by)): Path<(String, i64)>,
    headers: HeaderMap,
) -> laravel::Result<Json<Value>> {
    let client = client.with_traceparent(
        headers.get("traceparent").and_then(|h| h.to_str().ok()),
    );

    let after: i64 = client.call("Counter", &id, "increment", [by]).await?;
    let value: i64 = client.call("Counter", &id, "getValue", [] as [i64; 0]).await?;

    Ok(Json(json!({ "increment": after, "value": value })))
}
```

- **Positional arguments:** `client.call::<T>(atom_type, id, method, args)` serializes `args` as a JSON array and decodes the result into `T`.
- **Trace propagation:** `with_traceparent(...)` returns a lightweight per-request client handle carrying the inbound `traceparent` header.
- **Route segments:** `atom_type`, `id`, and `method` must be non-empty. Slashes and Unicode characters in IDs are percent-encoded per segment; literal `.` and `..` segments are rejected before the HTTP transport can normalize them.
- **Exact integers and dates:** `atoms-wire` tags nested signed 64-bit integers outside the JavaScript safe range at the invoke boundary. Annotate `time::OffsetDateTime` fields with `#[serde(with = "atoms_wire::date")]` to exchange PHP-compatible RFC 3339 strings with six fractional digits (sub-microsecond precision and sub-minute UTC offsets are rejected).
- **Destroying an Atom:** call `client.destroy("Counter", &id).await?`. It sends a single `DELETE` request with no automatic retries and returns `true` if an existing instance was removed or `false` if it was already absent. See [Destroying an Atom](/concepts/lifecycle/#destroying-an-atom).

To call a Rust Atom, pass its wire type (for example, `"RustCounter"`) in place of `"Counter"`. To give handlers typed methods such as `increment(by)` and `get_value()`, wrap `Client::call` in an application type; the [example application's `Counter`](https://github.com/AtomsPHP/atoms/blob/main/rust/example/src/counter.rs) shows how to do this for both PHP `Counter` and `RustCounter`.

## Issue WebSocket tickets

Use `client.keys.ticket(...)` and `client.ws_url(...)` to mint a signed connection ticket and build the browser WebSocket URL:

```rust
use std::collections::BTreeMap;

let claims = BTreeMap::from([("client_id".to_owned(), user_id.to_owned())]);
let ticket = client.keys.ticket("GameRoom", &room_id, &claims, 60_000)?;
let url = client.ws_url(
    "GameRoom",
    &room_id,
    &[("channels", "lobby"), ("ticket", &ticket.value)],
)?;
```

Tickets are scoped to one Atom type and ID, carry at most 16 claims totaling 2,048 bytes (rejecting reserved keys `ticket` and `channels`), and cannot exceed 8,192 bytes encoded. Invalid inputs return [ATOMS-E068](/reference/errors/#atoms-e068).

## Receive callbacks (`Methods` and jobs)

`AtomsServiceProvider` mounts `POST /atoms/callback` automatically. Override the path with `ATOMS_CALLBACK_PATH` or `CallbackConfig.path` in `.with_config(...)`, and point the Worker's `callback_url` (or `ATOMS_CALLBACK_URL`) at that URL.

Register Methods handlers and typed job constructors on `CallbackConfig`:

```rust
use atoms_laravel::callbacks::{CallbackConfig, CallbackError};

.with_config(|config, _| {
    let callbacks = config.section_mut::<CallbackConfig>();

    callbacks.method("Ledger", "LedgerMethods", "balance", |args| async move {
        let account = args
            .first()
            .and_then(|id| id.as_str())
            .ok_or_else(|| CallbackError::argument("Expected an account ID."))?;
        let ledger = laravel::resolve::<LedgerService>()
            .await
            .map_err(|err| CallbackError::internal(err.to_string()))?;
        Ok(serde_json::json!(ledger.balance(account)))
    });

    callbacks.job(r"App\Jobs\RecordScore", |args: ScoreArgs| RecordScore {
        player_id: args.player_id,
        score: args.score,
    });
})
```

- Each Methods handler receives positional JSON arguments and executes in the Laravel request scope, so `laravel::resolve::<T>().await` resolves application services.
- Each job constructor receives deserialized named arguments and returns a concrete Laravel job (`Queueable` with a `#[job]` handler) that the receiver dispatches onto the configured queue.
- Callback bodies carry plain JSON integers across the signed request and response, including signed 64-bit limits (`i64::MIN` and `i64::MAX`).
- The callback body limit defaults to 1 MiB and can be overridden with `ATOMS_CALLBACK_MAX_BODY_BYTES`.
- During [shared secret rotation](/guides/secrets/#rotate-the-shared-secret), the receiver accepts signatures from both `ATOMS_SHARED_SECRET` and `ATOMS_SHARED_SECRET_PREVIOUS`.

## Configure callback replay protection

Set `ATOMS_CALLBACK_NONCE_NAMESPACE` to a stable value shared by every instance of the same application and environment (for example `my-app:production`), and choose a driver with `ATOMS_CALLBACK_NONCE_DRIVER`:

| `ATOMS_CALLBACK_NONCE_DRIVER` | Configuration |
|---|---|
| `database` | Enable the `database` feature on `atoms-laravel` plus your framework database driver feature, or enable `database-sqlite`. Run Laravel's `migrate` command to create `atoms_callback_nonces` (the package registers the migration automatically). `ATOMS_CALLBACK_NONCE_DB_CONNECTION` defaults to the application's default connection. Nonces are written through a separate autocommit connection so rolled-back application transactions cannot undo a claim. |
| `redis` | Enable the `redis` feature on `atoms-laravel`. Set `ATOMS_CALLBACK_NONCE_REDIS_CONNECTION` to a named Laravel Redis connection (default `default`). Claims each nonce atomically with `SET NX EX`. |
| `memory` | Explicit opt-in for single-process tests only. |

An unconfigured or invalid driver rejects signed callbacks with HTTP `503` and [ATOMS-E111](/reference/errors/#atoms-e111); an unavailable backend returns HTTP `503` and [ATOMS-E112](/reference/errors/#atoms-e112). Application startup and outbound Atom calls continue to work without callback storage.

Timestamp freshness and retention follow the same rules as the PHP adapters (see [Retention](/guides/callbacks/#retention)):

- `ATOMS_CALLBACK_TIMESTAMP_WINDOW` — default `300` seconds
- `ATOMS_CALLBACK_NONCE_CLOCK_ALLOWANCE_SECONDS` — default `60` seconds
- `ATOMS_CALLBACK_NONCE_RETENTION_SECONDS` — optional override; defaults to `2 * window + 1 + clock_allowance` and rejects values below that minimum

## Test and run locally

Because `AtomsServiceProvider` sends outbound requests through Laravel's HTTP client in application scope, Laravel's HTTP fake can capture and assert the exact method, URL, headers, and JSON body without starting a Worker.

To run against a local Worker, start the Worker in one shell (pointing at your PHP Atoms or passing `--rust-bundle` for a [Rust-authored Atom](/guides/rust-atoms/)):

```bash
# Using the Laravel CLI wrapper (forwards to vendor/bin/atoms or ATOMS_CLI_BIN)
my-app atoms:dev --env local
```

`atoms:dev` generates a shared secret in `.env` if needed and writes it to `atoms-worker/.dev.vars`. In a second shell, start your Laravel for Rust application:

```bash
APP_URL=http://127.0.0.1:8000 my-app serve --host 127.0.0.1 --port 8000
```

Then call the route:

```bash
curl -X POST http://127.0.0.1:8000/counters/first/7
curl -X POST http://127.0.0.1:8000/counters/first/7
```

## CLI wrappers and deployment

`AtomsServiceProvider` registers four command wrappers:

- `atoms:dev`
- `atoms:deploy`
- `atoms:status`
- `atoms:rollback`

Each wrapper forwards its arguments to `vendor/bin/atoms` (or the path in `ATOMS_CLI_BIN`) using the environment captured by `CallerEnv::capture()` before Laravel loads `.env`. Set `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID`, or overrides in your shell, CI environment, or `.env.atoms.<environment>` just as in the PHP workflow. See [Environments](/guides/environments/#framework-commands) and [Deploy](/guides/deploy/).

## Next

- Write a SQLite-backed Atom in Rust with [Rust Atoms](/guides/rust-atoms/).
- Review [Callbacks](/guides/callbacks/) and [Secrets and authentication](/guides/secrets/) before deploying.
