# Laravel for Rust callbacks

The Atoms provider mounts a POST route at `/atoms/callback`. Set
`ATOMS_CALLBACK_PATH` or override `CallbackConfig.path` through `with_config`.
Point the Worker's `ATOMS_CALLBACK_URL` at that route. The application and
Worker use the same `ATOMS_SHARED_SECRET`. During rotation the receiver also
accepts signatures from `ATOMS_SHARED_SECRET_PREVIOUS`.

## Register Methods and jobs

Use the adapter's `callbacks::CallbackConfig` section in the application
builder. Each Methods handler receives positional JSON arguments and runs
in the Laravel request scope. Each job constructor receives deserialized
named arguments and returns the concrete Laravel job to dispatch.

```rust
.with_config(|config, _| {
    let callbacks = config.section_mut::<atoms_laravel::callbacks::CallbackConfig>();
    callbacks.method("Ledger", "LedgerMethods", "balance", |args| async move {
        use atoms_laravel::callbacks::CallbackError;
        let account = args.first().and_then(|id| id.as_str())
            .ok_or_else(|| CallbackError::argument("Expected an account ID."))?;
        let ledger = laravel::resolve::<LedgerService>().await
            .map_err(|err| CallbackError::internal(err.to_string()))?;
        Ok(serde_json::json!(ledger.balance(account)))
    });
    callbacks.job(r"App\Jobs\RecordScore", |args: ScoreArgs| {
        RecordScore { player_id: args.player_id, score: args.score }
    });
})
```

Here `LedgerService` is an application service, `ScoreArgs` implements
`serde::Deserialize`, and `RecordScore` derives `Queueable` and defines a
`#[job]` handler. A runnable registration of both callback kinds is in
[the integration fixture](tests/support/mod.rs). Callback bodies carry ordinary
JSON integers through the signed request and response, including signed 64-bit
limits. The invoke protocol's integer tags apply at the Worker API boundary.

## Configure replay storage

Set `ATOMS_CALLBACK_NONCE_NAMESPACE` to a stable value shared by every
instance of the same application and environment. Use one of the following
drivers.

| `ATOMS_CALLBACK_NONCE_DRIVER` | Laravel configuration |
| --- | --- |
| `database` | Enable the adapter's `database` feature and the framework's driver feature, or use the adapter's `database-sqlite`. Run Laravel's `migrate` command on the configured database. `ATOMS_CALLBACK_NONCE_DB_CONNECTION` defaults to the application's default database. The package registers a migration and writes nonces through a separate autocommit connection. Multiple instances must use the same database. |
| `redis` | Enable the adapter's `redis` feature. Set `ATOMS_CALLBACK_NONCE_REDIS_CONNECTION` to a named Laravel Redis connection (default `default`). The store claims each nonce with a single `SET NX EX`. |
| `memory` | Select explicitly for single-process tests. |

The default timestamp window is 300 seconds. Retention defaults to twice the
window plus one second and a 60-second clock allowance. Set
`ATOMS_CALLBACK_TIMESTAMP_WINDOW`, `ATOMS_CALLBACK_NONCE_CLOCK_ALLOWANCE_SECONDS`
and `ATOMS_CALLBACK_NONCE_RETENTION_SECONDS` to override these values. The
receiver enforces the minimum retention and rechecks freshness after the store
returns. A missing driver or invalid storage configuration yields 503 /
ATOMS-E111 on a signed request. An unavailable backend yields 503 / ATOMS-E112.
The request body limit defaults to 1 MiB and can be set with
`ATOMS_CALLBACK_MAX_BODY_BYTES`.

## Verify

From `rust/`, with the root Composer dependencies and the pinned Worker
dependencies installed, run

```sh
cargo test --locked -p atoms-callbacks --features database-sqlite,redis
cargo build --locked -p atoms-callbacks --example callback_fixture
node callbacks/tests/interop.mjs
```

The integration starts the application and bearer-required Worker on loopback,
executes every PHP `CallbackCases::all()` case, invokes the PHP Counter, checks
a signed callback carrying `i64::MAX`, dispatches a typed job and connects to
a Room using a Rust-issued ticket. The SQLite test races two applications on
one nonce and checks that replay protection survives application rollback.

On Unix with `redis-server` installed, this test starts Redis on a temporary
Unix socket, races the two applications and reads the TTL of the winning claim.

```sh
cargo test --locked -p atoms-callbacks --features redis --test route redis_shared_nonce_claim_has_expiry -- --ignored --exact
```
