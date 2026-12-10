---
title: Compatibility
description: The versions that make up Atoms 0.12 and the toolchain it supports.
---

Atoms releases its PHP packages, Rust crates, Worker runtime, and deploy Action together,
under one version number.

| Component | 0.12 support |
|---|---|
| `atoms/core` | `^0.12`; a stable API that grows by addition |
| `atoms/client`, adapters, testing, rules, CLI | `^0.12` |
| `atoms/database-illuminate` | `^0.12`, installed inside the Atom through `atoms-composer.json` |
| `@atomsphp/runtime-cloudflare` | `0.12.1` |
| Deploy Action | `AtomsPHP/atoms/action@v0.12.1` (the tag never moves) |

Keep every component on the same release. If your `atoms/core` version is
outside the range the runtime supports, the Worker rejects the bundle with
[ATOMS-E043](/reference/errors/#atoms-e043).

`atoms-worker/atoms-runtime.json` records the runtime release your Worker
directory came from, and it must match the CLI's release. `atoms dev` and
`atoms deploy` check it before building and report
[ATOMS-E108](/reference/errors/#atoms-e108) if it is missing or different.
After updating the PHP packages, follow
[Upgrade the runtime](/guides/deploy/#upgrade-the-runtime).

Before 1.0, APIs outside `atoms/core` may change between minor versions. Patch
releases stay within the declared Composer constraints. Commit your lockfiles
so application and Worker installs are repeatable.

## Host and toolchain support

| Component | Dependency constraint | Supported versions, tested in CI |
|---|---|---|
| Host PHP | `^8.3` | PHP 8.3, PHP 8.4, PHP 8.5 and PHP 8.6 |
| Node.js | `>=22.12.0` | Node.js 22, 24 and 26 |
| Wrangler | `4.165.0` | Wrangler 4.165.0 |

Host PHP runs your application and CLI. The Worker supports PHP 8.3, 8.4 and 8.5.
The top-level `php` field in `atoms.json` selects the interpreter for all Atoms
in the project. Its default is `"8.3"`. Atom classes, Support
code, bundled shared code, migrations and dependencies run on that interpreter.

A new scaffold installs the Atoms-built interpreter selected in `atoms.json`.
After changing minors, rerun the scaffold upgrade and `npm ci`. Pass
`--php all` to scaffold init or upgrade to install every supported minor for
deployments of saved bundles. A build includes the interpreter selected by its manifest. The CLI includes a measured
extension, class and function inventory for each minor, so you can validate and
build before installing a Worker scaffold.

The interpreters use OpenSSL 3.5.9. Code using `OPENSSL_SSLV23_PADDING` raises
an undefined-constant error. Passing its former value `2` to
`openssl_public_encrypt()` or `openssl_private_decrypt()` returns `false`.
Update both ends of any protocol that uses this padding and retain a compatible
reader for existing ciphertext before upgrading.

PHPStan uses its own configured PHP version for every file in an analysis.
Run `vendor/bin/atoms validate` to check guest syntax, built-ins and extensions
at the selected Worker version, and PHPStan to check types and boundary rules.
A newer PHPStan target can accept code the Worker rejects. An older PHPStan
target can report a parse error or `class.notFound` for valid guest code.
For separate targets, analyse Atom and Support files at the guest version,
Methods and Jobs at the host version, and shared files at both versions.

## Worker PHP extensions

`atoms validate` checks built-in function and class names against these Worker
extensions. `atoms build` uses their versions when Composer resolves dependencies
in `atoms-composer.json`.

`bcmath`, `calendar`, `core`, `ctype`, `curl`, `date`, `dom`, `exif`, `fileinfo`, `filter`, `gd`, `hash`, `iconv`, `json`, `libxml`, `mbstring`, `openssl`, `pcre`, `pdo`, `pdo_sqlite`, `phar`, `random`, `reflection`, `session`, `simplexml`, `soap`, `spl`, `sqlite3`, `standard`, `tokenizer`, `xml`, `xmlreader`, `xmlwriter`, `zend opcache`, `zip`, `zlib`.

PHP 8.5 also includes `lexbor`, `uri`.

Composer includes `core` and `standard` in the `php` package. To require
`zend opcache`, use `ext-zend-opcache`.

Some extensions compiled into the Atoms interpreter are restricted by the
Cloudflare Workers WebAssembly sandbox:

- **SQLite (`pdo`, `pdo_sqlite`, `sqlite3`)**: For persistent SQLite data, use
  `$this->db()` or its [PDO connection](/reference/pdo/). A connection you open
  directly with `pdo_sqlite` or `sqlite3` uses guest memory and loses its data
  when the Worker evicts the Atom.
- **Networking (`curl`, `soap`)**: The WebAssembly guest has no direct outbound
  network sockets. Use the [outbound HTTP client](/guides/outbound-http/)
  to call HTTPS APIs. Run code that needs native cURL, network streams or SOAP in a
  [Methods class](/guides/methods/) via `$this->app()` or an
  [AtomJob](/guides/jobs/) via `$this->dispatch()`.
- **Sessions (`session`)**: PHP session storage lives in ephemeral guest memory
  and is lost on eviction; store persistent Atom state in SQLite via `$this->db()`.

## Laravel and Illuminate

`atoms/laravel` supports Laravel 11, 12 and 13, tested in CI across these combinations:

| Laravel | Orchestra Testbench constraint | Host PHP |
|---|---|---|
| Laravel 11 | `^9.0` | PHP 8.3, PHP 8.4 and PHP 8.5 |
| Laravel 12 | `^10.0` | PHP 8.3, PHP 8.4 and PHP 8.5 |
| Laravel 13 | `^11.0` | PHP 8.3, PHP 8.4, PHP 8.5 and PHP 8.6 |

Laravel 11 and 12 require Guzzle 7, which uses `guzzlehttp/psr7` 2.x. Laravel 13
also supports Guzzle 8 with `guzzlehttp/psr7` 3.x.

The optional `atoms/database-illuminate` bridge runs inside an Atom and allows
Illuminate Database 12 and 13, independently of your application's Laravel version.

## Symfony

`atoms/symfony` supports Symfony 6.4 and 7.x. CI tests the bundle on Symfony
6.4 and 7.4. The standalone `atoms/cli` also supports Symfony 8 components.

## Laravel for Rust and Rust Atoms

Starting with 0.12.1, the Rust crates on crates.io use the coordinated Atoms version.
Atoms 0.12.0 shipped with version 0.1.0 of the Rust crates.

| Component | Version / requirement | Notes |
|---|---|---|
| `atoms-laravel`, `atoms-client`, `atoms-callbacks`, `atoms-wire`, `atoms-guest`, `atoms-harness`, `atoms-packager` | `0.12.1` on crates.io | Edition `2024`, MSRV `1.99`; tested in CI on Rust `1.100.1` |
| `laravel-rust` | `=0.1.1` | Host framework supported by `atoms-laravel` (imported as `laravel`) |
| Rust guest ABI | `1` (`wasm32-unknown-unknown`) | Advertised in `atoms-worker/release/rust-abi`; requires a Worker runtime and `atoms/cli` release with Rust guest ABI 1 and `--rust-bundle` support |

Add `atoms-harness` to the Atom crate's `[dev-dependencies]` for native SQLite tests.
