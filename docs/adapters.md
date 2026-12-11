# Adapters

An **adapter** is the host-framework half of an Atoms integration: the code
that sits between a customer's Laravel app, Symfony app, plain-PHP app, or
anything else, and the framework-free `atoms/client` package underneath it.
`atoms/client` supplies the RPC stub proxies, the outbound transport, and the
inbound `CallbackKernel`; an adapter's whole job is wiring those into one
specific host — its config system, its container, its router, its queue.

The claim here is narrower than "four integrations exist": it is that the four
integrations expose the **same explicit, provable contract**. Every adapter
supplies the same set of contracts, and one conformance suite
(`tests/Integration/Adapters/`) runs the same case table against all of them
unmodified. This document is that contract, written down so a fifth adapter —
or a change to one of the first four — has something authoritative to be
checked against.

## What each host supplies

| Contract | Contract type | Laravel | Symfony | Plain-PHP example | Bare kernel |
|---|---|---|---|---|---|
| HTTP client | PSR-18 `Psr\Http\Client\ClientInterface` + PSR-17 factories (supply contract) | Auto-bound Guzzle singleton; overridden via `config('atoms.http_client')` or a prior container binding (`AtomsServiceProvider::registerHttpClient()`) | Guzzle-backed service, resolved in a compiler pass (`HttpClientPass`); overridden via the `http_client` bundle option | Constructor parameters to `AtomsBootstrap::create()` — no discovery | Constructor parameters to `Atoms\Client\Callback\CallbackKernelFactory::create()` / direct `AtomsClient` construction |
| Queue | `Atoms\Client\Callback\QueueBridge` (Atoms-owned interface) | `Atoms\Laravel\Queue\LaravelQueueBridge`, wrapping `Illuminate\Contracts\Bus\Dispatcher` | `Atoms\Symfony\Messenger\MessengerQueueBridge` when `symfony/messenger` and a bus are present, else `Atoms\Client\Callback\NullQueueBridge` (E103) | `queueBridge:` parameter to `AtomsBootstrap::create()`; `NullQueueBridge` if omitted (E103) | `queueBridge:` parameter to `CallbackKernelFactory::create()`; `NullQueueBridge` if omitted |
| Configuration | `Atoms\Client\AtomsConfig::fromArray()` (written supply contract — see below) | `config/atoms.php`, merged via `mergeConfigFrom()`, mapped in `registerAtomsConfig()` | `config/packages/atoms.yaml`, mapped in `AtomsBundle::registerConfig()` | Named parameters to `AtomsBootstrap::create()` | Named args straight into `AtomsConfig::fromArray()` |
| Route mounting | Written contract (below) — no PHP interface | `Route::post()` in `bootCallbackRoute()`, path/middleware from config | `Atoms\Symfony\Routing\AtomsRouteLoader`, a `routing.loader`-tagged service, resolving the `atoms` resource type | Caller wires `$router->post($path, fn($req) => $app->handle($req))`, or the `public/atoms-callback.php` front controller + `PlainPhpApp::handleGlobals()` | N/A — no router; the suite calls `CallbackKernel::handle()` directly |
| Logging | PSR-3 `Psr\Log\LoggerInterface` into both `AtomsClient` and `CallbackKernel` | The app's bound `LoggerInterface`, if any, else `null` | The app's `logger` service, if any (`IGNORE_ON_INVALID_REFERENCE` resolves a missing one to `null`) | `logger:` parameter, forwarded to both | `logger:` parameter to `CallbackKernelFactory::create()` |
| Methods instantiation | PSR-11 `Psr\Container\ContainerInterface` (optional; see S6 in `AdapterConformanceTestCase`) | The app's own container, passed straight through as `$container` | A locator for autoconfigured `AtomMethods` services and explicit `methods_classes` entries | `container:` parameter to `AtomsBootstrap::create()`; `new $class()` when a Methods class isn't in it (default: nothing is) | `container:` parameter to `CallbackKernelFactory::create()`; `new $class()` when a Methods class isn't in it (default: nothing is) |
| Ticket minting | `Atoms\Client\Tickets\TicketIssuer` (concrete class; built from `AtomsConfig`, no other collaborator) | Singleton in `AtomsServiceProvider::register()`; `Atoms::ticket(GameRoom::class, $id, $claims)` is the facade sugar over it | `TicketIssuer::class` private, public alias `atoms.ticket_issuer` | Built by `AtomsBootstrap::create()`, reachable as `PlainPhpApp::tickets()` | N/A — no client |
| Replay store | `Atoms\Client\Callback\NonceStore` | `callback_nonce` selects database, Redis, or explicit test memory; custom bindings override it | Same choices through bundle config; custom aliases override it | `nonceStore:` parameter; unconfigured callbacks rejected | `nonceStore:` parameter to `CallbackKernelFactory::create()`; unconfigured callbacks rejected |

The "bare kernel" column is `tests/Integration/Adapters/Host/BareKernelHost.php`
— not a shipped product, but the floor every other host is checked against:
`CallbackKernelFactory::create()` wired directly, with no router and no
framework container (it CAN take a plain PSR-11 `container:` argument — see
the Methods instantiation row — it just has no framework of its own supplying
one). It is where the case table in `CallbackCases::all()` is developed and
verified first, because it has nothing between the request and the kernel to
blur a failure's cause.

## Laravel for Rust

The native adapter targets the published `laravel-rust = 0.1.1` crate. The app installs `AtomsServiceProvider` with `with_providers`, overrides its typed settings in `with_config`, and resolves the client in a handler through `Inject<Client>`. The Rust receiver runs the PHP adapters’ shared callback case table against a real Laravel route.

| Capability | First implementation | Verification |
| --- | --- | --- |
| Typed invoke, destruction, key rotation and locally issued tickets | Native adapter, milestones 1–2 | Framework HTTP fake, PHP Counter, Vault, Destructible and Room fixtures |
| Methods callbacks and typed queue jobs | Native adapter, milestone 2 | Signed requests at the configured path, injected services, queue fake and queue failure |
| Shared callback nonce claims | Native adapter, milestone 2 | Database migration and independent autocommit connection, atomic Redis claim with expiry, explicit test memory |
| SQLite methods and transactions, concurrent turns, persistence, destruction | Rust guest ABI 1, milestone 3 | RustCounter on workerd, independent IDs, observed residency change, trap and rollback |
| Static packaging, dev, deploy, status and rollback | Rust guest ABI 1 toolchain, milestone 4 | Byte-identical packages, CLI forwarding tests, Wrangler dry-run and schema compatibility after rollback |
| App calls, buffered jobs, outbound HTTP, timers, WebSockets and broadcast | Rust guest ABI 1, milestone 5 | Workerd callback timeout, transaction commit/rollback, alarm and socket wakes, frame bytes, destroy and limits |

The native adapter, guest SDK and packager have local crate version 0.1.0. These stages are available from the workspace. Cargo publication and a numbered platform release are separate release decisions. The [consumer quickstart](../rust/README.md) includes the tested toolchain and reproduction commands.

## Laravel for Go

The native adapter targets `go.laravel.com` v0.3.0. Add `laravelatoms.Package{}` to the starter's `laravel.Options.Packages`. A handler resolves the client with `laravelatoms.From(r)` and calls a generated handle. Each guest and its typed contract live in the application module. The [consumer quickstart](../go/README.md) includes the release tools and a native counter route.

An invocation retries a failed dial or a retryable Worker error. If the response is lost or the attempt times out after sending the request, the Go client returns a non-retryable transport error because the turn may already have committed. Set a deadline on the caller's context to bound the total time spent on attempts and `Retry-After` waits.

| Capability | Implementation | Verification |
| --- | --- | --- |
| Typed invocation, destruction and WebSocket tickets | Framework-independent Go client and generated handles, derived bearer, local ticket signing | Client and wire tests cover error envelopes, retry rules, integer precision and the shared ticket fixture |
| Signed methods and queue callbacks | Laravel bare route, explicit method allowlist and typed `QueueJob` registration, current and previous signing keys | PHP callback case table at the Go route and independent SQLite nonce claims |
| SQLite and transactions | Guest SDK and native harness, SQLite-backed Durable Object | Concurrent increments, independent IDs, rollback after errors and traps, exact signed integers, observed eviction and warm memory |
| App calls, buffered jobs, HTTP, alarms and sockets | TinyGo 0.45.0 with the versioned `tinygo-reactor-v1` profile | Real workerd verifies suspend/resume, callback order and rejection, socket hibernation and signed alarm delivery |
| Build, stage, dev, deploy, status, secrets and rollback | Native Go CLI, shared static packager and pinned Wrangler | Candidate module installation, byte-identical builds, deploy dry-run and persisted SQLite after rollback |

## Callback replay storage

Laravel and Symfony ship Redis and database stores configured through
`callback_nonce`. Both adapters and `CallbackKernelFactory` reject callbacks
until a store is configured. The explicit memory option is for tests that
retain one instance; PHP-FPM and multiple workers need shared storage.

`NonceStore::seen()` must atomically record the nonce and report whether it was
already present. Shared stores use a stable application/environment namespace.
The default retention is twice the callback timestamp window, plus one second
and a configurable clock allowance of 60 seconds. An explicit shorter retention
is invalid. Use the largest window across workers when choosing retention.

Database stores use framework query APIs and package migrations. Nonce writes
use a separate autocommit connection and survive application rollback. Redis
uses an atomic claim with expiry. Neither backend falls back to memory.
Configuration failures return 503 / ATOMS-E111; storage failures return
503 / ATOMS-E112. Signature and timestamp validation run before any storage
connection is opened. Replays remain 401 / ATOMS-E065.

The [callback guide](https://docs.atomsphp.dev/guides/callbacks/#store-callback-nonces)
covers configuration, migrations, retention, cleanup, and upgrades.

## Why configuration is not a PHP interface

A `ConfigurationSource` interface would have exactly one caller per adapter —
each host's own config-mapping method — and would change no runtime behavior:
`Atoms\Client\AtomsConfig::fromArray()` already is the contract, an array
shape, and every host already funnels its native config into it. Interposing
an interface between a host's config system and that one call site adds a
type to implement without removing any of the actual risk. The risk lives in
the *mapping*, above all `sharedSecret`: `AtomsConfig`'s constructor requires
it and validates it immediately — trimmed of ASCII whitespace, strict base64,
exactly 32 decoded bytes — throwing otherwise (`ATOMS-E105`;
`docs/shared-secret.md`). A host's config layer can produce an empty string
in ways an interface signature would not catch (an unset Laravel config key
and an empty env var both stringify the same way, for instance), so the
value has to be validated where it lands, not merely typed. Keeping
`AtomsConfig::fromArray()` as an array-shaped contract, rather than a typed
interface, is what lets every host's own native config path feed it directly.
The conformance suite proves this the only way that means anything: it
drives each host's own native config path — `config/atoms.php`, the Symfony
bundle extension, `AtomsBootstrap::create()`'s named parameters — end to end
(see S1/S2 in `AdapterConformanceTestCase`), rather than asserting against a
hypothetical interface no production code would ever call through.

## Why route mounting is not a PHP interface

A `mount(): void` interface has no honest signature across four adapters:
Laravel registers a route on `Illuminate\Routing\Router`, Symfony resolves a
`routing.loader`-tagged service that Symfony's own router consults, a
Slim/Mezzio host registers a PSR-15 handler on its own router, and the
no-framework recipe reads PHP's superglobals in a front controller with no
router object at all. Any signature general enough to cover all four either
takes `mixed` (which asserts nothing) or leaks a specific framework's routing
types into `atoms/client`, which must stay framework-free (`docs/conventions.md`
§Layering). So the contract is written instead, verbatim below, and it is
conformance-tested rather than compiled against: `AdapterConformanceTestCase`'s
M1/M2/M4 cases drive a real request through each routing-capable host and
check the observable behavior the six sentences promise.

## The mounting contract

> An adapter MUST expose CallbackKernel at the configured callback path, POST
> only. The kernel MUST receive the body byte-for-byte and every X-Atoms-*
> header unmodified. The route MUST NOT sit in a session/CSRF group, MUST NOT
> require a CSRF token, MUST NOT set a session cookie. Reconfiguring the path
> MUST move the route. Other methods at that path are rejected by the host
> router, with the host's own error body.

## The frozen-clock rules

`cloudflare/docs/runtime-spec.md`'s appendix of measured platform deviations
records that the guest clock does not advance inside a turn on deployed
workerd: a spin-probe returned the same reading across six million loop
iterations and across a host round trip. Inside an Atom (ATOM_SIDE code), a
`sleep()` call or a loop waiting for elapsed wall-clock time is therefore
never "slow" — it is a hang that runs until the turn deadline (`ATOMS-E061`)
kills it. `AtomSleepCallRule` (`ATOMS-E101`) and `AtomTimeWaitLoopRule`
(`ATOMS-E102`), both in `atoms/phpstan-rules`, exist to catch that class of
bug at CI time rather than at a customer's deploy.

- `AtomSleepCallRule` flags direct calls to `sleep()`, `usleep()`,
  `time_nanosleep()` and `time_sleep_until()` written inside an ATOM_SIDE class's
  own methods.
- `AtomTimeWaitLoopRule` flags a `while`/`do`-`while`/`for` loop in an ATOM_SIDE
  method whose condition reads the clock (`time()`, `microtime()`, `hrtime()`,
  `gettimeofday()`, `new \DateTime`/`\DateTimeImmutable`) at any depth, or —
  for an unconditional loop (`while (true)`, `do { ... } while (true)`,
  `for (;;)`) — whose body does. That second branch is a strictly broader
  net than "waits for elapsed time": because an unconditional loop has no
  data condition of its own for the rule to inspect, ANY clock read anywhere
  in its body trips it, even one that plays no part in the loop's actual
  `break` — `while (true) { if (done($x)) break; log(time()); }` is flagged
  even though it genuinely terminates on `$x`, not on elapsed time. The rule
  cannot tell a real spin-wait from a merely-logging loop-body clock read
  without evaluating what the `break` depends on, so it conservatively
  flags both.

Both are AST walks over one method at a time, so **method-call indirection is
not chased**: a `sleep()` tucked inside a helper the Atom merely calls is
invisible to either rule. That gap is deliberate rather than an oversight —
closing it statically would mean walking an unbounded call graph across
package boundaries — and it is why `ATOMS-E061`, the runtime turn deadline,
exists as the backstop: it kills a hung turn regardless of what caused the
hang, static analysis or not.

## Writing a fifth adapter

1. Implement every row of the table above against your host's own
   config system, container, router and queue.
2. Mount `CallbackKernel` exactly per "The mounting contract."
3. Add a host to the conformance suite: implement
   `Atoms\Tests\Integration\Adapters\Host\AdapterHost`
   (`tests/Integration/Adapters/Host/AdapterHost.php`) for your adapter, and
   run it through `Atoms\Tests\Integration\Adapters\AdapterConformanceTestCase`
   with the existing case table (`Atoms\Tests\Integration\Adapters\CallbackCases::all()`)
   unmodified. That AdapterHost interface and that case table are the
   definition of done — not a bespoke test suite for the new adapter.
4. Make `AdapterHost::service()` resolve `AtomsClient::class` **and**
   `TicketIssuer::class`. Both are gated on the same `'client'` capability
   (S1/S8/S9), deliberately: an issuer is built from the same `AtomsConfig` the
   client is, so a host that supplies one and not the other has a wiring bug
   rather than a missing capability. S9 additionally asserts the host's config
   path yields a usable `wsUrl()` — one endpoint serving both transports.
