---
title: Adapter contract
description: What Laravel, Symfony, and plain-PHP hosts provide to atoms/client.
---

An adapter connects the framework-agnostic `atoms/client` library to a framework's configuration, container, router, queue, HTTP implementation, and logger. Everything on this page runs in your application, not inside an Atom.

The full contract lives in [`docs/adapters.md`](https://github.com/AtomsPHP/atoms/blob/main/docs/adapters.md).

## The shared contract

Every supported host supplies:

| Concern | What it does | Contract |
|---|---|---|
| **Outbound HTTP** | Sends the client's requests to the Atoms Worker | PSR-18 client and PSR-17 request/stream factories |
| **Callback queue** | Receives jobs an Atom dispatches | `Atoms\Client\Callback\QueueBridge` |
| **Configuration** | Gives the client its settings from the framework | `AtomsConfig::fromArray()` |
| **Callback route** | The endpoint the Worker calls back into | POST-only; passes the raw body and `X-Atoms-*` headers through |
| **Logging** | Receives logs from the client and callback kernel | Optional PSR-3 logger passed to both |
| **Methods construction** | Instantiates your Methods classes | Optional PSR-11 container, otherwise direct construction |
| **Ticket minting** | Issues the signed tickets browsers use to connect to an Atom | `Atoms\Client\Tickets\TicketIssuer`, built from the same `AtomsConfig` as the client |
| **Replay defense** | Rejects a callback delivered more than once | Configurable Redis or database `NonceStore`; no implicit memory fallback |

A [conformance suite](https://github.com/AtomsPHP/atoms/tree/main/tests/Integration/Adapters) checks this contract against the Laravel, Symfony, and plain-PHP adapters.

## Laravel for Rust

The native [`atoms-laravel`](/getting-started/laravel-rust/) crate implements the same host contract for `laravel-rust` (`0.1.1`) applications on top of `atoms-client` and `atoms-callbacks`:

- **Outbound HTTP**: Laravel's HTTP client in application scope (so Laravel's HTTP fake can intercept calls).
- **Configuration and container**: `AtomsServiceProvider` registers `AtomsConfig`, binds `Client` as an async singleton, and adds the `atoms:dev`, `atoms:deploy`, `atoms:status`, and `atoms:rollback` command wrappers.
- **Callback route, Methods, and jobs**: mounts `POST /atoms/callback` (configurable), resolves services in request scope for handlers registered via `CallbackConfig::method()`, and dispatches typed Laravel jobs registered via `CallbackConfig::job()`.
- **Ticket minting and replay defense**: derives bearer, callback, and ticket keys with the same HKDF labels and ships database, Redis, and explicit test memory nonce stores.

Its callback receiver is verified against the PHP adapters' shared `CallbackCases::all()` case table.

## Before you deploy

Configure Redis or database nonce storage before accepting callbacks. The
adapters supply both implementations. PHP-FPM, multiple web workers on one
host, and recreated request containers need shared replay history.

Unconfigured callbacks return `503`; the adapters do not fall back to memory.
The explicit `memory` driver is for development and tests that retain the same
store instance. See [callback replay protection](/guides/callbacks/#store-callback-nonces)
for setup, atomicity, retention, and upgrade instructions.

Configure a queue bridge so an Atom can dispatch jobs.

### Shared secret validation

`AtomsConfig` validates the [shared secret](/guides/secrets/#the-shared-secret) when constructed. A missing or malformed value raises [ATOMS-E105](/reference/errors/#atoms-e105).

| Host | Validation timing |
|---|---|
| Laravel | On first resolution of `AtomsConfig` or a service that needs it, such as `AtomsClient`. Boot and `artisan list` may succeed without checking the secret. |
| Symfony | When the container constructs `AtomsConfig`. Missing configuration or an unset `%env(...)%` may fail earlier. |
| Plain PHP | During `AtomsBootstrap::create()` or `CallbackKernelFactory::create()`. |

To check Laravel before deployment, run this command with the deployment's environment and cached configuration:

```bash
php artisan atoms:check
```

This resolves `AtomsConfig`, checking the local shared secret format (`ATOMS_SHARED_SECRET` and any configured `ATOMS_SHARED_SECRET_PREVIOUS`) and ticket TTL. Configure the application and Worker from the same secret value, then test authentication with a bearer-protected call or signed callback.

## Writing another adapter

Implement every row in the table, then run the conformance suite against your adapter. The Laravel adapter shows how: [`LaravelHost.php`](https://github.com/AtomsPHP/atoms/blob/main/tests/Integration/Adapters/Host/LaravelHost.php) and [`LaravelAdapterConformanceTest.php`](https://github.com/AtomsPHP/atoms/blob/main/tests/Integration/Adapters/LaravelAdapterConformanceTest.php).

- The callback route is a signed machine-to-machine endpoint, so don't apply browser or API middleware such as CSRF or sessions to it.
- Hand `CallbackKernel` the request body exactly as it arrived. Middleware that parses and re-encodes the JSON breaks the signature check.
- Keep framework types out of `atoms/core` and `atoms/client`.
