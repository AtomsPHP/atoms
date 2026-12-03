# Releasing Atoms

`manifest.json` is the machine-readable source of truth for the coordinated
PHP packages, Rust crates, Go modules and CLI, Cloudflare runtime, deploy Action, and compatibility table.
Publication workflows reject a release tag unless its status is `ready`.

`php.tested` lists the host PHP versions CI tests. A Laravel release can set
`laravel.ci[].php_max` to cap its PHP range. The Worker suite runs on each
Node.js major in `runtime.node_tested`. After changing these fields, run
`php scripts/release/release.php generate` and `check`.

Install the toolchain pinned in `rust/rust-toolchain.toml` and run `cargo fetch --locked`
in `rust/` before setting a release version. The release tool updates the Cargo workspace,
internal dependency requirements and lockfile alongside the PHP package manifests.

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

Starting with 0.12.1, each release tag publishes the crates listed in
`manifest.json` at the coordinated version. Main CI builds and tests the
unpacked crate archives. After the tag passes preflight, Cargo publishes the
missing versions in dependency order and waits for registry index propagation.
Internal crate dependencies use Cargo's default caret requirement with the
release version as their minimum. Consumers moving from the original 0.1.0
crates must update their Cargo requirements to the new minor series.

The `publish-rust-crates` job uses the `rust-release` GitHub environment.
Allow release tags in that environment. To enable trusted publishing, register
`AtomsPHP/atoms`, workflow `release.yml`, and environment `rust-release` on
crates.io for **each** crate. Once all seven are configured, remove the
environment's `CRATES_IO_TOKEN` secret. Without that secret the workflow uses
GitHub OIDC to obtain a short-lived crates.io token. While the secret is
configured, it needs permission to publish updates to the seven crates.

After a partial failure, address the reported error and rerun the failed job
on the same tag. It skips versions already published and stops on a yanked
version or an unreadable registry response. The GitHub release is created
after Cargo, npm, and the Composer mirrors succeed.

Run `bash rust/release-crates.sh check` after fetching the locked Cargo
dependencies to build the unpacked crate archives without uploading them.

## Publishing Go modules and the native CLI

Go publication starts with 0.13.0. Use the compiler named in `release/manifest.json` under `go.compiler`. The release tool stamps the CLI, workspace, module requirements and quickstart. Both `set` and `generate` update the internal Go dependencies and compute their canonical module checksums from tracked source. When changing `go.laravel`, update the adapter and counter fixture with Go so their third-party checksums match. Run `php scripts/release/release.php generate` after editing Go sources on the release PR.

Pull request CI and the tag preflight verify the versioned Go module checksums. The release workflow builds `atoms-go` and `atoms-packager` together on Linux and macOS for amd64 and arm64. It pushes `go/vVERSION` and `go/laravel/vVERSION` at the coordinated commit in one Git transaction, then attaches the archives and `SHA256SUMS` when creating the GitHub release. The release environment needs permission to create these two module tags.

See the [Go installation and Laravel quickstart](../go/README.md).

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
