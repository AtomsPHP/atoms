#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

crates=(atoms-wire atoms-client atoms-callbacks atoms-laravel atoms-guest atoms-harness atoms-packager)

case "${1:-}" in
    check)
        args=()
        for crate in "${crates[@]}"; do
            args+=(-p "$crate")
        done
        # Verify the unpacked crates, including the registry form of local dependencies.
        CARGO_PROFILE_DEV_DEBUG=0 cargo package --locked --offline --all-features "${args[@]}"
        ;;
    pending)
        metadata=$(cargo metadata --locked --no-deps --format-version 1)
        pending=()
        for crate in "${crates[@]}"; do
            version=$(jq -er --arg crate "$crate" \
                '.packages[] | select(.name == $crate and .publish == ["crates-io"]) | .version' <<< "$metadata")
            entry=$(mktemp)
            status=$(curl --silent --show-error --retry 3 --max-time 15 \
                --output "$entry" --write-out '%{http_code}' \
                "https://index.crates.io/${crate:0:2}/${crate:2:2}/$crate") || {
                rm -f -- "$entry"
                exit 1
            }
            case "$status" in
                200)
                    state=$(jq -ers --arg version "$version" '
                        if length == 0 or any(.[]; (.vers | type) != "string" or (.yanked | type) != "boolean") then
                            error("Invalid crates.io index entry")
                        else
                            map(select(.vers == $version)) | first |
                            if . == null then "missing" elif .yanked then "yanked" else "published" end
                        end
                    ' "$entry") || {
                        rm -f -- "$entry"
                        exit 1
                    }
                    ;;
                404) state=missing ;;
                *) state="HTTP $status" ;;
            esac
            rm -f -- "$entry"
            case "$state" in
                missing) pending+=("$crate") ;;
                published) printf '%s %s is already published.\n' "$crate" "$version" >&2 ;;
                *)
                    printf 'Cannot publish %s %s. Registry status is %s.\n' "$crate" "$version" "$state" >&2
                    exit 1
                    ;;
            esac
        done
        printf '%s\n' "${pending[*]}"
        ;;
    *)
        printf 'Usage: bash rust/release-crates.sh check|pending\n' >&2
        exit 2
        ;;
esac
