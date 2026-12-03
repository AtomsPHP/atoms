#!/usr/bin/env bash
# Test the Go module archives using the same Go downloader as an application.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
cd "$root"
version=$(node -p 'require("./release/manifest.json").version')
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export GOFLAGS=-modcacherw GOTOOLCHAIN=local GOWORK=off
# A proposed commit never reuses a published version's bytes or checksums.
candidate=0.0.0-ci
bash scripts/release/go-module.sh proxy "$candidate" "$tmp/proxy"
cp go/laravel/go.mod "$tmp/adapter.mod"
cp go/laravel/go.sum "$tmp/adapter.sum"
(cd go/laravel && go mod edit -modfile="$tmp/adapter.mod" -require="github.com/AtomsPHP/atoms/go@v$candidate")
export GOMODCACHE="$tmp/modules" GOSUMDB=off
# Only the unreleased Atoms sources use the local proxy. Download Laravel's
# pinned public dependencies before running the network-independent tests.
export GOPROXY="file://$tmp/proxy,https://proxy.golang.org"
(cd go/laravel && go mod download -modfile="$tmp/adapter.mod" all)
(cd go && go mod download all)
export GOPROXY="file://$tmp/proxy"
(cd go && go test ./...)
(cd go/laravel && go test -mod=readonly -modfile="$tmp/adapter.mod" ./...)
export GOBIN="$tmp/bin"
go install "github.com/AtomsPHP/atoms/go/cmd/atoms-go@v$candidate"
test "$("$GOBIN/atoms-go" version)" = "$version"
if [[ -n "${ATOMS_GO_ARCHIVE_BIN:-}" ]]; then
  install -m 755 "$ATOMS_GO_ARCHIVE_BIN/atoms-go" "$ATOMS_GO_ARCHIVE_BIN/atoms-packager" "$GOBIN/"
else
  install -m 755 rust/target/debug/atoms-packager "$GOBIN/"
fi
export PATH="$GOBIN:$PATH"

mkdir "$tmp/app"
cd "$tmp/app"
go mod init example.test/counter
go get "github.com/AtomsPHP/atoms/go@v$candidate"
atoms-go init
atoms-go make Counter
atoms-go generate
go mod tidy
go test ./...
first=$(atoms-go build)
second=$(atoms-go build)
test "$first" = "$second"
atoms-go validate "$first"

(cd "$root/cloudflare/worker" && npm run package:runtime)
npm install --no-audit --no-fund --ignore-scripts --prefix "$tmp/tools" \
  "$root/cloudflare/worker/dist/atomsphp-runtime-cloudflare-$version.tgz"
"$tmp/tools/node_modules/.bin/atoms-runtime-cloudflare" init atoms-worker
npm ci --no-audit --no-fund --prefix atoms-worker
node "$root/go/tests/worker-config.mjs" "$PWD/atoms-worker"
atoms-go stage "$first"
atoms-go deploy --env production --dry-run --bundle "$first" --outdir "$tmp/output"
test -s "$tmp/output/index.js"
node "$root/go/tests/rollback.mjs" "$first"

cp -R "$root/go/sdk/testdata/reactor" atoms/reactor
atoms-go build
atoms-go stage .atoms/build/ResumeProbe-*.atmr
mkdir -p atoms-worker/test
cp "$root/cloudflare/worker/test/http-worker.js" atoms-worker/test/
# The reactor uses its own in-memory signing key and callback recorder.
mv atoms-worker/.dev.vars "$tmp/counter.dev.vars"
node "$root/cloudflare/worker/test/go-reactor.mjs" "$PWD/atoms-worker"
mv "$tmp/counter.dev.vars" atoms-worker/.dev.vars

# Exercise the native Laravel route and the deployed guest from the same app
# module. Both requirements resolve to the local, versioned release archives.
cp -R "$root/go/laravel/testdata/counterapp" "$tmp/counterapp"
mv atoms-worker "$tmp/counterapp/atoms-worker"
cd "$tmp/counterapp"
go mod edit -require="github.com/AtomsPHP/atoms/go@v$candidate" -require="github.com/AtomsPHP/atoms/go/laravel@v$candidate"
go mod tidy
atoms-go generate
go build -o "$tmp/counter" .
artifact=$(atoms-go build)
export ATOMS_ENDPOINT=http://127.0.0.1:18447 APP_URL=http://127.0.0.1:18448
export APP_ENV=local APP_KEY="base64:$(openssl rand -base64 32)"
export CACHE_STORE=memory SESSION_DRIVER=memory QUEUE_CONNECTION=sync FEATURE_STORE=memory WORKFLOW_STORE=memory
# rollback.mjs started this same installed Worker and provisioned its dev key.
set -a
. ./atoms-worker/.dev.vars
set +a
atoms-go dev --bundle "$artifact" --port 18447 > "$tmp/worker.log" 2>&1 &
worker_pid=$!
"$tmp/counter" serve --host=127.0.0.1 --port=18448 > "$tmp/app.log" 2>&1 &
app_pid=$!
stop_counter() {
  kill "$app_pid" "$worker_pid" 2>/dev/null || true
  wait "$app_pid" "$worker_pid" 2>/dev/null || true
  rm -rf -- "$tmp"
}
trap stop_counter EXIT
for url in "$ATOMS_ENDPOINT/healthz" "$APP_URL/up"; do
  curl --silent --show-error --fail --retry 30 --retry-connrefused --retry-delay 1 --max-time 5 "$url" > /dev/null || {
    echo "Local service did not start at $url" >&2
    exit 1
  }
done
node "$root/go/tests/counter.mjs"
