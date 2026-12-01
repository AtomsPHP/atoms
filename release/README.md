# Releasing Atoms

`manifest.json` is the machine-readable source of truth for the coordinated
PHP packages, Cloudflare runtime, deploy Action, and compatibility table.
Publication workflows reject a release tag unless its status is `ready`.

`php.tested` lists the host PHP versions CI tests. A Laravel release can set
`laravel.ci[].php_max` to cap its PHP range. The Worker suite runs on each
Node.js major in `runtime.node_tested`. After changing these fields, run
`php scripts/release/release.php generate` and `check`.

Use the release tool rather than editing version fields by hand:

```sh
php scripts/release/release.php check
php scripts/release/release.php set 0.4.1 ready
php scripts/release/release.php validate-splits
```

`check` verifies all package metadata, internal dependency constraints,
runtime-version stamps, compatibility pins, changelog entry, and mirror
artifacts. `set` updates the coordinated version and regenerates the known
stamps atomically; pass `ready` (or run `status ready` in a follow-up commit
on the same PR) so the one release pull request both bumps the version and
clears it to publish — a separate ready-only PR is unnecessary ceremony for
an ordinary release.

`set` still defaults to `candidate` when called without a status, for the one
case that genuinely needs two steps: a version that must land before a manual
preflight is finished (as the 0.1.0 mirrors bootstrap required — see
`CUTOVER.md`). There, open the version PR as `candidate` and flip it to
`ready` with `php scripts/release/release.php status ready` once the
preflight passes.

## Publishing Rust crates

The CI workflow publishes missing versions of `atoms-wire`, `atoms-client`,
`atoms-callbacks`, `atoms-laravel`, `atoms-guest`, `atoms-harness` and
`atoms-packager` on a push to `main` after the Rust acceptance and crate
packaging checks pass. The Rust workspace version and internal dependency
requirements are in `rust/Cargo.toml`.
PHP and npm packages use the tagged release workflow described above.

Before merging the first Rust release, create a short-lived crates.io API
token with the `publish-new` scope for the crate names listed above. In the
`AtomsPHP/atoms` GitHub repository, create the `rust-release` environment,
allow deployments from `main`, and add the token as the environment secret
`CRATES_IO_TOKEN`. The crates.io account behind that token will own the new
crates. Later versions can use a token scoped to `publish-update` for those
crates.

After merging, check the **Publish Rust crates** job in the `main` CI run.
If publishing stops partway through, fix the reported error and rerun the
failed job. The workflow checks crates.io again before publishing, so a retry
skips versions that already arrived. Crates.io may ask you to wait before
retrying a rate-limited first publish.

Run `bash rust/release-crates.sh check` after fetching the locked Cargo
dependencies to build the unpacked crate archives without uploading them.

## Publishing credentials

The release workflow holds no npm credential. `@atomsphp/runtime-cloudflare` is
published through npm [trusted publishing]: the `publish-npm` job exchanges its
GitHub OIDC token for a short-lived, single-publish registry credential, which
npm grants only against the trusted publisher configured on the package —
this repository, `.github/workflows/release.yml`, and the `release`
environment. Change any of those three and publishing stops until the package's
trusted-publisher entry on npmjs.com is updated to match. There is no
`NPM_TOKEN` secret to rotate, and provenance is attested automatically.

The eight Composer mirrors are a separate credential path, an installation
token scoped to those repositories — see `MIRRORS.md`.

[trusted publishing]: https://docs.npmjs.com/trusted-publishers

See `MIRRORS.md` for the one-time repository controls and `CUTOVER.md` for the
first-release order. Neither document is an executable invitation to publish:
all public changes remain protected release actions.
