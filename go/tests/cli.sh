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
export GOPROXY="file://$tmp/proxy"
(cd go && go test ./...)
(cd go/laravel && go test -mod=readonly -modfile="$tmp/adapter.mod" ./...)
export GOBIN="$tmp/bin"
go install "github.com/AtomsPHP/atoms/go/cmd/atoms-go@v$candidate"
install -m 755 rust/target/debug/atoms-packager "$GOBIN/"
export PATH="$GOBIN:$PATH"

mkdir "$tmp/app"
cd "$tmp/app"
go mod init example.test/counter
go get "github.com/AtomsPHP/atoms/go@v$candidate"
atoms-go init
atoms-go make Counter
atoms-go generate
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
atoms-go stage "$first"
atoms-go deploy --env production --dry-run --bundle "$first" --outdir "$tmp/output"
test -s "$tmp/output/index.js"
