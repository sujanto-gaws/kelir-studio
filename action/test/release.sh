#!/usr/bin/env bash
# A release for the action's tests: the `kelir` just built (target/debug), packed
# and named as the release workflow does it for the system this runs on, with
# its SHA256SUMS, under <folder>/v<version>/. It prints the version.
set -euo pipefail
out=${1:?a folder to make the release in}
cd "$(dirname "$0")/../.."

version=$(sed -n '/^\[workspace\.package\]/,/^\[/{s/^version = "\(.*\)"$/\1/p;}' Cargo.toml)
case "$(uname -s)" in
  Linux) target=x86_64-unknown-linux-gnu; kind=tar.gz; exe=kelir ;;
  Darwin) target=aarch64-apple-darwin; kind=tar.gz; exe=kelir ;;
  *) target=x86_64-pc-windows-msvc; kind=zip; exe=kelir.exe ;;
esac
folder="kelir-$version-$target"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$out/v$version" "$stage/$folder"
out=$(cd "$out/v$version" && pwd)
cp "target/debug/$exe" "$stage/$folder/"
cd "$stage"
case "$kind" in
  zip) 7z a -tzip -bso0 -bsp0 "$folder.zip" "$folder" ;;
  *) tar -czf "$folder.tar.gz" "$folder" ;;
esac
if command -v sha256sum >/dev/null; then
  sha256sum "$folder.$kind" > SHA256SUMS
else
  shasum -a 256 "$folder.$kind" > SHA256SUMS
fi
cp "$folder.$kind" SHA256SUMS "$out/"
echo "$version"
