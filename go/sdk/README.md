# Go guest SDK

An Atom is an importable Go package in the application module. Its exported
type matches `atom.json` and its constructor takes a `*sdk.Context`. Declare
its public methods in the package's `contract/contract.go`. The Go CLI checks
the receiver against that interface and supplies the executable entry point.
A method returns `(T, error)`. Methods with a `null` result return `error`.

The Worker creates a receiver for each invocation or lifecycle event. Use
the context during that turn. Keep data needed by another request, timer or
socket in SQLite. After eviction a new Wasm instance receives the same Atom
identity and its SQLite database.

| Operation | SDK method |
| --- | --- |
| Read rows into a pointer to a slice of structs or maps | `Query(dest, sql, bindings...)` |
| Execute SQL and obtain the changed row count | `Execute(sql, bindings...)` |
| Commit on success and roll back on error or panic | `Transaction(func() error)` |
| Read application configuration | `Config(key, dest)` |
| Call a signed native application method | `App(dest, method, args...)` |
| Enqueue a job with named arguments | `Dispatch(job, args)` |
| Perform outbound HTTP | `HTTP(method, url, headers, body)` |
| Schedule, read or cancel a named one-shot alarm | `Schedule(name, unixMillis)`, `ScheduledAt(name)`, `Cancel(name)` |
| Send a frame or close a connection | `Send`, `SendJSON`, `SendBinary`, `Close` |
| Broadcast structured data to sockets on a channel | `Broadcast(channel, payload)` |

For SQL, use positional parameters. Integer Go bindings take SQLite's
INTEGER storage class. Read values outside JavaScript's exact integer range
with `CAST(column AS TEXT)`. Include migration paths in the descriptor in
order, beginning with `migrations/001_name.sql`. The Worker records their
versions and applies them before activation.

The host buffers dispatched jobs until their transaction commits. A nested
transaction or an app or HTTP call inside a transaction returns `tx_state`.
Signed app calls and HTTP requests can suspend ordinary methods. The SDK
resumes each caller with its own reply. Finish work that uses the context
before returning. Declare the corresponding capabilities in `atom.json`.

An Atom may implement any of these event handlers. Connection IDs and channel
memberships survive hibernation. Keep application data for each connection in
SQLite and remove it in the disconnect handler.

```go
OnActivation() error
OnDeactivation() error
OnTimer(name string) error
OnConnect(conn sdk.Connection, params json.RawMessage) error
OnMessage(conn sdk.Connection, msg sdk.Message) error
OnDisconnect(conn sdk.Connection, code uint16, reason string, wasClean bool) error
```

## Native tests

Pass an opened SQLite database, identity, ordered migration sources and a
fake to `harness.Open`. The harness pins one connection per identity. Supply
the resulting context to the ordinary constructor, then call the typed
methods or event handlers. Close the harness before reopening the same
in-memory database to simulate a fresh residency. Queued jobs are available
as JSON bodies in `h.Jobs`. The fake receives each other host operation as
JSON and returns its bridge reply.

The shared runtime specification describes the ABI, envelopes, supported
operations and lifecycle in detail. [Worker runtime specification](../../cloudflare/docs/runtime-spec.md)
