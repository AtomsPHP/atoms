#!/usr/bin/env bash
# Calculate distribution checksums with the same Go module archiver as consumers.
set -euo pipefail
operation=${1:?usage: go-module.sh check|sync|proxy VERSION [PROXY_DIRECTORY]}
version=${2:?release version required}
[[ "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[a-zA-Z0-9.-]+)?$ ]]
case "$operation" in check|sync|proxy) ;; *) exit 2 ;; esac
root=$(git rev-parse --show-toplevel)
cd "$root"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
repo="$tmp/repo"
git init -q "$repo"
# Include edits to tracked files when preparing a release. Stage new source
# files first so local-only files cannot change a published module checksum.
git ls-files --cached -z -- LICENSE go |
  while IFS= read -r -d '' file; do
    if [[ -f "$file" || -L "$file" ]]; then printf '%s\0' "$file"; fi
  done | tar -cf - --no-recursion --null -T - | tar -xf - -C "$repo"

module=github.com/AtomsPHP/atoms/go
export GOWORK=off GOTOOLCHAIN=local
adapter=go/laravel
fixture="$adapter/testdata/counterapp"
for dir in go "$adapter" "$fixture"; do
  (cd "$repo/$dir" && go mod edit -json) > "$tmp/module.json"
  node - "$tmp/module.json" "$dir" "$operation" "$version" "$module" <<'JS'
const [file, dir, operation, version, core] = process.argv.slice(2);
const mod = require(file);
if (mod.Replace?.length) throw Error(dir + '/go.mod contains a replace directive');
if (operation !== 'proxy' && dir !== 'go') {
  const required = dir === 'go/laravel' ? [core] : [core, core + '/laravel'];
  for (const path of required) {
    if (mod.Require.find(dep => dep.Path === path)?.Version !== 'v' + version)
      throw Error(dir + '/go.mod must require ' + path + '@v' + version);
  }
}
JS
done
if [[ "$operation" == proxy ]]; then
  (cd "$repo/$adapter" && go mod edit -require="$module@v$version")
fi

snapshot() {
  git -C "$repo" add LICENSE go
  git -C "$repo" -c user.name=Release -c user.email=release@localhost commit -qm source --allow-empty
}
snapshot
git -C "$repo" tag "go/v$version"

# Limit Git and Go to the disposable repository and download cache.
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0="url.file://$repo.insteadOf"
export GIT_CONFIG_VALUE_0='https://github.com/AtomsPHP/atoms'
export GOFLAGS=-modcacherw GOMODCACHE="$tmp/mod" GOSUMDB=off GOPROXY=direct
download() {
  (cd "$tmp" && go mod download -json "$1@v$version") > "$2"
}
download "$module" "$tmp/core.json"
if [[ "$operation" != proxy ]]; then
  node scripts/release/go-sums.mjs "$operation" "$adapter/go.sum" "$tmp/core.json"
  if [[ "$operation" == sync ]]; then
    cp "$adapter/go.sum" "$repo/$adapter/go.sum"
    snapshot
  fi
fi
git -C "$repo" tag "go/laravel/v$version"
download "$module/laravel" "$tmp/laravel.json"
if [[ "$operation" == proxy ]]; then
  proxy=${3:?provide a local proxy directory}
  mkdir -p "$proxy"
  cp -r "$GOMODCACHE/cache/download/." "$proxy/"
else
  node scripts/release/go-sums.mjs "$operation" "$fixture/go.sum" "$tmp/core.json" "$tmp/laravel.json"
fi
