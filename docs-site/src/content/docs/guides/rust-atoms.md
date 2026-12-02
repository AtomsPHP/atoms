---
title: Rust Atoms
description: Write, test, package, and deploy SQLite-backed Rust Atoms on Cloudflare Durable Objects, standalone or alongside PHP Atoms.
---

You can write an Atom in Rust, compile it to `wasm32-unknown-unknown`, and deploy it to Cloudflare as a SQLite-backed Durable Object.

Each instance gets its own Durable Object and SQLite database, with the same capabilities as a PHP Atom—single-turn serialization, signed callbacks, outbound HTTP, timers, and hibernatable WebSockets. A Worker can serve Rust Atoms on their own (without bundling a PHP interpreter) or alongside PHP Atoms, and any Atoms client—Laravel, Laravel for Rust, Symfony, or plain PHP—calls them over the same wire protocol.

A working reference implementation lives in [`rust/counter/`](https://github.com/AtomsPHP/atoms/tree/main/rust/counter).

## Prerequisites and installation

- Rust `1.100.1` via `rustup` with the `wasm32-unknown-unknown` target (`rustup target add wasm32-unknown-unknown`)
- Install the native `atoms` CLI with `cargo install --locked atoms-packager`. This also installs the low-level `atoms-packager` binary.
- For Cloudflare, install Node.js and npm. Use the same release of `@atomsphp/runtime-cloudflare` as the native CLI.

From the application root, run `atoms init --path guests` if there is no `atoms.json`. Put guest crates in `guests/`. Scaffold the Worker with the matching runtime package's `atoms-runtime-cloudflare init atoms-worker --rust` command and run `npm ci --prefix atoms-worker`. This profile installs Wrangler and the Rust Worker host. PHP and Composer are only needed when building PHP Atom sources.

## Project layout and `atom.json`

A Rust Atom lives in its own crate that compiles as a `cdylib`. Include `rlib` to import its handler from native unit tests. If the application has a Cargo workspace, add the guest crate to its `workspace.members`.

```toml title="Cargo.toml"
[package]
name = "my-counter"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
atoms-guest = "0.12.1"
```

Place an `atom.json` descriptor beside `Cargo.toml` and numbered SQL migrations in `migrations/`:

```json title="atom.json"
{
  "type": "RustCounter",
  "rust_abi": 1,
  "methods": {
    "increment": {
      "args": ["int"],
      "result": "int"
    },
    "getValue": {
      "args": [],
      "result": "int"
    }
  },
  "capabilities": ["sql"],
  "websocket": false,
  "migrations": ["migrations/001_counter.sql"]
}
```

```sql title="migrations/001_counter.sql"
CREATE TABLE counter (id INTEGER PRIMARY KEY, value INTEGER NOT NULL);
INSERT INTO counter (id, value) VALUES (1, 0);
```

### Descriptor rules

Both `atoms-packager` and the Worker host validate the descriptor statically and at activation:

- **`type`**: Valid identifier (`[A-Za-z_][A-Za-z0-9_]*`, excluding `__proto__`, `constructor`, `prototype`). Must be unique across all PHP and Rust Atoms staged into a Worker.
- **`rust_abi`**: Must be `1`.
- **`methods`**: Non-empty map of method names to `{ "args": [...], "result": "..." }`. Allowed signature types are `null`, `bool`, `int` (signed 64-bit integer), `float`, `string`, `list`, `map`, and `json`.
- **`capabilities`**: Explicit allowlist of host operations this Atom may invoke: `sql`, `config`, `app`, `jobs`, `http`, `timers`, `websocket`, `broadcast`. Any undeclared host call is rejected at runtime.
- **`websocket`**: Boolean. When `true`, `"websocket"` must also appear in `capabilities`.
- **`migrations`**: Ordered SQL files named `migrations/001_<name>.sql`, `migrations/002_<name>.sql`, and so on, relative to `atom.json`. Each pending migration runs in its own synchronous storage transaction before activation.

## Write the Atom handler

Implement an `async fn handle(ctx: Context, event: Value) -> Result<Value>` and register it with `atoms_guest::export_atom!`. The macro embeds `atom.json` in a `atoms.descriptor` WebAssembly custom section and exports the ABI 1 entrypoints:

```rust title="src/lib.rs"
use atoms_guest::{Context, Error, Result, Value};

const READ: &str = "SELECT value FROM counter WHERE id = 1";
const ADD: &str = "UPDATE counter SET value = value + ? WHERE id = 1";

pub async fn handle(ctx: Context, event: Value) -> Result<Value> {
    match event["kind"].as_str() {
        Some("invoke") => match event["method"].as_str().unwrap_or("") {
            "increment" => ctx.db().transaction(|tx| {
                tx.execute(ADD, &[event["args"][0].clone()])?;
                Ok(tx.query(READ, &[])?[0]["value"].clone())
            }),
            "getValue" => Ok(ctx.db().query(READ, &[])?[0]["value"].clone()),
            _ => Err(Error::new("method_not_found", "Unknown method")),
        },
        Some("activate" | "deactivate" | "timer" | "ws.connect" | "ws.message" | "ws.close") => {
            Ok(Value::Null)
        }
        _ => Err(Error::domain("Unknown event")),
    }
}

atoms_guest::export_atom!(handle, "../atom.json");
```

### Host operations on `Context`

Each method requires the matching capability in `atom.json`:

| Capability | API on `Context` / `Tx` | Notes |
|---|---|---|
| `sql` | `ctx.db().query(sql, bindings)`, `ctx.db().execute(sql, bindings)`, `ctx.db().transaction(\|tx\| ...)` | `tx` is synchronous: `ctx.app()` and `ctx.http()` cannot be awaited inside a transaction (enforced by Rust's type system). Nested transactions are rejected. |
| `config` | `ctx.config(key)` | Reads a Worker secret set via `atoms secrets:set`. |
| `app` | `ctx.app(method, args).await` | Synchronous signed callback to your application's Methods handler. |
| `jobs` | `ctx.dispatch(job, args)` / `tx.dispatch(job, args)` | Enqueues an application job. Dispatches inside a transaction are flushed on commit and discarded on rollback. |
| `http` | `ctx.http(method, url, headers, body).await` | Bounded outbound HTTPS request returning `HttpResponse { status, headers, body }`. |
| `timers` | `ctx.schedule(name, due_at_ms)`, `ctx.scheduled_at(name)`, `ctx.cancel(name)` | Named one-shot alarms delivered as `kind: "timer"` events. |
| `websocket` | `ctx.send(conn, text)`, `ctx.send_binary(conn, bytes)`, `ctx.send_json(conn, &val)`, `ctx.close(conn, code, reason)` | `send_json` requires a JSON object (an empty list encodes as `{}`) and rejects scalar payloads. |
| `broadcast` | `ctx.broadcast(channel, &payload)` | Wraps `payload` in `{"kind":"broadcast","channel":...,"payload":...}` and rejects scalar payloads. |

### Runtime semantics

- **Isolation:** ABI 1 allows only the `atoms.sync` and `atoms.transaction` imports. There are no ambient imports for wall-clock time, randomness, filesystem, WASI, or raw network sockets.
- **Turn serialization:** Every invoke, timer, lifecycle, or WebSocket turn for an ID runs under the same single-turn mutex as PHP Atoms.
- **Errors vs. traps:** Returning `Err(Error::domain("..."))` produces an `atom_exception` with `class: "atoms_guest::Error"` and keeps the Wasm instance warm. A Rust panic or Wasm trap rolls back any open transaction and discards the instance. Previously committed SQLite writes survive both outcomes.
- **Wide integers:** `atoms-guest` tags Rust integer bindings automatically so SQLite stores them as `INTEGER`. When reading signed 64-bit integers outside JavaScript's safe range, select them as text (`SELECT CAST(col AS TEXT) AS col ...`) and parse the decimal string in Rust. See [Read large integers as text](/reference/limits/#read-large-integers-as-text).
- **Runtime identity lock:** The host records whether a populated Atom ID belongs to `php` or `rust-wasm`. Invoking an existing ID whose stored data belongs to the other runtime fails with HTTP `409` (`identity_conflict`). Moving an existing ID between PHP and Rust requires a separate data migration.
- **Rollback safety:** Applied SQL migration versions stay recorded across Worker rollbacks, so keep schema changes backward-compatible with versions you might roll back to. See [Rollback](/guides/rollback/).

## Test offline

Because `handle` takes a `Context` backed by the `atoms_guest::Host` trait, you can unit test your Rust Atom natively without compiling to Wasm or starting `workerd`.

Add the native test harness and Tokio test runner to your Atom crate:

```toml title="Cargo.toml"
[dev-dependencies]
atoms-harness = "0.12.1"
tokio = { version = "1", features = ["macros", "rt"] }
```

The harness applies your SQL migrations to an in-memory SQLite database and supplies the guest `Context` to your handler. Run `cargo test --test counter` from the Atom crate to execute this test.

```rust title="tests/counter.rs"
use atoms_guest::json;
use atoms_harness::Harness;

#[tokio::test]
async fn increments_counter_in_sqlite() {
    let harness = Harness::new(
        &[include_str!("../migrations/001_counter.sql")],
        |op| panic!("unexpected host operation: {op}"),
    )
    .unwrap();
    let ctx = harness.context("RustCounter", "c-1");

    let first = my_counter::handle(
        ctx.clone(),
        json!({"kind": "invoke", "method": "increment", "args": [5]}),
    )
    .await
    .unwrap();
    let second = my_counter::handle(
        ctx,
        json!({"kind": "invoke", "method": "getValue", "args": []}),
    )
    .await
    .unwrap();

    assert_eq!(first, json!(5));
    assert_eq!(second, json!(5));
}
```

Inspect jobs enqueued during a test with `harness.jobs()`.

## Compile, pack, and validate

Install the Wasm target and `atoms-packager` from crates.io:

```bash
rustup target add wasm32-unknown-unknown
cargo install --locked atoms-packager
```

From an application whose `paths.atoms` points to the crate or its parent directory, compile the guest and run the same Atoms commands used for PHP.

```bash
cargo build --locked --release -p my-counter --target wasm32-unknown-unknown
atoms validate
atoms build
```

The CLI calls the installed packager to check the descriptor, Wasm imports and exports, and SQL migrations. It prints the path to the resulting `.atmr` artifact. Recompile after changing Rust code or the embedded descriptor. For a custom Cargo output, pass `--wasm FILE` to `build` or `validate` and use `--root` to select the guest crate.

## Run locally and deploy

From the application root, `dev` and `deploy` package the configured guests and stage them in the Worker. Each command accepts the same environment options as a PHP project.

```bash
atoms dev --env local
atoms deploy --env production --dry-run
```

For a release built earlier, pass one `--rust-bundle` per saved artifact. For example, a crate directory named `my-counter` produces `.atoms/build/my-counter.atmr`.

```bash
atoms deploy --env production --rust-bundle .atoms/build/my-counter.atmr
```

### Mixed PHP and Rust Workers

For a mixed project, install `atoms/cli` with Composer and use the default Worker scaffold (omit `--rust`). When `paths.atoms` contains PHP Atoms and Rust guest crate directories, `dev` and `deploy` stage both automatically. To deploy saved artifacts together, build your PHP bundle first (`atoms build`) and pass `--bundle` (and optional `--manifest`, defaulting to `manifest.json` beside the bundle) alongside one or more `--rust-bundle` flags:

```bash
atoms build
atoms dev --env local \
  --bundle .atoms/build/bundle-<content-hash>.tar.gz \
  --manifest .atoms/build/manifest.json \
  --rust-bundle .atoms/build/my-counter.atmr
```

```bash
atoms deploy --env production \
  --bundle .atoms/build/bundle-<content-hash>.tar.gz \
  --manifest .atoms/build/manifest.json \
  --rust-bundle .atoms/build/my-counter.atmr
```

The packager rejects duplicate Atom type names across PHP and Rust inputs and replaces `atoms-worker/src/bundle.generated.js` only after every module validates. `atoms dev --no-build` reuses the staged bundle and checks that `atoms-worker/release/rust-abi` matches the staged Rust ABI (and, for mixed bundles, that the staged PHP version matches `atoms.json`).

### Standalone staging

Use `atoms stage` to write the content-addressed modules and update `src/bundle.generated.js` in an installed Worker.

```bash
# Rust-only
atoms stage .atoms/build/my-counter.atmr --worker atoms-worker

# Mixed PHP + Rust (generate the PHP bundle inside atoms-worker/src first)
atoms stage .atoms/build/my-counter.atmr \
  --worker atoms-worker \
  --php atoms-worker/src/php.generated.js
```

## See also

- [Laravel for Rust quickstart](/getting-started/laravel-rust/) for the native Rust host adapter.
- [CLI reference](/reference/cli/) for `--rust-bundle`, `--bundle`, and `atoms-packager` options.
- [Limits](/reference/limits/) for `ATOMS_RUST_MAX_BUFFER_BYTES` and shared Worker limits.
- [Rust Wasm guest ABI 1 specification](https://github.com/AtomsPHP/atoms/blob/main/cloudflare/docs/runtime-spec.md#rust-wasm-guest-abi-1) for the binary artifact and wire details.
