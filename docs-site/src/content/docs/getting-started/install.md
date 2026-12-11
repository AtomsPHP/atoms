---
title: Install
description: Requirements, PHP packages, the Cloudflare runtime, and initial project setup.
---

:::caution[Pre-1.0]
Atoms is currently experimental and in early stages. The goal is to keep the current `atoms/core` runtime API frozen and only add to it.
:::

## Requirements

- PHP 8.3–8.6 on the application host
- The `ext-pdo_sqlite` host extension if you use `atoms/testing`
- Composer 2
- Node.js 22.12.0 or later for the Cloudflare Worker toolchain
- Rust `1.100.1` via `rustup` (MSRV `1.99`, edition `2024`, plus the `wasm32-unknown-unknown` target for Rust Atoms) if you use Laravel for Rust or Rust-authored Atoms
- A Cloudflare account for deployment

See [Compatibility](/reference/compatibility/#host-and-toolchain-support) for
dependency constraints and tested versions. Your application and the Atoms CLI
use host PHP. The Worker defaults to PHP 8.3. Set `"php": "8.4"` or
`"php": "8.5"` in `atoms.json` to select a newer interpreter for Atom classes,
Support code, migrations, and bundled dependencies. Shared code must run on
both your host and your selected Worker version.

## PHP

<!-- BEGIN generated Laravel compatibility -->
Supports Laravel 11, 12 and 13 (tested in CI). See [Laravel and Illuminate compatibility](/reference/compatibility/#laravel-and-illuminate).
<!-- END generated Laravel compatibility -->

To try Atoms before installing it, [play a game of Mancala and read the PHP that handles a move](/getting-started/laravel/#play-a-game-of-mancala). To create an application, follow [New Laravel application](/getting-started/laravel/#new-laravel-application).

Choose the adapter for the application you already have:

```bash
# Laravel
composer require atoms/laravel

# Symfony
composer require atoms/symfony

# Vanilla PHP
composer require atoms/client
```

Install the CLI for development and deployment:

```bash
composer require --dev atoms/cli
```

To use Eloquent inside your Atom (with Atom-specific models only!), you need to install a package that runs _inside_ your Atom. See [Eloquent and the query builder](/guides/eloquent/).

## Rust

For [Laravel for Rust](/getting-started/laravel-rust/) (`laravel-rust = 0.1.1`) or framework-independent Rust applications, install the adapter or client from crates.io:

```bash
# Laravel for Rust
cargo add atoms-laravel

# Framework-independent Rust client
cargo add atoms-client
```

For [Rust-authored Atoms](/guides/rust-atoms/), add `atoms-guest` to the separate crate that compiles your Atom to Wasm, add the `wasm32-unknown-unknown` target, and install `atoms-packager`:

```bash
rustup target add wasm32-unknown-unknown
cargo add atoms-guest
cargo install --locked atoms-packager
```

For native SQLite tests, run `cargo add --dev atoms-harness` in the Atom crate. See [Test offline](/guides/rust-atoms/#test-offline).

Local development and deployment use `atoms/cli` and `atoms-worker/` (see [Initialize the project](#initialize-the-project) below). Deploying Rust Atoms requires an `atoms/cli` release with `--rust-bundle` support and a `@atomsphp/runtime-cloudflare` release that includes Rust guest ABI 1 (`atoms-worker/release/rust-abi`).

## Static Analysis

Add the static rules that protect the PHP↔Worker boundary:

```bash
composer require --dev atoms/phpstan-rules
```

Then include its configuration from your PHPStan config:

```text
includes:
    - vendor/atoms/phpstan-rules/rules.neon
```

## Initialize the project

```bash
vendor/bin/atoms init
```

The `init` command creates `atoms.json` and `atoms-composer.json`, appends `/.atoms/` and `/.env.atoms.*` to your `.gitignore`, and prints the version-pinned scaffold command for your installed CLI.

Create the Cloudflare Worker runtime matching your CLI release (use the command `atoms init` printed if you are on another version):

```bash
npm exec --yes --package=@atomsphp/runtime-cloudflare@0.13.0 -- \
  atoms-runtime-cloudflare init atoms-worker
cd atoms-worker
npm ci
cd ..
```

Then fill in the generated `atoms.json` — at minimum a non-empty
`worker_name` for each environment you deploy to. Declare a
`callback_url` on that environment when its Worker must call `app()` or `dispatch()`;
the deployed Worker URL belongs in the monolith's independent
`ATOMS_ENDPOINT`. See
[Configuration](/guides/configuration/) for every key, and for which settings
belong in `atoms-worker/wrangler.jsonc` instead.

Values that belong to your machine rather than to the repository — a Cloudflare
API token for local deploys, a callback URL pointing at your own tunnel — go in
[`.env.atoms.<environment>`](/guides/configuration/#envatomsenvironment) beside
`atoms.json`, which is the gitignored file `init` just made room for. It is
optional; nothing needs one to start.

## Next

Continue with [Laravel](/getting-started/laravel/), [Laravel for Rust](/getting-started/laravel-rust/), [Symfony](/getting-started/symfony/), or [plain PHP](/getting-started/plain-php/), write [Rust Atoms](/guides/rust-atoms/), then [deploy the Worker](/guides/deploy/).
