# Go Atoms with Laravel

This quickstart adds a typed SQLite counter to the official Laravel for Go starter. The route handler runs in Laravel. TinyGo compiles the counter into a Wasm guest. Each counter ID has a separate SQLite database in a Cloudflare Durable Object.

## Install

Install Go 1.27.0, TinyGo 0.45.0 and Node.js 22.12 or later. The native SQLite harness tests also require a C compiler. Put both Go binaries on your PATH and check that TinyGo reports Go 1.27.0. The compiler uses the SDK’s reactor target. [Go downloads](https://go.dev/dl/) · [TinyGo 0.45.0](https://github.com/tinygo-org/tinygo/releases/tag/v0.45.0)

Download the CLI archive for your OS and architecture and verify it against the release checksums. This Linux amd64 example uses the GitHub CLI. The archive contains both `atoms-go` and the shared `atoms-packager`. Keep them in the same directory.

```sh
version=0.13.0
archive="atoms-go-v$version-linux-amd64.tar.gz"
gh release download "v$version" --repo AtomsPHP/atoms --pattern "$archive" --pattern SHA256SUMS
sha256sum --check --ignore-missing SHA256SUMS
mkdir -p "$HOME/.local/bin"
tar -xzf "$archive" -C "$HOME/.local/bin" ./atoms-go ./atoms-packager
export PATH="$HOME/.local/bin:$PATH"
atoms-go version
go version
tinygo version
```

Before the first release, review builds provide the Linux amd64 archive, matching npm runtime tarball and checksums. Download the CI artifacts for the specific pull request commit and verify them in an empty directory.

```sh
gh run download RUN_ID --repo AtomsPHP/atoms --name atoms-go-linux-amd64 --dir ./atoms-review
(cd atoms-review && sha256sum --check SHA256SUMS)
tar -xzf atoms-review/atoms-go-*-linux-amd64.tar.gz -C "$HOME/.local/bin" ./atoms-go ./atoms-packager
```

Install both Go modules using the review commit in place of `v$version` below. For the Worker, set the `--package` argument to the absolute path of the downloaded `atomsphp-runtime-cloudflare-*.tgz`.

Release downloads begin with the coordinated Go release. For development builds, `ATOMS_PACKAGER_BIN` can point to the corresponding installed packager binary.

## Create a counter

Start from the Laravel for Go starter (`go.laravel.com` v0.1.0). Add the versioned native client, guest SDK and framework adapter. Install the matching Worker scaffold and its pinned Wrangler.

```sh
git clone --depth 1 https://github.com/laravel/go.git counter-app
cd counter-app
go get "github.com/AtomsPHP/atoms/go@v$version" "github.com/AtomsPHP/atoms/go/laravel@v$version"
atoms-go init
atoms-go make Counter
atoms-go generate
npm exec --yes --package="@atomsphp/runtime-cloudflare@$version" -- atoms-runtime-cloudflare init atoms-worker
npm ci --prefix atoms-worker
```

The generated `atoms/counter/contract/contract.go` declares `Increment(by int64) (int64, error)`. The guest implements it in `atoms/counter/guest.go`. Its initial migration creates the counter row. The generated native test runs that same migration using SQLite and checks that two calls return 2 and 4. `atoms-go generate` writes the handle in `atoms/counter/handle/handle.gen.go`. Commit the handle, descriptor, migrations, guest and Worker scaffold. See the [guest SDK](sdk/README.md) for transactions, host operations and lifecycle hooks. `atoms-go init` adds `/.atoms/` and `/.env.atoms.*` to the application’s `.gitignore`.

In `bootstrap/app.go`, import `laravelatoms "github.com/AtomsPHP/atoms/go/laravel"`. Add `laravelatoms.Package{}` to `laravel.Options.Packages`. Set the `Bare` member of `laravel.Routes` to `routes.Counters`. Create `routes/counters.go` in the starter’s `app` module.

```go
package routes

import (
    "net/http"
    "strconv"

    "app/atoms/counter/handle"
    laravelatoms "github.com/AtomsPHP/atoms/go/laravel"
    "go.laravel.com/config"
    "go.laravel.com/routing"
    "go.laravel.com/web"
)

func Counters(route *routing.Router, _ *config.Config) {
    route.Post("/counters/{id}/{by}", func(r *web.Request) *web.Response {
        by, err := strconv.ParseInt(r.PathValue("by"), 10, 64)
        if err != nil {
            return web.Abort(http.StatusBadRequest)
        }
        counter := handle.NewCounter(r, laravelatoms.From(r), r.PathValue("id"))
        value, err := counter.Increment(by)
        if err != nil {
            return web.Abort(http.StatusBadGateway)
        }
        return web.JSON(map[string]int64{"value": value})
    })
}
```

Start the local Worker from the app root. The CLI verifies the compiler versions, checks the descriptor against the contract, compiles the guest, validates the artifact and stages it into the Worker. It stores the local signing key in the Worker’s gitignored `.dev.vars`.

```sh
go mod tidy
go test ./atoms/...
atoms-go dev
```

In a second terminal in the app root, start Laravel. The starter’s memory drivers are sufficient for this route.

```sh
set -a
. ./atoms-worker/.dev.vars
set +a
export APP_ENV=local APP_URL=http://127.0.0.1:8000 ATOMS_ENDPOINT=http://127.0.0.1:8787
export APP_KEY="base64:$(openssl rand -base64 32)"
export CACHE_STORE=memory SESSION_DRIVER=memory QUEUE_CONNECTION=sync
export FEATURE_STORE=memory WORKFLOW_STORE=memory
go run . serve --host=127.0.0.1 --port=8000
```

```sh
curl --fail -X POST http://127.0.0.1:8000/counters/first/2
curl --fail -X POST http://127.0.0.1:8000/counters/first/2
curl -i -X POST http://127.0.0.1:8000/counters/first/invalid
```

A new counter returns 2 and then 4. The invalid increment returns HTTP 400. A different ID starts at zero. After changing the guest, restart `atoms-go dev` to rebuild. Local SQLite state persists in the Worker’s Wrangler directory.

## Validate and deploy

`atoms-go build` prints the content-addressed artifact paths. `atoms-go validate` builds and checks all guests, or accepts previously packaged artifacts. `atoms-go stage` validates and installs the supplied set together. Run each command from the application root.

```sh
artifact=$(atoms-go build)
atoms-go validate "$artifact"
atoms-go stage "$artifact"
atoms-go deploy --env production --bundle "$artifact" --dry-run --outdir .atoms/upload
```

For multiple guests, pass each artifact to `validate` or `stage` and repeat `--bundle` on `dev` or `deploy`. Omitting `--bundle` builds all guests declared under `paths.atoms`.

Set `environments.production.worker_name`, `account_id`, `custom_domains` and `callback_url` in `atoms.json`. The callback URL should point to the application’s signed HTTPS callback route, normally `/atoms/callback`. Set the same base64-encoded 32-byte signing key in the app and Worker. Never send `ATOMS_SHARED_SECRET` to the Worker in a request or use it as a bearer token. For authenticated requests, `atoms-go token` prints the derived bearer using the environment or the local Worker’s `.dev.vars`. Configure the app’s `ATOMS_ENDPOINT` to its Worker URL. Credentials for Wrangler can come from the shell, `.env.atoms.production`, or its own login session. `secrets put` reads the exact Worker binding value from stdin.

```sh
atoms-go deploy --env production
atoms-go secrets --env production put ATOMS_SHARED_SECRET < /path/to/shared-secret
atoms-go secrets --env production list
atoms-go status --env production
atoms-go rollback --env production VERSION_ID
```

To finish key rotation after the overlap period, run `atoms-go secrets --env production delete ATOMS_SHARED_SECRET_PREVIOUS` and remove the previous key from the application.

Rollback selects a previous Worker version. Existing SQLite migrations and data persist. Keep new migrations compatible with the earlier version’s queries throughout your rollback window.

## Release checks

`bash go/tests/cli.sh` exercises the module archives before publication. It installs the CLI by version from a fresh Go module proxy, compiles the generated contract, builds and compares two Wasm artifacts, stages the counter into an npm-installed runtime and runs Wrangler’s deploy dry-run. The same command exercises a schema upgrade and rollback with persistent data, signed callbacks, socket and alarm wakes, and a native Laravel counter route. The counter measures five warm batches and checks its stored value after observed eviction. It requires the release toolchains, the locked Worker dependencies, and `rust/target/debug/atoms-packager`. Set `ATOMS_CALLBACK_CORPUS=1` after a root `composer install` to include the PHP callback fixtures at the Go route. The release workflow attaches the platform archives and their SHA-256 checksums to the release.
