#!/usr/bin/env bash
# Installs one released `kelir`, and only if its checksum is the expected one
# (FR-CI-001). What it installs is put on the PATH of the steps that follow.
set -euo pipefail

fail() { echo "::error title=kelir::$*"; exit 1; }

version=${INPUT_CLI_VERSION:-}
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] \
  || fail "cli-version must be one released version, such as 0.1.0; it is \`$version\`"

case "${RUNNER_OS:-}/${RUNNER_ARCH:-}" in
  Linux/X64) target=x86_64-unknown-linux-gnu; kind=tar.gz; exe=kelir ;;
  Windows/X64) target=x86_64-pc-windows-msvc; kind=zip; exe=kelir.exe ;;
  macOS/ARM64) target=aarch64-apple-darwin; kind=tar.gz; exe=kelir ;;
  *) fail "there is no kelir for this runner (${RUNNER_OS:-?} ${RUNNER_ARCH:-?})" ;;
esac

base=${INPUT_RELEASES_URL%/}
case "$base" in
  https://*) proto='=https' ;;
  # A folder on the runner, for the action's own tests.
  file:///*) proto='=file' ;;
  *) fail "releases-url must begin https://" ;;
esac

want=${INPUT_CLI_SHA256:-}
want=$(tr 'A-F' 'a-f' <<<"$want")
[ -z "$want" ] || [[ "$want" =~ ^[0-9a-f]{64}$ ]] || fail "cli-sha256 is not a SHA-256"

folder="kelir-$version-$target"
archive="$folder.$kind"
dir=$(mktemp -d "${RUNNER_TEMP:-/tmp}/kelir-install.XXXXXX")
fetch() {
  curl --fail --silent --show-error --location --retry 3 \
    --proto "$proto" --proto-redir "$proto" --max-filesize 268435456 \
    --output "$dir/$1" "$base/v$version/$1" \
    || fail "cannot download $1 of kelir $version"
}

fetch "$archive"
if [ -z "$want" ]; then
  fetch SHA256SUMS
  # The line for this archive, by its exact name.
  want=$(awk -v name="$archive" '$2 == name || $2 == "*" name { print $1 }' "$dir/SHA256SUMS")
  [[ "$want" =~ ^[0-9a-f]{64}$ ]] || fail "SHA256SUMS of kelir $version has no line for $archive"
fi
# From standard input: given a Windows path, sha256sum puts a `\` before the digest.
if command -v sha256sum >/dev/null; then
  have=$(sha256sum < "$dir/$archive" | cut -d' ' -f1)
else
  have=$(shasum -a 256 < "$dir/$archive" | cut -d' ' -f1)
fi
if [ "$have" != "$want" ]; then
  rm -rf "$dir"
  fail "$archive is not the file that was released: its SHA-256 is $have, and $want was expected"
fi

case "$kind" in
  zip)
    # The bash of a Windows runner has no unzip; Windows has a tar that reads zip.
    if command -v unzip >/dev/null; then
      unzip -q "$dir/$archive" -d "$dir"
    elif [ -x "${SYSTEMROOT:-C:/Windows}/System32/tar.exe" ]; then
      (cd "$dir" && "${SYSTEMROOT:-C:/Windows}/System32/tar.exe" -xf "$archive")
    elif command -v 7z >/dev/null; then
      (cd "$dir" && 7z x -bso0 -bsp0 "$archive")
    else
      fail "nothing here can unpack $archive"
    fi
    ;;
  *) tar -xzf "$dir/$archive" -C "$dir" ;;
esac
kelir="$dir/$folder/$exe"
[ -f "$kelir" ] || fail "$archive holds no $folder/$exe"
said=$("$kelir" --version | head -n 1 | tr -d '\r')
[ "$said" = "kelir $version" ] || fail "$archive is \`$said\`, not kelir $version"

echo "kelir=$kelir" >> "$GITHUB_OUTPUT"
# The runner reads this file, and on Windows it knows only Windows paths.
if command -v cygpath >/dev/null; then
  cygpath -w "$dir/$folder" >> "$GITHUB_PATH"
else
  echo "$dir/$folder" >> "$GITHUB_PATH"
fi
echo "installed kelir $version ($target, sha256 $have)"
