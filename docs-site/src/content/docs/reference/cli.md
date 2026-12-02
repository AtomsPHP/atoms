---
title: CLI reference
description: The atoms commands for project setup, validation, builds, local development, and Cloudflare operation.
---

For Rust projects, install `atoms` with `cargo install --locked atoms-packager`. PHP projects can use Composer’s project-local `vendor/bin/atoms`. Both accept `--root` to select the application root.

| Command | Purpose |
|---|---|
| `init` | Create `atoms.json` and `atoms-composer.json`; print the pinned runtime scaffold command. |
| `make:atom NAME` | Scaffold an Atom; optionally add Methods, a first migration, or WebSocket handlers. |
| `validate [ARTIFACT]` | Check the configured PHP and Rust Atoms, or validate a saved Rust artifact. |
| `build` | Build a PHP bundle and manifest, a Rust artifact for each guest crate, or both. |
| `stage ARTIFACT...` | Stage saved Rust artifacts in a Worker. Use `--php FILE` to include a generated PHP bundle. |
| `diff` | Compare the current manifest with a saved manifest. |
| `dev` | Build and run the local Worker through its installed Wrangler. |
| `deploy` | Build, stage, and deploy through the installed Wrangler; `--dry-run` packages without deploying. |
| `status` | List deployed Worker versions for an environment. |
| `rollback [VERSION]` | Move a Worker to an earlier version (default: the previous one). |
| `secrets:set KEY [VALUE]` | Set a secret readable by Atom code through `$this->config()`. |
| `secrets:list` | List Worker secret names for an environment. |
| `shared-secret:set` | Set `ATOMS_SHARED_SECRET` (or, with `--previous`, the rotation overlap) on the Worker, read from stdin. |
| `shared-secret:unset` | Remove the rotation overlap secret from the Worker, closing a rotation window. |
| `token` | Print the bearer derived from `ATOMS_SHARED_SECRET`, for hand-issued requests. |
| `phpstan:install` | Create a separate PHPStan configuration for Atoms, preserving existing files. |
| `ai:install` | Install or regenerate the Atoms agent guidance. |

## Local development

[Initialize the project](/getting-started/install/#initialize-the-project)
and install the Worker dependencies first, then run:

```bash
vendor/bin/atoms make:atom GameRoom --with-methods --with-migration
vendor/bin/atoms dev --env staging --callback-url http://127.0.0.1:8000/atoms/callback
```

`dev` builds the bundle and starts the Worker. `validate` and `build` check
bundled PHP code, including PHP migrations, against the PHP version selected
in `atoms.json`. Methods and Jobs run on your application's PHP version.

For a direct function call, the CLI looks for a Worker built-in or a
declaration in a bundled project file or eager vendor `autoload.files` entry.
On PHP 8.3, `array_find()` needs a polyfill. If an Atom dependency supplies it,
run `vendor/bin/atoms build` to cache the dependency. Then `validate` can check
the call offline when the vendor cache matches both files and the selected guest.

When you change `php` in `atoms.json`, run `vendor/bin/atoms build` again.
The build keeps the package versions in `atoms-composer.lock` and verifies
their requirements against the selected guest's PHP and extensions. The
lockfile's `platform-overrides` records the guest used for the original
resolution. An incompatible locked package causes `ATOMS-E079`.

To select fresh package versions for the new guest, remove
`atoms-composer.lock` and run `vendor/bin/atoms build`. Composer selects
versions allowed by `atoms-composer.json`. Review and commit the new lockfile
with the change to `atoms.json`.

## Deployment

After [configuring deployment](/guides/deploy/):

```bash
vendor/bin/atoms deploy --env production
vendor/bin/atoms status --env production
```

Add `--dry-run` to check packaging without deploying or needing Cloudflare
credentials. Use `--outdir <directory>` to keep the packaged files. See
[Check deployment packaging](/guides/deploy/#check-deployment-packaging).

To restore a selected Worker version, follow [Rollback](/guides/rollback/).

After changing `php` in `atoms.json`, run `atoms dev --env <environment>` to rebuild the staged bundle. The `--no-build` option requires a staged bundle compatible with the installed Worker (the staged Rust ABI, when present, must match `atoms-worker/release/rust-abi`, and the staged PHP series, when present, must match `atoms.json`). `atoms deploy` prints the exact PHP interpreter version when staging PHP Atoms before invoking Wrangler. With `--bundle`, the saved manifest selects the PHP series, even if the project's current setting differs.

## Command options

- **`init`** — `--project` (defaults to the directory name), `--path` (defaults to `.` in a Rust Atom crate and `app/Atoms` elsewhere). Refuses if `atoms.json` already exists. Also appends `/.atoms/` and `/.env.atoms.*` to `.gitignore`, each only if absent.
- **`make:atom NAME`** — `--with-methods`, `--with-migration`, `--websocket`. `NAME` must be a valid PHP class name.
- **`phpstan:install`** — creates `phpstan.atoms.neon` with the Atoms rules, level 8, and Atom/shared source paths from `atoms.json`. Existing files are preserved, including application PHPStan configs. After creating an Atom, run `vendor/bin/atoms validate` for the selected Worker and `vendor/bin/phpstan analyse --configuration=phpstan.atoms.neon` for type and boundary checks. Install `atoms/phpstan-rules` as a development dependency if the command reports it missing. Laravel's `atoms:install` runs this step automatically.
- **`validate`** accepts `--json` for machine-readable output and `--wasm FILE` to select a compiled module for a single guest. Pass an artifact path to check an existing `.atmr` file.
- **`build`** writes to `.atoms/build` or the directory given by `--out`. Use `--wasm FILE` to select a compiled module for a single Rust guest. For PHP, `--fast` skips the vendor stage and refuses with `ATOMS-E107` if `atoms-composer.json` declares packages.
- **`diff`** — `--against` a saved `manifest.json` to compare with the current one.
- **`dev`** — `--env` (required), `--port` (defaults to `8787`), `--callback-url` (overrides everything else; otherwise `ATOMS_CALLBACK_URL` from the environment this command was started with, then from `.env.atoms.<env>`, then the selected environment's `callback_url`), `--worker-dir` (defaults to `atoms-worker/` beside `atoms.json`), `--bundle` to stage a prebuilt PHP bundle instead of building (relative to the current directory), `--manifest` (requires `--bundle`; relative to the current directory, defaulting to `manifest.json` beside `--bundle`), `--rust-bundle` (repeatable, one per precompiled `.atmr` Rust Atom artifact; combine with `--bundle` for a mixed PHP + Rust Worker), `--no-build` to reuse the bundle already staged in the Worker project (cannot be combined with `--bundle` or `--rust-bundle`).
- **`deploy`** — `--env` (required), `--dry-run` to package without uploading or deploying, `--outdir` to retain Wrangler output (relative to the current directory; also accepted on a real deploy), `--bundle` to deploy a prebuilt PHP bundle instead of building (relative to the current directory), `--manifest` (requires `--bundle`; relative to the current directory, defaulting to `manifest.json` beside `--bundle`), `--rust-bundle` (repeatable, one per precompiled `.atmr` Rust Atom artifact; combine with `--bundle` for a mixed PHP + Rust Worker), `--worker-dir`, `--callback-url` (overrides everything else; otherwise `ATOMS_CALLBACK_URL` from the environment this command was started with, then from `.env.atoms.<env>`, then the selected environment's `callback_url` — the same order `dev` uses).
- **`status`**, **`secrets:list`**, **`shared-secret:unset`** — `--env` (required), `--worker-dir`.
- **`rollback [VERSION]`** — `--env` (required), `--message`/`-m`, `--worker-dir`. `VERSION` defaults to the previous version.
- **`secrets:set KEY [VALUE]`** — `--env` (required), `--worker-dir`. Reads the value from stdin when the `VALUE` argument is omitted.
- **`shared-secret:set`** — `--env` (required), `--worker-dir`, `--previous` to target `ATOMS_SHARED_SECRET_PREVIOUS` instead of `ATOMS_SHARED_SECRET`, `--force` to overwrite an existing value. Reads the secret from stdin. Leaves an existing secret unchanged unless you pass `--force`.
- **`token`** — `--worker-dir` (defaults to `atoms-worker/` beside `atoms.json`). There is no `--env`: the bearer is derived from `ATOMS_SHARED_SECRET` alone, and the Worker directory is the same for every environment.
- `ai:install` accepts the common `--root` option. It regenerates the project skills and the section between the Atoms markers in `AGENTS.md`.

## Rust packager (`atoms-packager`)

Install the native `atoms` executable with `cargo install --locked atoms-packager`. In Rust projects it directly packages the compiled guest and invokes Wrangler for Worker operations. The Rust Worker scaffold (`atoms-runtime-cloudflare init atoms-worker --rust`) installs the Wrangler dependencies without PHP-Wasm. In PHP and mixed projects, the executable forwards to the project's `vendor/bin/atoms`.

`build` and `validate` work from a Rust Atom crate or a subdirectory. At an application root, `paths.atoms` in `atoms.json` selects the sources. It can point to one Rust crate or a directory of PHP Atoms and Rust guest crates. Each Rust crate directly under that directory has its own `Cargo.toml` and `atom.json`. A Rust host can use PHP Atoms with the same layout as a PHP host.

The CLI looks for compiled modules in `target/wasm32-unknown-unknown/release` in the crate or enclosing workspace. It honors `CARGO_TARGET_DIR`. When there are several modules, the embedded descriptor identifies candidates and the native packager checks the selected module. For custom layouts or ambiguous outputs, use `atoms build --root path/to/crate --wasm path/to/module.wasm`.

```bash
atoms validate
atoms build
atoms dev --env staging
atoms deploy --env production --dry-run
```

Each Rust crate produces `.atoms/build/<crate-directory>.atmr`. To use saved artifacts, pass them explicitly to `validate`, `stage`, `dev`, or `deploy`. In this example the crate directory is named `counter`.

```bash
atoms validate .atoms/build/counter.atmr
atoms stage .atoms/build/counter.atmr --worker atoms-worker
atoms deploy --env production --rust-bundle .atoms/build/counter.atmr
```

## Secrets

`secrets:set NAME` maps application-facing names through the Worker's configured
allowlist prefix, normally `ATOMS_CONFIG_`; `shared-secret:set` and
`shared-secret:unset` manage the authentication secret, which Atom code can
never read. See [Secrets and authentication](/guides/secrets/) for both, and for
`atoms token`.

`dev` and `deploy` check that the runtime stamp matches the CLI's exact release
before building. See [Upgrade the runtime](/guides/deploy/#upgrade-the-runtime)
for the upgrade command and which files it replaces.

## Wrangler resolution

Deployment commands use, in order:

1. absolute `ATOMS_WRANGLER_BIN`;
2. `node_modules/.bin/wrangler` under the selected Worker directory;
3. a global `wrangler` on `PATH`.

Run `npm ci` in the Worker directory to install its pinned Wrangler version.

## Credentials

Atoms passes `CLOUDFLARE_API_TOKEN` to Wrangler through the child-process
environment, not command-line arguments. The deployment summary shows the
token's source and masks its value. The summary may show
`CLOUDFLARE_ACCOUNT_ID`, which identifies the Cloudflare account. Atoms does
not control what other tools or applications write to their logs.

Atoms reads both values from the command's environment first, then from
[`.env.atoms.<env>`](/guides/configuration/#envatomsenvironment) beside
`atoms.json`. For the account ID, it also falls back to
`environments.<env>.account_id`.
There is no `--account-id` flag and no `--api-token`: a credential in argv is
visible to every process on the machine. See
[Authenticate with Cloudflare](/guides/deploy/#authenticate-with-cloudflare).

This applies to every command that contacts Cloudflare, not only `deploy` —
`status`, `rollback`, `secrets:set`, `secrets:list`, `shared-secret:set` and
`shared-secret:unset` read the same two environment layers for the same two
values. A `.env.atoms.<env>` that exists but cannot be parsed is
[ATOMS-E109](/reference/errors/#atoms-e109) on any of them.

`atoms status` reports Worker versions. It does not report an endpoint URL from
`atoms.json`; configure the monolith's independent `ATOMS_ENDPOINT` yourself.

For data recovery limitations, see [Rollback](/guides/rollback/#data-recovery).
