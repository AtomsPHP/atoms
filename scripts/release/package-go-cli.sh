#!/usr/bin/env bash
# Build the two executables for the current release runner and package them
# together. Usage: package-go-cli.sh VERSION_OR_COMMIT OS-ARCH OUTPUT_DIR
set -euo pipefail
label=${1:?provide a version tag or commit}
platform=${2:?provide a target such as linux-amd64}
output=${3:?provide an output directory}
native="$(go env GOHOSTOS)-$(go env GOHOSTARCH)"
if [[ "$platform" != "$native" ]]; then
    echo "Expected a $platform runner, found $native" >&2
    exit 1
fi
mkdir -p "$output"
output=$(cd "$output" && pwd)
repo=$(git rev-parse --show-toplevel)
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

(cd "$repo/go" && CGO_ENABLED=0 go build -trimpath -o "$stage/atoms-go" ./cmd/atoms-go)
chmod 755 "$stage/atoms-go"
# Cargo and rustup read the workspace's pinned rust-toolchain.toml here.
cd "$repo/rust"
host=$(rustc -vV | awk '/^host:/ { print $2 }')
case "$platform" in
    linux-amd64|linux-arm64)
        target="${host%-gnu}-musl"
        rustup target add "$target"
        # Each architecture builds on its native runner with musl-tools.
        linker="CARGO_TARGET_$(echo "$target" | tr '[:lower:]-' '[:upper:]_')_LINKER"
        export "$linker=musl-gcc"
        tar_owner=(--numeric-owner --owner=0 --group=0)
        ;;
    darwin-amd64|darwin-arm64)
        target="$host"
        export COPYFILE_DISABLE=1
        tar_owner=(--uid 0 --gid 0 --uname root --gname root)
        ;;
    *) echo "Unsupported CLI archive platform: $platform" >&2; exit 1 ;;
esac
cargo build --release --locked --target "$target" --target-dir "$stage/target" --bin atoms-packager
install -m 755 "$stage/target/$target/release/atoms-packager" "$stage/atoms-packager"
if [[ "$platform" = linux-* ]]; then
    for binary in atoms-go atoms-packager; do
        readelf --program-headers --wide "$stage/$binary" > "$stage/headers"
        if grep -q 'INTERP' "$stage/headers"; then
            echo "$binary requires a dynamic loader" >&2
            exit 1
        fi
    done
fi
install -m 644 "$repo/LICENSE" "$stage/LICENSE"
# Use a stable file order, timestamp and archive ownership across repeated builds.
export TZ=UTC
stamp=$(git show -s --date=format-local:%Y%m%d%H%M.%S --format=%cd HEAD)
touch -t "$stamp" "$stage/atoms-go" "$stage/atoms-packager" "$stage/LICENSE"
tar --format=ustar "${tar_owner[@]}" -cf - -C "$stage" ./atoms-go ./atoms-packager ./LICENSE \
    | gzip -n > "$output/atoms-go-$label-$platform.tar.gz"
