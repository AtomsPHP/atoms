#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

manifest=../release/manifest.json
version=$(jq -er '.version' "$manifest")
metadata=$(cargo metadata --locked --no-deps --format-version 1)
# Check Cargo's resolved workspace against the release inventory before packaging or publishing.
jq -e --slurpfile release "$manifest" '
    [.packages[] | select(.publish == ["crates-io"])] as $public |
    $release[0].rust.crates as $names |
    ($names | length > 0) and (($public | map(.name) | sort) == ($names | sort)) and
    all($public[]; .version == $release[0].version) and
    all($public[].dependencies[] | select(.kind != "dev" and (.name as $n | $names | index($n)));
        .req == ("^" + $release[0].version))
' <<< "$metadata" >/dev/null || {
    echo "Cargo package names, versions or dependency requirements differ from $manifest." >&2
    exit 1
}
mapfile -t crates < <(jq -r '.rust.crates[]' "$manifest")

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
        pending=()
        for crate in "${crates[@]}"; do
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
