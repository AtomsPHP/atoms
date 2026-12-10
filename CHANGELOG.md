# Changelog

All notable changes to Atoms are documented here. The eight Composer packages,
the seven Rust crates, the Cloudflare runtime, and deploy Action use one coordinated version.

## [Unreleased]

- The Cloudflare Worker packages PHP 8.3, 8.4 and 8.5 from upstream PHP with
  an Atoms Rust bridge and JavaScript loader. Each interpreter tarball includes
  its matching sources and build record. New Worker scaffolds install the PHP
  minor selected in `atoms.json` (8.3 by default). Use `--php all` when a scaffold
  needs to deploy saved bundles for multiple minors.
- The PHP guest now uses OpenSSL 3.5.9. It omits `OPENSSL_SSLV23_PADDING`
  and rejects numeric RSA padding mode 2.
- The PHP guest no longer provides the Playground DNS polyfill. Calls to
  `checkdnsrr()`, `dns_get_record()`, `getmxrr()` or their aliases
  `dns_check_record()` and `dns_get_mx()` now raise an undefined-function
  error. This also applies to vendor code that runs inside an Atom.

## [0.12.1] - 2026-12-01

- The seven Rust crates now use the same version and release tag as the Atoms
  CLI, Cloudflare runtime and deploy Action. To upgrade from 0.1.0, change
  your Atoms dependencies in `Cargo.toml` to `"0.12.1"`. The Rust APIs and
  guest ABI 1 are unchanged.

## [0.12.0] - 2026-12-01

- Laravel for Rust 0.1.1 applications can use the `atoms-laravel` crate to
  call PHP or Rust Atoms, handle signed callbacks, dispatch jobs, and issue
  WebSocket tickets. The Rust crates are available on crates.io at 0.1.0.
- The Cloudflare Worker supports Rust guest ABI 1. Compile an Atom to
  `wasm32-unknown-unknown`, package it with `atoms-packager`, and pass its
  artifact to `atoms dev --rust-bundle` or `atoms deploy --rust-bundle`.
  Rust Atoms can run alone or alongside PHP Atoms in the same Worker.
- Contributors can build PHP 8.3.32 for workerd with a statically linked
  Rust bridge using the build scripts in `cloudflare/php-wasm-build/`.

## [0.11.0] - 2026-11-27

- An Atom can make outbound HTTPS requests with `$this->http()->request(...)`.
  Tests can script responses with `AtomHarness`. Custom implementations of
  `Atoms\Runtime\AtomContext` must add `http(): Atoms\Http\HttpClient`.
- Set `"php": "8.4"` or `"php": "8.5"` in `atoms.json` to select the Worker's
  PHP interpreter. PHP 8.3 remains the default. The CLI validates code,
  resolves dependencies against the selected interpreter and its extensions,
  and packages that interpreter for deployment.
- Use `AtomsClient::destroy()` or Laravel's `Atoms::destroy()` to delete an
  Atom's SQLite data, remove its timers, and close its WebSocket connections.
  A subsequent invocation of the same ID starts with fresh state.
- The Worker PDO driver accepts mixed named and positional bindings and
  supports `PDO::FETCH_NAMED` with `PDO::FETCH_GROUP` or `PDO::FETCH_UNIQUE`
  when selected columns have distinct names.
- Symfony registers the Atoms Messenger handler on the default bus, resolves
  callback Methods services, and autowires job `handle()` arguments.
- `php artisan atoms:check` validates Laravel's shared-secret and WebSocket
  ticket settings. CI now covers Laravel 11.
- The docs clarify shared-secret rotation and link to the live Laravel
  Mancala demo.

## [0.10.0] - 2026-11-22

- **Changed:** The Worker runtime now pins Wrangler `4.165.0` and requires
  Node.js `>=22.12.0`.
- **Added:** `atoms validate` and `atoms build` reject PHP syntax
  (`ATOMS-E003`) and unavailable functions (`ATOMS-E004`) that the Worker's
  PHP 8.3 runtime cannot execute, including bundled migrations and vendor
  dependencies.
- **Added:** `atoms/cli` and `atoms/laravel` support Symfony Console,
  Filesystem, and Process 8.
- **Added:** `php artisan atoms:deploy` exposes `--dry-run` and `--outdir`.
- **Fixed:** Atom vendor dependency resolution targets the Worker's PHP 8.3.32
  platform rather than the host PHP version.
- **Fixed:** `atoms deploy` resolves relative bundle/manifest paths, rejects a
  standalone `--manifest` without `--bundle` (`ATOMS-E114`), and validates
  callback URLs during preflight. The Worker enforces a default SQL binding
  limit of 100 parameters.
- **Fixed:** `Connection::sendJson()` and `JsonFrame::encode()` reject
  top-level list payloads across `atoms/core`, `atoms/testing`, and the Worker
  runtime, enforcing the JSON object contract.
- **Fixed:** `AtomHarness` matches Worker callback and transaction semantics.
- **Changed:** Documentation clarifies PHP-Wasm bundler warnings, unique
  `worker_name` per environment, required host PHP extensions, SQLite callback
  nonce storage caveats, and lifecycle transaction examples.

## [0.9.2] - 2026-11-17

- **Added:** `atoms deploy --dry-run` validates the selected environment and
  builds the Worker without deploying it.
- **Added:** `atoms phpstan:install` creates an Atoms PHPStan configuration;
  the Laravel installer runs it while preserving existing configuration.
- **Fixed:** New Atoms receive a neutral initial migration, ready for the
  application's schema.
- **Fixed:** Generated Wrangler configuration is isolated between concurrent
  CLI invocations.
- **Changed:** Documentation clarifies migrations, Laravel setup, and local
  recovery.

## [0.9.1] - 2026-10-31

- **Added:** Host PHP support through 8.6 with Laravel 13; Laravel 12 supports
  host PHP through 8.5. The Atom runtime remains on PHP 8.3.

## [0.9.0] - 2026-10-30

- **Changed:** Authenticated callbacks require a configured nonce store and
  fail with `ATOMS-E111` until one is available. Configure shared Redis or
  database storage for Laravel or Symfony, or pass a shared `NonceStore` to
  `CallbackKernelFactory::create()` in other applications. Database storage
  requires its migration and scheduled pruning. See the
  [callback guide](https://docs.atomsphp.dev/guides/callbacks/#store-callback-nonces)
  for setup and retention requirements.
- **Fixed:** Worker request body limits are enforced by UTF-8 byte count.
- **Fixed:** Broadcast-only Atoms enable WebSockets in the generated manifest.
- **Fixed:** The Laravel adapter accepts Guzzle PSR-7 3.x as well as 2.x.

## [0.8.0] - 2026-10-28

- **Changed:** Atom helpers must use `Support/` to match their PSR-4 namespace.
  Rename `<Atom>/support/` through an intermediate name to `<Atom>/Support/`
  and remove Composer mappings added for the old casing. The build no longer
  recognizes lowercase paths.

- **Fixed:** Worker Atom exceptions now map to `RemoteAtomException` with the original class and message.
- **Changed:** `make:atom --with-methods` adds a PHPStan type for callback methods.

## [0.7.0] - 2026-10-28

- **Added:** Laravel 13 support in `atoms/laravel` and Illuminate Database 13
  support in `atoms/database-illuminate`. Existing Laravel 11/12 adapter
  support and Illuminate Database 12 bridge support remain available.

- **Changed:** one precedence rule now resolves every deploy-target value, on
  every command: **flag, then caller environment, then `.env.atoms.<env>`,
  then `atoms.json`.** The file is the
  committed default, an environment variable overrides it, and a flag
  overrides both — the order the AWS CLI and npm document for their own
  configuration. The nearer source wins silently: nothing is compared between
  sources, and no combination of them is an error. For the callback URL that is
  `--callback-url` (now on `deploy` as well as `dev`, and on `php artisan
  atoms:deploy` too), then `ATOMS_CALLBACK_URL`, then `callback_url.<env>` in
  `atoms.json`. For the account id it is `CLOUDFLARE_ACCOUNT_ID`, then the
  environment's `account_id` — there is no `--account-id` flag. `atoms dev`
  uses the same order as `atoms deploy`.
- **Changed:** a `callback_url.<env>` entry may be a whole-value reference such
  as `"${ATOMS_CALLBACK_URL}"`. The entry is read at all only when neither
  `--callback-url` nor `ATOMS_CALLBACK_URL` supplied a value, so nothing in it
  can fail a command a nearer source already answered: anything else containing
  `${` is `ATOMS-E070` **when the file wins**, and is never inspected
  otherwise. A well-formed reference that resolves to nothing is `ATOMS-E070`
  on `deploy`, and simply no callback plus a warning on `dev`, where the
  variable may be one only CI holds. An empty or whitespace-only entry declares
  no callback. Builds and operational commands resolve no callback at all.
- **Changed:** an empty or whitespace-only value now means "unset" in every
  source alike — `--callback-url`, `ATOMS_CALLBACK_URL` and
  `CLOUDFLARE_ACCOUNT_ID` as well as the `atoms.json` entries, which alone
  trimmed before. A blank nearer source falls through to the next instead of
  winning with nothing, and no blank `--var` reaches Wrangler.
- **Added:** optional `.env.atoms.<env>` files for deployment configuration.
  Commands read only the selected target's file. Framework wrappers preserve
  the caller environment before Laravel or Symfony loads application dotenv
  values. Unreadable or malformed files fail with `ATOMS-E109`.
- **Changed:** commands generate a Wrangler configuration for the selected
  environment, taking the Worker name, custom domains, callback URL, and debug
  setting from the resolved Atoms configuration. Top-level Wrangler routes and
  environment blocks no longer select deployment targets. `ATOMS_SHARED_SECRET`
  must be configured as a secret, not a Wrangler var (`ATOMS-E110`).
- **Removed:** the unused `environment` client and adapter setting, and the
  unused `region` entry from deployment configuration.
- **Changed:** every configured environment must declare a non-empty
  `worker_name`; it no longer falls back to `project`.
- **Removed:** `environments.<env>.endpoint` as CLI configuration. Legacy keys
  are ignored and may be deleted. Deploy output passes through Wrangler's
  reported URLs, and status no longer echoes an unverified URL from the file.
  Set the application's `ATOMS_ENDPOINT` to its deployed Worker URL.

## [0.6.0] - 2026-09-05

- **Removed:** `Atoms\Client\CallOptions`, the `$options` parameter of
  `AtomsClient::get()` / `AtomsManager::get()`, and the `$retryTurnDeadline`
  and `$options` parameters of `AtomsClient::call()` / `AtomsManager::call()`.
  The client no longer auto-retries `turn_deadline_exceeded` under any
  setting: `TurnDeadlineExceeded` is now constructed with `retryable: false`.
  A turn that ran out of time keeps everything it committed before the
  overrun, so only the call site knows whether running the method again is
  safe — catch the exception and call again when it is. The class's other
  fields went with it: the `Idempotency-Key` request header (`idempotencyKey`),
  which the Worker never read and so promised de-duplication that did not
  exist, and the per-call `traceparent` override, which had no consumer. The
  client-wide `traceparent` header and `AtomsClient::setTraceparent()` are
  unchanged.
- **Changed:** the Worker directory is now a **committed** part of your
  repository, at `atoms-worker/` beside `atoms.json`, instead of a gitignored
  `.atoms/worker` regenerated per checkout. Edits to its `wrangler.jsonc` are
  durable. `atoms init` prints the `atoms-runtime-cloudflare init atoms-worker`
  command; run it once, `npm ci`, commit. The deploy Action no longer
  scaffolds a directory: it checks out, runs `npm ci` in the committed one,
  and deploys, failing with a clear message when none is committed. Its
  `worker-directory` input keeps its name; the default is now `atoms-worker`
  and the directory must exist.
- **Removed:** the per-environment `worker_dir` key in `atoms.json`. The
  loader tolerates it as an ordinary unknown key. `--worker-dir` remains the
  per-command override for a directory kept elsewhere; there is no top-level
  replacement key (rationale in `docs/cloudflare-toolchain.md` §The Worker
  directory).
- **Added:** version skew is refused. The scaffold carries an
  `atoms-runtime.json` stamp naming the release that wrote it and the files
  it owns; `atoms deploy` and `atoms dev` compare it with the CLI's release
  before building and refuse a mismatch (`ATOMS-E108`), printing the exact
  `atoms-runtime-cloudflare upgrade atoms-worker` command. Equality is exact.
- **Added:** `atoms-runtime-cloudflare upgrade <dir>`. Writes every file the
  release ships except a `wrangler.jsonc` that already exists, removes
  runtime-owned files the previous release shipped and this one does not,
  and writes the stamp last. The ownership split is recorded in the stamp
  and documented in the scaffold's `README.md` and `wrangler.jsonc` header,
  whose `RUNTIME-REQUIRED` markers name the keys the runtime depends on.
- **Changed:** the scaffold ships its own `.gitignore` (from
  `gitignore.scaffold`), covering `src/bundle.generated.js`, `node_modules/`,
  `.php-wasm/`, `.dev.vars` and `.wrangler/`, so a deploy never dirties the
  committed directory.
- **Kept:** `debug_endpoints` in `atoms.json`. The forwarding survives on a
  different justification: `wrangler.jsonc` is one file for every
  environment, so the setting that must differ between staging and
  production stays per-environment in `atoms.json`; the scaffold's
  `wrangler.jsonc` says to keep `ATOMS_DEBUG_ENDPOINTS` out of it.
- **Changed:** `ATOMS-E073` and `ATOMS-E076` fix lines name the committed
  directory.

## [0.5.0] - 2026-09-02

- **Changed:** terminology — the frozen `atoms/core` surface is described as an
  **API**, not an ABI, in docs and comments. An ABI is a binary-level contract;
  what `atoms/core` freezes is PHP source-level signatures. Where the old word
  carried the "cannot change" weight, the adjective **frozen** now does. The
  `abi` key in the bundle manifest is unchanged — deployed bundles carry it.
- **Changed:** terminology — the two worlds are now named **Atom-side** and
  **App-side** in docs, scaffolding, agent skills, and the E001/E012/E016
  catalog fix lines. In `atoms/phpstan-rules` the `World` enum is now `Side`
  (`AtomSide`/`Shared`/`AppSide`/`Other`) and `WorldClassifier` is
  `SideClassifier`.
- **Added:** support classes — a sanctioned home for Atom-side helpers that ship
  with an Atom without being Atoms themselves (an Eloquent model, a value
  object, a pure service). Any class under an Atom's `support/` directory
  (sibling to its `migrations/`, e.g. `app/Atoms/GameRoom/support/`) ships in
  the bundle and follows the same import rules as Atom code. Previously the
  only arrangement that built was declaring the helper inside the Atom's own
  file.
- **Fixed:** referencing an unclassifiable class (`ATOMS-E001`) from Atom code
  now fails the build with `ATOMS-E012`. It used to pass validation and fatal
  in the guest with class-not-found, because the file never ships.

## [0.4.0] - 2026-08-31

- **Added:** `atoms/database-illuminate`: the Laravel query builder and Eloquent
  models against an Atom's own SQLite database, as an optional bridge that
  ships inside the Atom bundle. Nested `transaction()` calls reuse the outer
  transaction (the runtime has no savepoints), schema work is refused
  (`ATOMS-E106`), and `getServerVersion()` answers from connection config.
- **Added:** `atoms build` now ships approved `atoms-composer.json` packages
  in the bundle. The vendor stage (`Atoms\Cli\Build\VendorStage`) resolves
  with `composer install --no-scripts --no-plugins` in an isolated directory,
  writes `atoms-composer.lock` back for reproducibility, caches the pruned
  tree under `.atoms/vendor-cache` (so `atoms dev` rebuilds stay offline),
  ships every vendor `.php` + LICENSE file plus a generated classmap
  autoloader, and records the additive manifest `vendor` key. Failures refuse
  loudly with `ATOMS-E079`. The php-scoper stage is retired: the tree ships
  unprefixed (prefixing vendor without rewriting the customer's call sites
  would break the app; the guest has no co-tenant), documented in
  `docs/cloudflare-toolchain.md` §3.
- **Added:** `atoms build --fast` refuses (`ATOMS-E107`) when
  `atoms-composer.json` declares packages — a vendor-less bundle would deploy
  cleanly and fatal in the guest at the first vendor class. The vendor stage
  also names any pruned data-looking files (`.json`, `.txt`, `.csv`, …) in
  the build output, since the bundle ships vendor `.php` and LICENSE files
  only.
- **Fixed (pre-release):** an explicit `rollBack()` inside a nested bridge
  `transaction()` silently committed every "rolled back" write; it now rolls
  back the whole transaction and the enclosing wrappers fail loudly.
- **Fixed (pre-release):** path repositories in `atoms-composer.json` shipped
  empty vendor trees (relative urls resolved against the wrong directory;
  symlinked installs were invisible to the tree walk). Urls are now rebased
  to the project root and installed as copies.
- **Fixed (pre-release):** `vendor/composer/InstalledVersions.php` and
  `installed.php` now ship — real classmaps reference them.
- **Fixed (pre-release):** the vendor cache now verifies an integrity digest
  and writes atomically; an altered or half-written cache re-resolves through
  composer instead of shipping. A failed `atoms-composer.lock` write-back
  refuses instead of claiming reproducibility.
- **Fixed (pre-release):** non-UTF-8 bundle entries are refused at build and
  at translation — decoding them would deploy code that differs from what the
  content hash names. `vendor.autoload` must be a plain `vendor/….php` path,
  checked by the translator and again by the guest.
- **Fixed (pre-release):** rebooting a cached bridge connection now repoints
  Eloquent's global resolver. The composer timeout reads
  `ATOMS_COMPOSER_TIMEOUT` (default 600s).
- **Added:** The Worker honours the manifest's `vendor.autoload` key: the
  vendor subtree is excluded from the line-scanning bundle autoloader and the
  declared classmap loader is required at activation (conformance check 45;
  `bundle_format` stays 0, absent key changes nothing).
- **Added:** `Atoms\Serialization\Serializer::denormalizeNamedArguments(string $class, array $wireArgs)`
  binds a dispatched job's `{"job": FQCN, "args": {...}}` argument map to a
  constructor by parameter name — wire value, else declared default, else null
  when the parameter is nullable, else `ATOMS-E024`. Additive; no existing
  signature changed. It is now the single implementation of that algebra:
  `atoms/client`'s callback kernel, `atoms/laravel`'s `AtomJobEnvelope`,
  `atoms/symfony`'s `AtomJobHandler`, `atoms/testing`'s `AtomHarness` and
  core's own Payload hydration all bind through it, where each previously
  carried its own copy of the loop.
- **Fixed:** A job delivered through Symfony Messenger with a missing
  constructor argument passed `null` for it regardless of whether the
  parameter was nullable, so a non-nullable parameter produced a raw PHP
  `TypeError` (and, for a nullable one, a half-built job) instead of an Atoms
  error. It now fails with `ATOMS-E024`, naming the argument.
- **Fixed:** `atoms/laravel`'s `AtomJobEnvelope` threw an uncatalogued
  `\RuntimeException` for a missing argument and instantiated whatever class
  the queue payload named without checking it is an `AtomJob`. Missing or
  ill-typed arguments are now `ATOMS-E024` and a non-`AtomJob` class is
  `ATOMS-E033`, matching the Symfony handler and the callback kernel. Both
  still extend `\RuntimeException`. `handle()` also takes an optional
  `Serializer`, container-injected in a queue worker.
- **Changed:** `AtomHarness::dispatched()` reports a job it cannot rebuild as
  `ATOMS-E024` rather than a generic `\InvalidArgumentException`, and fills
  null for an absent nullable constructor argument instead of reporting it
  missing — the same reconstruction the callback kernel performs, which is
  what the harness exists to imitate.
- **Added:** `MethodsResolver::registerManifest()` and `Manifest::typeMap()`
  (`atoms/client`) register every Atom a build manifest declares, so a host
  resolves wire types to Atom classes in one call instead of one line per
  Atom. The Laravel provider already did this, but by walking the manifest
  itself; the shape knowledge now lives in the package that owns the
  manifest, where the Symfony bundle and a plain-PHP host can reach it too.
  A Laravel app sees no behaviour change.
- **Fixed:** `AtomHarness` no longer reports itself booted before boot has
  succeeded. It marked itself booted on entry to `boot()`, so a failure while
  opening the temp database, loading migrations or running `onActivation()`
  left a harness that answered "booted" over a database that had never
  finished being set up — and the test that followed failed somewhere else,
  hiding the real error. A boot that throws now leaves the harness refusing
  further use, so the first exception is the one the test reports.
- **Changed:** a shut-down `AtomHarness` throws from anything needing a live
  Atom (`boot()`, `invoke()`, `db()`, `atom()`, `connect()`...) instead of
  serving it over the temp directory `shutdown()` deleted. The recorders —
  `dispatched()`, `broadcasts()` and their assertions — hold plain values and
  stay readable, so asserting after `shutdown()` still works. Calling a
  harness method from inside the boot sequence (an Atom's `onActivation()`)
  now throws for the same reason.
- **Changed:** `atoms/client` no longer auto-retries an error frame that carries
  both `remote_class` and `turn_deadline_exceeded` when the call site opted into
  `retryTurnDeadline`. Such a frame is your own Atom's exception, which
  `AtomsClient` surfaces as a `RemoteAtomException`; re-running the code that
  threw cannot help. Previously the retry decision re-read the raw envelope's
  `code`, saw the deadline code, and retried the call anyway. Retryability is
  now read off the mapped exception, which is the same object the caller
  receives, so the two can no longer disagree.
- **Changed:** `AtomsClient` decides whether to retry by asking the exception it
  mapped the failure to, rather than by re-matching the raw error envelope's
  `code`. The retry decision and the exception the caller receives can no longer
  disagree. One observable consequence: an error frame carrying both
  `remote_class` and `turn_deadline_exceeded` is no longer auto-retried under
  the `retryTurnDeadline` opt-in, because such a frame is your own Atom's
  exception — surfaced as a `RemoteAtomException` — and re-running code that
  threw cannot help. No deployed Worker emits that combination today: the
  Cloudflare runtime reports a throwing class as `class`, not `remote_class`,
  so nothing in live traffic changes. It is recorded because it is a change to
  the client's documented handling of the frame shape it reads.
- **Changed:** `atoms/phpstan-rules` gains an `Atoms\PHPStan\Zone` value
  object, and `AtomsLayeringConfig::zones()` / `zonesContaining()` now return
  `list<Zone>` instead of the raw `list<array{paths, forbid, allow}>` shape.
  A zone's `forbid`/`allow` prefixes are normalized once, when the config is
  constructed, rather than three divergent ways inside `LayeringRule`'s loops
  over zones × nodes × prefixes. The `parameters.atomsLayering` neon shape and
  every rule verdict are unchanged; this is a source-level API change for
  anything that consumed those two methods directly.

## [0.3.1] - 2026-08-17

- **Fixed:** the published `@atomsphp/runtime-cloudflare` tarball was missing
  `src/derive.js` and `src/tickets.js`, so every scaffolded worker failed its
  first esbuild pass and `atoms dev`/`atoms deploy` were broken for anyone
  consuming the 0.3.0 package. The packed module list is now derived by
  walking the import graph from the package entrypoints, so a module reachable
  from shipped code is packaged because it is reachable — adding a module can
  no longer silently ship a broken package.
- **Fixed:** `atoms shared-secret:set` and `atoms shared-secret:unset` failed
  to decode `wrangler secret list` whenever Wrangler printed a proxy or update
  notice on stdout alongside its JSON. `set` read an existing secret as absent
  and re-put it on every deploy, minting a Worker version each time and
  dropping the idempotence its docblock promises; `unset` read a closed
  rotation window as open and failed the pipeline step with `ATOMS-E074` for
  work already done. Both now decode through the same warning-tolerant reader
  `SecretsListCommand` already used.
- **Fixed:** `atoms build` discovery reported a valid Atom as `ATOMS-E001`
  "Unclassifiable file" when a later file in the same app declared the same
  fully-qualified class name, because the pass that reports unclassifiable
  files read a set the last-writer-wins index had already dropped that file
  from. The FQCN collision itself was never mentioned. Discovery now
  classifies every parsed class rather than only index survivors, and the
  collision is reported as a new error, `ATOMS-E002` — a bundle carrying both
  files would fatal in the guest at class-declaration time on whichever one
  loads second.
- **Fixed:** a Durable Object's PHP residency could inherit a dead instance's
  failure. `php.run()` is never awaited and a discarded instance's run promise
  can settle after a fresh instance has already booted into the same
  residency; the settle handlers wrote flags with no record of which instance
  they belonged to, so a late-ending run from a poisoned, discarded instance
  could throw its cause of death at a healthy new session. Residency state is
  now one record scoped to the instance it describes, and a stale settle is
  logged (`atoms.do.stale_run_settled`) instead of overwriting a live one.

## [0.3.0] - 2026-08-17

- **Added:** `atoms shared-secret:set --env X` stores `ATOMS_SHARED_SECRET`
  (or, with `--previous`, the rotation overlap value) on the Worker, read from
  stdin and validated as 32 bytes of base64 before it is sent. It is the only
  CLI path to this key — `atoms secrets:set` still refuses it (`ATOMS-E077`),
  since that command writes the guest-readable `ATOMS_CONFIG_` namespace.
  Idempotent unless `--force`, so a pipeline can run it every deploy without
  minting a Worker version each time.
- **Added:** `atoms shared-secret:unset --env X` removes
  `ATOMS_SHARED_SECRET_PREVIOUS`, closing a rotation window. It succeeds when
  the key is already gone, so a pipeline can run it twice. The overlap key is
  the only one it removes: `ATOMS_SHARED_SECRET` has no unset path, since a
  Worker without it answers `misconfigured` on every route but `GET /healthz`.
  Previously a rotation could be started from CI but only finished by hand.
- **Added:** the deploy Action takes `shared-secret`, `shared-secret-previous`,
  `rotate-shared-secret` and `retire-shared-secret-previous`, masking the
  secret values and piping them to the CLI on stdin. Previously the Action
  could deploy a Worker but not configure one, so a first CI deploy shipped
  something that answered `misconfigured` on every
  route but `GET /healthz` — a green health check over a broken Worker — until
  someone ran `wrangler secret put` by hand. See `docs/shared-secret.md`
  §Setting it.
- **Changed:** `atoms dev` takes the dev shared secret from the app's `.env`
  (or `.env.local` where `.env` is committed, as in Symfony) rather than
  `.dev.vars`: a secret is generated there when the key is absent, an existing
  one is adopted untouched, and the Worker's gitignored `.dev.vars` becomes a
  generated one-line projection rewritten whenever the two differ. No manual
  copy, and the value is never printed. `.dev.vars` exists only because
  `wrangler dev` reads that file and nothing else — treat it as a build
  artifact. A project with no dotenv file keeps the secret in `.dev.vars`
  alone.
- **Added:** `Atoms\Client\Tickets\TicketIssuer`, which mints WebSocket
  connection tickets locally — pure computation, no HTTP call — from the
  same HKDF-derived key the Worker verifies against. `AtomsConfig::$wsTicketTtlMs`
  (`ws_ticket_ttl_ms`, Laravel env `ATOMS_WS_TICKET_TTL_MS`, default 60000)
  sets the default ticket lifetime, overridable per call via `issue()`'s
  `$ttlMs` argument. Invalid claims or scope throw
  `Atoms\Client\Exception\InvalidTicketClaims` (`ATOMS-E068`). See
  `docs/ws-ticket-protocol.md`, the new normative wire-format document.
- **Changed:** WebSocket tickets are issued locally instead of minted by the
  Worker: there is no HTTP round trip, and `docs/ws-ticket-protocol.md`
  documents why asking the Worker to sign on the application's behalf was
  never necessary — the application already holds `ATOMS_SHARED_SECRET`. The
  ticket expiry rule is now exactly `verifierNow >= exp`, with no clock skew
  allowance; the skew setting is deleted, not just defaulted to zero.
- **Changed:** Ticket signature verification joins the rotation overlap
  alongside the bearer and callback checks, so `ATOMS_SHARED_SECRET_PREVIOUS`
  is now accepted at three verification sites rather than two. A ticket signed
  under the previous secret is accepted for the length of the overlap window.
  This reverses 0.2.0's no-overlap decision for tickets, whose stated reason —
  that a ticket is cheap to re-mint through the Worker — no longer holds now
  that minting is local. See `docs/shared-secret.md` §Rotation.
- **Removed:** `POST /tickets/{type}/{id}`, `Atoms\Client\Tickets\TicketClient`,
  and `Atoms\Client\Exception\TicketAcquisitionFailed` — deleted outright, no
  deprecation period. Also removed from the Worker:
  `ATOMS_WS_TICKET_TTL_MS`, `ATOMS_WS_TICKET_SKEW_MS`,
  `ATOMS_WS_TICKET_MAX_CLAIMS`, `ATOMS_WS_TICKET_MAX_CLAIM_BYTES` — all
  mint-side settings with no minting left on the Worker to configure, or the
  now-deleted skew allowance. `ATOMS_WS_TICKET_MAX_BYTES` is kept, since the
  Worker still bounds how large a ticket string it will look at.

- **Added:** `Atoms\Websocket\Connection::sendJson(array $payload): void` and
  `Atoms\Websocket\Message::json(): array`, so a structured reply to one
  connection is symmetric with `broadcast()`'s array-in call instead of the
  hand-rolled `$conn->send(json_encode(...))` and
  `json_decode($msg->payload(), true, ...)` every application was writing.
  Both go through the new `Atoms\Websocket\JsonFrame`, the single encoder
  `broadcast()` now uses too, so the normalization rules cannot drift between
  them: `Serializer::normalize()`, then `json_encode()` with
  `JSON_UNESCAPED_SLASHES`. A `sendJson()` frame is sent **bare** — there is no
  channel to name, so there is no `kind`/`channel` envelope, unlike a broadcast
  — and always arrives as a text frame. `json()` throws `\JsonException` for
  malformed input *and* for a top-level value that is not a JSON object, so an
  `onMessage()` handler needs one catch rather than a shape check; no
  `ATOMS-E###` is involved, because what to do about a bad inbound frame is the
  application's decision. Conformance check 43 pins the wire bytes. See
  `cloudflare/docs/mvp-spec.md` §The three client-facing frame formats.
  **Implementors of the two interfaces** — meaning a runtime or a test double,
  not application code — must add one method each.
- **Added:** `Atoms\Client\CallOptions`, per-call options passed to
  `AtomsClient::get()` / `AtomsManager::get()`, so the proxy covers every call
  site: `Atoms::get(GameRoom::class, $id, new CallOptions(retryTurnDeadline: true))->method(...)`.
  Previously `retryTurnDeadline` was reachable only through the positional
  `call()` form, which names the Atom twice and loses the return type. It also
  carries `idempotencyKey` and a per-call `traceparent`. Deliberately *not*
  fluent methods on `AtomProxy`: a declared method beats `__call()` silently, so
  `->retryingTurnDeadline()` would make a customer Atom method of that name
  permanently unreachable. `docs/conventions.md` §Per-call options records that
  the proxy declares nothing else, ever.
- **Added:** `AtomsClient::wsUrl()` / `AtomsManager::wsUrl()` (and
  `AtomsConfig::wsBaseUrl()`), deriving `ws`/`wss` and the `/ws/{type}/{id}`
  path from the one configured endpoint, with a `channels` list joined the way
  the Worker parses it. Applications were reconstructing this in JavaScript from
  a bare endpoint string. A ticket is passed in rather than minted, so
  issuance failures stay visible at the call site. Also
  `AtomsClient::wireType()`, the class-basename rule three call sites had each
  derived for themselves.
- **Added:** `Atoms::ticket(GameRoom::class, $id, $claims)` on the Laravel
  manager and facade — sugar over `TicketIssuer::issue()`, which takes the wire
  type, so a call site names the Atom class once instead of repeating its
  basename as a string. `AtomsFake` gained `stubTicket()`,
  `assertTicketIssued()` and `issuedTickets()`, so a test can assert the scope
  and claims of an issued ticket without standing up a PSR-18 fake.
- **Added:** `TicketIssuer` is now part of the normative adapter contract —
  a "Ticket minting" row in `docs/adapters.md`, wired into
  `examples/plain-php`'s `AtomsBootstrap`/`PlainPhpApp`, and asserted by two new
  conformance cases (S8: the issued ticket verifies under the host's own shared
  secret; S9: the host's config path yields a usable `wsUrl()`). Both are gated
  on the existing `'client'` capability, because an issuer is built from the
  same `AtomsConfig` the client is — a host supplying one and not the other has
  a wiring bug, not a missing capability.
- **Changed:** `AtomsClient::get()`, `AtomsManager::get()` and
  `AtomsFake::get()` declare `object` rather than a concrete proxy class, so
  they can carry `@template T` / `@return T`. This is what makes
  `Atoms::get(GameRoom::class, $id)->join($player)` statically analysable and a
  misspelled method name an error rather than a runtime 404 — the other reason
  applications were dropping to `Atoms::call()`. Reading a *property* through a
  proxy now throws `\LogicException` naming the problem: the annotation makes
  `->id` look legal, but an Atom's properties live on the platform and nothing
  was fetched, so a warning and `null` would have been the worst answer. A
  Laravel facade's `@method` block cannot carry a template, so inject
  `AtomsManager` or `AtomsClient` where you want full inference.

### UPGRADING from 0.2.0

1. Any code calling `Atoms\Client\Tickets\TicketClient::acquire()` must
   switch to `Atoms\Client\Tickets\TicketIssuer::issue()` — the class, and
   the `POST /tickets/{type}/{id}` route it called, are both deleted with no
   fallback. Issuance is now a local, synchronous call with no exceptions to
   catch for a network failure; only `InvalidTicketClaims` (ATOMS-E068) can
   be thrown, and only for a malformed scope or claims map. See
   `docs/ws-ticket-protocol.md`.
2. Remove `ATOMS_WS_TICKET_SKEW_MS`, `ATOMS_WS_TICKET_TTL_MS`,
   `ATOMS_WS_TICKET_MAX_CLAIMS` and `ATOMS_WS_TICKET_MAX_CLAIM_BYTES` from the
   Worker's configuration; the ticket lifetime is now `ws_ticket_ttl_ms` on
   the application side.
3. A rotation window now also covers WebSocket tickets, so outstanding
   tickets survive a flip while `ATOMS_SHARED_SECRET_PREVIOUS` is set on the
   Worker. Closing the window with `atoms shared-secret:unset` invalidates
   them, and a reconnecting browser is issued a fresh one automatically.

## [0.2.0] - 2026-08-16

- **Security:** One operator-facing secret, `ATOMS_SHARED_SECRET` (32 random
  bytes, base64, identical on the app and the Worker, never transmitted),
  replaces `ATOMS_APP_KEY`, `ATOMS_API_KEY`, `ATOMS_CALLBACK_SIGNING_KEY` and
  `ATOMS_PLATFORM_PUBLIC_KEY`. Every key on the app ↔ Worker boundary — the
  bearer, WebSocket ticket signing, callback signing — is HKDF-SHA256 derived
  from it with per-purpose domain separation (`atoms/bearer/v1`,
  `atoms/ws-ticket/v1`, `atoms/callback/v1`). The four old variables are
  deleted, not aliased: a deployment still setting only the old names fails
  loudly. `ATOMS-E105` covers a missing or malformed secret. See
  `docs/shared-secret.md`, the decision record.
- **Added:** `atoms token` prints the bearer derived from
  `ATOMS_SHARED_SECRET`, so an operator can curl the Worker without ever
  putting the secret itself in an `Authorization` header.
- **Added:** `ATOMS_BEARER_AUTH` — `required` (the default) or `disabled` for
  an authenticating proxy such as Cloudflare Access in front of the Worker —
  is the explicit bearer-auth posture. An absent or malformed
  `ATOMS_SHARED_SECRET` makes every route except `GET /healthz` answer
  `misconfigured` (HTTP 500, `retryable: false`): a misconfigured Worker is
  loudly broken, never silently open.
- **Changed:** Callback signing uses HMAC-SHA256 over the existing envelope
  (`"v1\n{ts}\n{nonce}\n" + body`, the same headers), the key HKDF-derived
  from `ATOMS_SHARED_SECRET`, verified with `hash_equals()` against a 32-byte
  tag. `atoms/client` declares no `ext-sodium` dependency.
- **Removed:** The unsigned `v1u.` WebSocket ticket form. `POST /tickets`
  always mints a signed `v1.` ticket, including under
  `ATOMS_BEARER_AUTH=disabled`, since a shared secret — and therefore a
  signing key — is always configured.
- **Fixed:** A ticket signature's base64url decoding discarded a trailing
  segment's unused "wasted" bits, so a tampered signature could sometimes
  decode to the identical bytes as the real one and still verify — a
  malleability gap in the ticket check above. `verifyTicket()`'s base64url
  decoder now rejects any non-canonical encoding (round-trip re-encoding must
  reproduce the exact input) for both the signature and payload segments.
- **Added:** Rotation overlap via `ATOMS_SHARED_SECRET_PREVIOUS`, accepted at
  exactly two verification sites (the Worker's bearer check, the monolith's
  callback verification), try-both, never a key selector; a sender always
  emits under the current secret only. Tickets get no overlap — rotating the
  secret invalidates every outstanding ticket at once. See
  `docs/shared-secret.md` §Rotation for the runbook.
- **Changed:** `atoms dev` provisions a fresh per-machine dev secret into the
  Worker project's gitignored `.dev.vars` (creating the file if needed, never
  overwriting a value already there) instead of running keyless. Local and
  production run the identical auth code path, including signed tickets.

### UPGRADING to 0.2.0

This release deletes four variables outright — `ATOMS_APP_KEY`,
`ATOMS_API_KEY`, `ATOMS_CALLBACK_SIGNING_KEY`, `ATOMS_PLATFORM_PUBLIC_KEY` —
with no compatibility shim. A deployment still setting only the old names
fails loudly: the Worker answers `misconfigured` on every route but
`GET /healthz`.

1. Generate one secret: `openssl rand -base64 32`.
2. Set it as `ATOMS_SHARED_SECRET`, identically, on both sides: on the
   Worker, `wrangler secret put ATOMS_SHARED_SECRET`; on the monolith,
   wherever its other secrets already live. It must never be sent over the
   wire — it is the root the bearer, ticket, and callback keys all derive
   from, not a bearer token itself.
3. Delete the four old variables — `ATOMS_APP_KEY`, `ATOMS_API_KEY`,
   `ATOMS_CALLBACK_SIGNING_KEY`, `ATOMS_PLATFORM_PUBLIC_KEY` — from both
   sides.
4. Set `ATOMS_BEARER_AUTH` if the deployment is not using the `required`
   default: `disabled` only when an authenticating proxy such as Cloudflare
   Access already sits in front of the Worker.
5. Every WebSocket ticket outstanding at cutover is invalidated — rotating
   the signing root always invalidates tickets, with no overlap. A
   reconnecting browser mints a fresh one automatically.
6. Update curl/troubleshooting examples: `-H "Authorization: Bearer
   $ATOMS_APP_KEY"` becomes `-H "Authorization: Bearer $(atoms token)"`.

Rolling this out with zero downtime for bearer auth and callbacks: set
`ATOMS_SHARED_SECRET_PREVIOUS` to the old secret alongside the new
`ATOMS_SHARED_SECRET` on both sides during the overlap window, then remove
`ATOMS_SHARED_SECRET_PREVIOUS` from both once every instance holds the new
secret. See `docs/shared-secret.md` §Rotation for the full runbook.

- **Changed:** the scaffolded Worker project (`@atomsphp/runtime-cloudflare`)
  now ships with the Worker's `/debug` routes **off**, matching the Worker's
  own default. The template's `wrangler.jsonc` is built from a new
  `wrangler.scaffold.jsonc` (worker name `atoms-worker`) instead of the
  conformance harness's config, which had leaked its `ATOMS_DEBUG_ENDPOINTS=1`
  var and `atoms-mvp-conformance` name into customer deployments. The
  conformance suite still runs with the flag on via the harness's own
  `wrangler.jsonc`, which no longer ships.
- **Added:** a supported, re-scaffold-proof way to enable debug endpoints:
  `"debug_endpoints": true` on an environment in `atoms.json`. Both
  `atoms dev` and `atoms deploy` forward it to Wrangler as
  `--var ATOMS_DEBUG_ENDPOINTS:1`, and both print a line when it is in
  force. Editing the Worker directory's `wrangler.jsonc` was never durable —
  `.atoms/worker` is gitignored and the deploy Action regenerates it on a
  fresh checkout. The value must be a JSON boolean; a string such as
  `"false"` is refused (ATOMS-E070) rather than coerced. `/debug` stays
  behind the Worker's auth check; the flag is a second gate, except under
  `ATOMS_BEARER_AUTH=disabled` (an authenticating proxy in front of the
  Worker), where it is the only one — see `docs/cloudflare-toolchain.md`
  §Debug endpoints.

## [0.1.1] - 2026-08-15

- **Fixed:** `dispatch()` took an `AtomJob` instance, which could never work —
  a job's source lives in World B and is never packed into a deployed bundle,
  so every dispatch died at the call site with `Class "..." not found` (or
  vanished silently inside a `catch (\Throwable)`). `dispatch()` now takes the
  job's class name (`$this->dispatch(RecordGameResult::class, [...])`),
  resolved by the compiler from the caller's own `use` statement — no job code
  reaches the platform. This is a signature change, not an addition: the old
  `dispatch(AtomJob $job)` shape could never have worked from a deployed Atom,
  so there is no working caller to keep compatible.
- **Added:** WebSocket connection tickets, so a browser-facing deployment can
  run with `ATOMS_APP_KEY` set at all. `POST /tickets/:type/:id` mints a
  short-TTL, HMAC-SHA256-signed, atom-scoped ticket (reusable within its TTL,
  not single-use) presented as `?ticket=` on the `/ws` upgrade, since a
  browser `WebSocket` cannot send an `Authorization` header. Previously,
  enabling auth meant running with it off entirely, leaving `POST /invoke`
  open to the world. New wire codes `ticket_invalid` / `ticket_expired` and
  client-side catalog code `ATOMS-E067`. See `cloudflare/docs/mvp-spec.md`
  §Routing and auth.

## [0.1.0] - 2026-08-14

Initial open-source release of the Atoms programming model, Laravel and
Symfony adapters, testing and PHPStan tooling, deterministic CLI build and
deploy workflow, and the Cloudflare Durable Object PHP runtime.

[Unreleased]: https://github.com/AtomsPHP/atoms/compare/v0.10.0...main

[0.1.0]: https://github.com/AtomsPHP/atoms/releases/tag/v0.1.0

[0.1.1]: https://github.com/AtomsPHP/atoms/releases/tag/v0.1.1

[0.2.0]: https://github.com/AtomsPHP/atoms/releases/tag/v0.2.0

[0.3.0]: https://github.com/AtomsPHP/atoms/releases/tag/v0.3.0

[0.3.1]: https://github.com/AtomsPHP/atoms/releases/tag/v0.3.1

[0.4.0]: https://github.com/AtomsPHP/atoms/releases/tag/v0.4.0

[0.5.0]: https://github.com/AtomsPHP/atoms/releases/tag/v0.5.0

[0.6.0]: https://github.com/AtomsPHP/atoms/releases/tag/v0.6.0

[0.7.0]: https://github.com/AtomsPHP/atoms/releases/tag/v0.7.0

[0.8.0]: https://github.com/AtomsPHP/atoms/releases/tag/v0.8.0

[0.9.0]: https://github.com/AtomsPHP/atoms/releases/tag/v0.9.0

[0.9.1]: https://github.com/AtomsPHP/atoms/releases/tag/v0.9.1

[0.9.2]: https://github.com/AtomsPHP/atoms/releases/tag/v0.9.2

[0.10.0]: https://github.com/AtomsPHP/atoms/releases/tag/v0.10.0

[0.11.0]: https://github.com/AtomsPHP/atoms/releases/tag/v0.11.0

[0.12.0]: https://github.com/AtomsPHP/atoms/releases/tag/v0.12.0

[0.12.1]: https://github.com/AtomsPHP/atoms/releases/tag/v0.12.1
