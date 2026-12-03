#!/usr/bin/env bash
# Calculate the main Go module's distribution sums from the working tree.
# Nested modules are excluded by the Go module archive rules.
set -euo pipefail
operation=${1:?usage: go-module.sh check|sync|proxy VERSION [PROXY_DIRECTORY]}
version=${2:?release version required}
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[a-zA-Z0-9.-]+)?$ ]]
root=$(git rev-parse --show-toplevel)
cd "$root"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
repo="$tmp/repo"
git init -q "$repo"
# Reproduce the source tree git would publish, including new release inputs
# before their first commit. Never copy ignored build products.
git ls-files --cached --others --exclude-standard -z -- LICENSE go |
  tar -cf - --no-recursion --null -T - | tar -xf - -C "$repo"
# A pull request exercises both proposed modules at the candidate version.
# Rewrite only the disposable adapter archive so its dependency resolves to
# the matching core sources, even when previous module tags are public.
if [[ "$operation" == proxy && -f "$repo/go/laravel/go.mod" ]]; then
  (cd "$repo/go/laravel" && GOWORK=off go mod edit -require="github.com/AtomsPHP/atoms/go@v$version")
fi
git -C "$repo" add LICENSE go
git -C "$repo" -c user.name=Release -c user.email=release@localhost commit -qm source
git -C "$repo" tag "go/v$version"
if [[ -f "$repo/go/laravel/go.mod" ]]; then git -C "$repo" tag "go/laravel/v$version"; fi

# Go computes the canonical zip and h1 hashes, including the repository
# license. This private file transport is confined to this disposable cache.
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0="url.file://$repo.insteadOf"
export GIT_CONFIG_VALUE_0='https://github.com/AtomsPHP/atoms'
export GOFLAGS=-modcacherw
export GOMODCACHE="$tmp/mod" GOTOOLCHAIN=local GOWORK=off GOSUMDB=off GOPROXY=direct
module=github.com/AtomsPHP/atoms/go
download() {
  (cd "$tmp" && go mod download -json "$1@v$version")
}
case "$operation" in
  proxy)
    proxy=${3:?provide an empty local proxy directory}
    download "$module" > /dev/null
    if [[ -f "$repo/go/laravel/go.mod" ]]; then download "$module/laravel" > /dev/null; fi
    mkdir -p "$proxy"
    cp -r "$GOMODCACHE/cache/download/." "$proxy/"
    ;;
  check|sync)
    (cd go/laravel && go mod edit -json) > "$tmp/adapter.json"
    node -e 'const dep=require(process.argv[1]).Require.find(d => d.Path === "github.com/AtomsPHP/atoms/go"); if(dep?.Version !== "v"+process.argv[2]) throw Error("Laravel adapter dependency differs from the coordinated release")' "$tmp/adapter.json" "$version"
    download "$module" > "$tmp/download.json"
    node - "$operation" "$version" "$tmp/download.json" <<'JS'
const fs = require('node:fs');
const [operation, version, metadata] = process.argv.slice(2);
const {Path: module, Sum, GoModSum} = JSON.parse(fs.readFileSync(metadata));
if (!Sum || !GoModSum) throw new Error('Go module archive is missing its checksums');
const file = 'go/laravel/go.sum';
const current = fs.readFileSync(file,'utf8');
const lines = current.trim().split('\n').filter(line => line && !line.startsWith(module + ' '));
lines.push(`${module} v${version} ${Sum}`, `${module} v${version}/go.mod ${GoModSum}`);
const sorted = lines.sort((a,b) => {
  // go.sum sorts by module path before version.
  const [am,av] = a.split(' '), [bm,bv] = b.split(' ');
  return am < bm ? -1 : am > bm ? 1 : av < bv ? -1 : av > bv ? 1 : 0;
}).join('\n') + '\n';
if (operation === 'sync') fs.writeFileSync(file, sorted);
else if (!current.split('\n').includes(`${module} v${version} ${Sum}`) ||
         !current.split('\n').includes(`${module} v${version}/go.mod ${GoModSum}`)) {
  throw new Error('Adapter module checksums are stale; run bash scripts/release/go-module.sh sync ' + version);
}
JS
    ;;
  *) exit 2 ;;
esac
