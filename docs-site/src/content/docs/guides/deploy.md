---
title: Deploy
description: Build an Atom bundle and deploy its Worker to your Cloudflare account.
---

You deploy Atoms to your own Cloudflare account with `vendor/bin/atoms`, which
runs the Wrangler installed in `atoms-worker/`.

## Prepare the Worker

Follow [Initialize the project](/getting-started/install/#initialize-the-project)
to set up `atoms-worker/`, and run `npm ci` inside it after every fresh
checkout.

## Authenticate with Cloudflare

Deploys authenticate with a Cloudflare API token that has permission to edit
Workers Scripts in the target account. In CI, set `CLOUDFLARE_API_TOKEN` as a
job variable from your secret store.

On your own machine, you can log in with the installed Wrangler instead:

```bash
cd atoms-worker
./node_modules/.bin/wrangler login
cd ..
```

Or put the token in the gitignored
[`.env.atoms.<environment>`](/guides/configuration/#envatomsenvironment) file
for the environment you deploy to:

```bash
# .env.atoms.production
CLOUDFLARE_API_TOKEN=…
```

## Build and deploy

Check that your host adapter is ready first; [Before you
deploy](/concepts/adapters/#before-you-deploy) lists what it must provide.
Then deploy an environment:

```bash
vendor/bin/atoms deploy --env production
```

`deploy` validates and bundles your Atom PHP source along with the packages in
[`atoms-composer.json`](/guides/configuration/#atoms-composerjson), then
deploys the Worker through Wrangler. The Worker executes the source using its
PHP interpreter.

Before deployment starts, the CLI prints the settings it will use and [where each one came
from](/guides/environments/#where-values-come-from).

To check your Atom code without deploying, run `atoms validate` (add `--json`
for JSON output). To produce a bundle for inspection or a later deploy, run
`atoms build`.

### Rust and mixed Workers

To deploy precompiled [Rust Atoms](/guides/rust-atoms/), pass `--rust-bundle` once per `.atmr` artifact (requires `atoms-packager` on `PATH` and a Worker runtime supporting Rust guest ABI 1):

```bash
vendor/bin/atoms deploy --env production --rust-bundle .atoms/counter.atmr
```

To deploy PHP and Rust Atoms in the same Worker, build your PHP bundle first and pass `--bundle` (and optional `--manifest`) alongside `--rust-bundle`:

```bash
vendor/bin/atoms build
vendor/bin/atoms deploy --env production \
  --bundle .atoms/build/bundle-<content-hash>.tar.gz \
  --manifest .atoms/build/manifest.json \
  --rust-bundle .atoms/counter.atmr
```

## Check deployment packaging

Check local packaging without uploading or needing Cloudflare credentials:

```bash
vendor/bin/atoms deploy --env production --dry-run
```

This builds and stages the bundle with the selected environment's settings.
It does not test the deployed Worker. Add `--outdir <directory>` to keep the
packaged files.

### Known PHP-Wasm bundler warnings

Wrangler can report `duplicate-object-key` and `direct-eval` warnings when
it bundles the WordPress Playground PHP-Wasm loader. The duplicate settings
have identical values, and Atoms does not load the additional Wasm libraries
that use the `eval` calls. Packaging can proceed with these warnings.

## Set the shared secret

After the first deploy, set `ATOMS_SHARED_SECRET` on the Worker. The Worker
answers only `/healthz` until it has one. [Secrets and
authentication](/guides/secrets/#the-shared-secret) shows how.

## Verify the deployment

List the Worker's versions with:

```bash
vendor/bin/atoms status --env production
```

Cloudflare [propagates code updates over time](https://developers.cloudflare.com/durable-objects/platform/known-issues/#code-updates),
so old and new versions can run at the same time. Neither `status` nor
`/healthz` confirms that every Atom has updated.

[Code updates](https://developers.cloudflare.com/durable-objects/concepts/durable-object-lifecycle/#code-updates)
can restart active Atoms. Committed SQLite data survives, but in-memory state
is lost. Calls may fail and WebSockets may disconnect during
[shutdown](https://developers.cloudflare.com/durable-objects/concepts/durable-object-lifecycle/#shutdown-behavior).
Reconnect sockets and make mutating calls safe to repeat before retrying them.

### Stage application and Atom releases

1. Deploy compatible Atom changes before application code that uses them.
2. Check new behavior through the application with a read-only or idempotent
   call. This checks one Atom, so keep a fallback for instances still updating.
3. Remove old behavior once callers have migrated and rollback no longer needs it.

To restore an earlier version, see [Rollback](/guides/rollback/).

## Upgrade the runtime

When you update the Atoms PHP packages, upgrade `atoms-worker/` to the same
release (match your installed `atoms/cli` version, or run the exact command
printed by [ATOMS-E108](/reference/errors/#atoms-e108)):

```bash
npm exec --yes --package=@atomsphp/runtime-cloudflare@0.11.0 -- \
  atoms-runtime-cloudflare upgrade atoms-worker
cd atoms-worker
npm ci
cd ..
```

| Files | What an upgrade does |
|---|---|
| `wrangler.jsonc` | Keeps your file as it is. The release notes list any change you need to make. |
| Runtime files listed in `atoms-runtime.json` | Replaces them with the release's copies and removes files the release no longer ships. Local edits are overwritten. |

## Deploy from GitHub Actions

The deploy Action installs the Worker's dependencies, builds and deploys:

```yaml
jobs:
  deploy-atoms:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: AtomsPHP/atoms/action@v0.11.0
        with:
          environment: production
          cloudflare-api-token: ${{ secrets.CLOUDFLARE_API_TOKEN }}
          cloudflare-account-id: ${{ vars.CLOUDFLARE_ACCOUNT_ID }}
          shared-secret: ${{ secrets.ATOMS_SHARED_SECRET }}
```

Use the tag or commit SHA that matches your runtime, and set `worker-directory`
if your Worker lives somewhere other than `atoms-worker/`. The [Action's
README](https://github.com/AtomsPHP/atoms/blob/v0.11.0/action/README.md)
documents every input and how to scope the API token.

The `shared-secret` input sets the Worker's shared secret after the deploy
when the Worker doesn't have one yet. Configure the same value in your
application.

Follow the [rotation procedure](/guides/secrets/#rotate-the-shared-secret)
to update the application and Worker in order. For the two Worker writes,
use separate Action runs with `rotate-shared-secret: true`. Pass only
`shared-secret-previous` with the old value first. Once it propagates,
pass only `shared-secret` with the new value. At the end of the overlap,
use `retire-shared-secret-previous: true` to remove the old value.
