#!/bin/sh
# Builds the plugin and packages it: dist/<id>-<version>.ferroplug (a zip of
# plugin.toml + plugin.wasm) and its .sha256.
set -eu
cd "$(dirname "$0")"

id=$(sed -n 's/^id = "\(.*\)"/\1/p' plugin.toml | head -n1)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' plugin.toml | head -n1)
crate_version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
[ "$version" = "$crate_version" ] || {
    echo "plugin.toml ($version) and Cargo.toml ($crate_version) versions differ" >&2
    exit 1
}

cargo build --release --target wasm32-unknown-unknown
target="${CARGO_TARGET_DIR:-target}"
wasm="$target/wasm32-unknown-unknown/release/pronoundb.wasm"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cp plugin.toml "$stage/plugin.toml"
cp "$wasm" "$stage/plugin.wasm"
cp README.md LICENSE "$stage/"

mkdir -p dist
out="$PWD/dist/$id-$version.ferroplug"
rm -f "$out"
# Fixed timestamps and order: the same inputs give the same archive.
(cd "$stage" && touch -d '2000-01-01 00:00:00' plugin.toml plugin.wasm README.md LICENSE \
    && zip -X -q -9 "$out" plugin.toml plugin.wasm README.md LICENSE)
(cd dist && sha256sum "$id-$version.ferroplug" > "$id-$version.ferroplug.sha256")
ls -l "dist/$id-$version.ferroplug" "dist/$id-$version.ferroplug.sha256"
cat "dist/$id-$version.ferroplug.sha256"
