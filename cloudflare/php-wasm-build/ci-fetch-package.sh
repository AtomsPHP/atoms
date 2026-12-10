#!/usr/bin/env bash
# Obtain the exact release archive when a PR hasn't changed its inputs.
set -euo pipefail
series=$1
out=$(realpath -m "$2")
cd "$(dirname "$0")"
pin="targets/$series/candidate.json"
name=$(jq -er '.package' "$pin")
version=$(jq -er '.version' "$pin")
archive="${name#@}"
archive="${archive/\//-}-$version.tgz"
url=$(jq -er --arg key "node_modules/$name" --arg version "$version" \
    '.packages[$key] | select(.version == $version) | .resolved' ../worker/package-lock.json)

mkdir -p "$out"
download=$(mktemp -d)
trap 'rm -rf "$download"' EXIT
status=$(curl --silent --show-error --location --retry 3 --output "$download/$archive" \
    --write-out '%{http_code}' "$url")
case "$status" in
    200) echo "Using npm archive for $name@$version" ;;
    404)
        run=$(cat qualification-run.txt)
        [[ "$run" =~ ^[1-9][0-9]*$ ]]
        if ! gh api "repos/$GITHUB_REPOSITORY/actions/runs/$run" |
            jq -e --arg repo "$GITHUB_REPOSITORY" '
                .event == "workflow_dispatch" and .conclusion == "success" and
                .head_repository.full_name == $repo and
                (.path == ".github/workflows/php-wasm-build.yml" or .path == ".github/workflows/ci.yml")
            ' >/dev/null; then
            echo "::error::Cannot verify qualification run $run in $GITHUB_REPOSITORY. Check qualification-run.txt (see release/README.md)."
            exit 1
        fi
        echo "Using $name@$version from qualification run $run"
        if ! gh run download "$run" --repo "$GITHUB_REPOSITORY" --name "interpreter-$series" --dir "$download/qualified"; then
            echo "::error::Cannot retrieve $name@$version from qualification run $run. If its artifacts expired, run PHP Wasm qualification and update qualification-run.txt (see release/README.md)."
            exit 1
        fi
        cmp "$pin" "$download/qualified/interpreter.json"
        mv "$download/qualified/$archive" "$download/$archive"
        ;;
    *) echo "::error::Registry returned HTTP $status for $name@$version"; exit 1 ;;
esac
mv "$download/$archive" "$out/$archive"
cp "$pin" "$out/interpreter.json"
