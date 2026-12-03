# Atoms

Atoms lets you deploy persistent objects written in PHP, Rust or Go. Each Atom has its own SQLite database and can communicate with clients over WebSockets.

Atoms bundles your Atom classes and their dependencies with a WebAssembly-based PHP runtime. Each Atom instance runs in its own Cloudflare Durable Object.

While your Atoms objects are running inside of Cloudflare, your monolith treats them just like ordinary PHP objects. Think of any entity in your app that could use its own database and its own direct channel of communication with your end users - a game room, a document, a chat thread - and it could become an Atom.

```php
namespace App\Atoms;

use Atoms\Atom;

class GameRoom extends Atom
{
    public function join(string $player): int
    {
        $this->db()->execute('INSERT INTO players (name) VALUES (?)', [$player]);

        return (int) $this->db()->query('SELECT COUNT(*) c FROM players')[0]['c'];
    }
}
```

```php
$count = Atoms::get(GameRoom::class, 'room-42')->join('ada');
```

## Getting started

For Laravel applications written in Go, the [Go quickstart](go/README.md) walks through calling a typed guest from a native handler, running it locally and deploying with `atoms-go`. The [guest SDK guide](go/sdk/README.md) covers transactions, callbacks, alarms and WebSockets.

Atoms is pre-1.0 and self-hosted: you deploy the Worker runtime to your own Cloudflare account. It ships with adapters for Laravel and Symfony, and can also be used from plain PHP.

In a Laravel app, install the packages and scaffold the Worker directory:

```sh
composer require atoms/laravel:^0.13
composer require --dev atoms/cli:^0.13 atoms/phpstan-rules:^0.13 atoms/testing:^0.13
php artisan atoms:install
npm exec --yes --package=@atomsphp/runtime-cloudflare@0.13.0 -- \
  atoms-runtime-cloudflare init atoms-worker
cd atoms-worker && npm ci && cd ..
```

Commit `atoms-worker/` to your repository. From there, you can run your Atoms locally (no Cloudflare account required) or deploy them to Cloudflare:

```sh
vendor/bin/atoms dev
vendor/bin/atoms deploy
```

For full setup guides (Laravel, Symfony, and plain PHP), WebSockets, callbacks, and testing, see [docs.atomsphp.dev](https://docs.atomsphp.dev). Working sample apps live in [`examples/laravel/`](examples/laravel/) and [`examples/plain-php/`](examples/plain-php/).

## Project structure

This monorepo contains the native clients, framework adapters, guest SDKs and shared Cloudflare Worker runtime.

| Directory | Description |
|---|---|
| [`go/`](go/) | Go client, Laravel adapter, TinyGo guest SDK, harness and CLI |
| [`rust/`](rust/) | Rust client, Laravel adapter, guest SDK and shared Wasm packager |
| [`packages/`](packages/) | The PHP packages published to Packagist |
| [`cloudflare/`](cloudflare/) | The Cloudflare Worker runtime, runtime spec, and conformance suite |
| [`examples/`](examples/) | Sample Laravel and plain-PHP applications |
| [`docs/`](docs/) | Internal architecture docs, conventions, and error catalog |
| [`docs-site/`](docs-site/) | Documentation site source ([docs.atomsphp.dev](https://docs.atomsphp.dev)) |
| [`action/`](action/) | GitHub Action for deploying Atoms |
| [`site/`](site/) | Marketing site source |
| [`tests/`](tests/) | Cross-package integration tests |

### PHP packages

| Package | Description |
|---|---|
| [`atoms/core`](packages/core/) | Core runtime API (`Atom` base class, database interface, serialization, migrations, error codes). |
| [`atoms/client`](packages/client/) | Framework-agnostic client SDK for calling Atoms and handling callbacks. |
| [`atoms/laravel`](packages/laravel/) | Laravel integration: service provider, `Atoms` facade, queue bridge, and Artisan commands. |
| [`atoms/symfony`](packages/symfony/) | Symfony bundle: DI configuration, routing, Messenger bridge, and console commands. |
| [`atoms/cli`](packages/cli/) | The `atoms` CLI (`init`, `make:atom`, `validate`, `build`, `dev`, `deploy`, `status`, `rollback`, `secrets:*`). |
| [`atoms/testing`](packages/testing/) | `AtomHarness` and fakes for testing Atoms locally without a Worker. |
| [`atoms/phpstan-rules`](packages/phpstan-rules/) | PHPStan rules that catch invalid code across the monolith/Atom boundary. |
| [`atoms/database-illuminate`](packages/database-illuminate/) | Optional package to use Laravel's query builder and Eloquent inside an Atom. |

## Working on this repository

You don't need a Cloudflare account to run any of the test suites locally.

### PHP packages

From the repository root:

```sh
composer install
composer test
composer stan
```

To run a single package's tests:

```sh
composer test -- --testsuite=core
```

### Cloudflare Worker

From `cloudflare/worker`:

```sh
npm ci
npm run bundle
npx wrangler dev
```

Then run the conformance suite in another terminal:

```sh
ATOMS_BASE_URL=http://127.0.0.1:8787 node test/conformance.mjs
```

`npm ci` downloads the WebAssembly PHP runtime from npm and stages it into a gitignored directory. A few conformance checks wait for Durable Object eviction, so a full run takes a few minutes.

## Contributing & license

See [`CONTRIBUTING.md`](CONTRIBUTING.md) for development guidelines and [`SECURITY.md`](SECURITY.md) for reporting vulnerabilities.

Atoms is licensed under the [MIT License](LICENSE). License details for the upstream WebAssembly PHP runtime and other third-party components are listed in [`cloudflare/THIRD_PARTY_NOTICES.md`](cloudflare/THIRD_PARTY_NOTICES.md).
