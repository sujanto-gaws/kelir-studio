#!/usr/bin/env bash
# What the release workflow does that is not a build, so that it can be run
# and read here too (.github/workflows/release.yml). It publishes nothing.
#
#   scripts/release.sh check [<tag>]     the version in Cargo.toml; with a tag,
#                                        fails unless the tag is `v<version>`
#                                        and `kelir-schema` is pinned to a tag
#   scripts/release.sh archive <target>  packs target/<target>/release/kelir
#                                        into dist/
#   scripts/release.sh sums              writes dist/SHA256SUMS
#   scripts/release.sh notes <kelir>     the release's text, with the Kelirs it
#                                        was tested against (NFR-CMP-001)
set -euo pipefail
cd "$(dirname "$0")/.."

fail() { echo "release: $*" >&2; exit 1; }

version() {
  # The `;` before `}` is for the sed of macOS.
  sed -nE '/^\[workspace\.package\]/,/^\[/{s/^version = "(.*)"$/\1/p;}' Cargo.toml
}

# The Kelirs the round trip runs against: the list in scripts/round-trip.sh.
# The workflow's matrix must be the same list, or a release would name a Kelir
# it was not tested against.
tested() {
  local list
  list=$(sed -nE 's/^if \[ \$# -gt 0 \].* else targets=\((.*)\); fi$/\1/p' scripts/round-trip.sh)
  [ -n "$list" ] || fail "no list of Kelirs in scripts/round-trip.sh"
  grep -qxF "        kelir: [${list// /, }]" .github/workflows/round-trip.yml \
    || fail "round-trip.yml does not run against exactly: $list"
  echo "$list"
}

archive_name() {
  case "$1" in
    *windows*) echo "kelir-$(version)-$1.zip" ;;
    *) echo "kelir-$(version)-$1.tar.gz" ;;
  esac
}

case "${1:-}" in
  check)
    v=$(version)
    [[ "$v" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || fail "\`$v\` in Cargo.toml is not a version"
    if [ $# -gt 1 ]; then
      [ "$2" = "v$v" ] || fail "the tag is $2, and Cargo.toml says $v: the tag must be v$v"
      [ "$v" != 0.0.0 ] || fail "0.0.0 is not released"
      # ADR-0004 §5: a release names a Kelir release whose rules it validates
      # against, so none is cut while `kelir-schema` is pinned to a commit.
      grep -qE '^kelir-schema = .*tag = "v[0-9]' Cargo.toml \
        || fail "kelir-schema is not pinned to a Kelir tag, and no release is cut from a commit pin (ADR-0004 §5)"
    fi
    tested >/dev/null
    echo "$v"
    ;;

  archive)
    target=${2:?a target, such as x86_64-unknown-linux-gnu}
    exe=kelir
    case "$target" in *windows*) exe=kelir.exe ;; esac
    built="target/$target/release/$exe"
    [ -f "$built" ] || fail "$built is not built"
    name=$(archive_name "$target")
    folder="kelir-$(version)-$target"
    stage=$(mktemp -d)
    trap 'rm -rf "$stage"' EXIT
    mkdir -p dist "$stage/$folder"
    cp "$built" README.md "$stage/$folder/"
    rm -f "dist/$name"
    case "$name" in
      *.zip) (cd "$stage" && 7z a -tzip -bso0 -bsp0 "$OLDPWD/dist/$name" "$folder") ;;
      *) tar -C "$stage" -czf "dist/$name" "$folder" ;;
    esac
    echo "dist/$name"
    ;;

  sums)
    cd dist
    shopt -s nullglob
    files=(kelir-*.tar.gz kelir-*.zip)
    [ ${#files[@]} -gt 0 ] || fail "nothing in dist/"
    # In one order wherever it is run.
    readarray -t files < <(printf '%s\n' "${files[@]}" | LC_ALL=C sort)
    sha256sum "${files[@]}" > SHA256SUMS
    cat SHA256SUMS
    ;;

  notes)
    kelir=${2:?the built kelir}
    v=$(version)
    said=$("$kelir" --version)
    [ "$(head -n 1 <<<"$said")" = "kelir $v" ] || fail "$kelir is not version $v: $said"
    # A commit in a dry run; a tag in a release, which `check` insists on.
    pin=$(sed -nE 's/^kelir-schema = .*(rev|tag) = "([0-9A-Za-z.-]+)".*/\2/p' Cargo.toml)
    [ -n "$pin" ] || fail "no kelir-schema rev or tag in Cargo.toml"
    [ -f dist/SHA256SUMS ] || fail "no dist/SHA256SUMS"
    echo "## Tested against"
    echo
    echo "The round-trip suite ran against each of these before this release was published:"
    echo
    for k in $(tested); do
      if [ "$k" = pinned ]; then
        echo "- Kelir at \`$pin\`, which \`kelir-schema\` is pinned to"
      else
        echo "- Kelir \`$k\`"
      fi
    done
    echo
    echo "\`kelir --version\` says:"
    echo
    echo '```'
    echo "$said"
    echo '```'
    echo
    echo "## Files"
    echo
    echo "| File | System | SHA-256 |"
    echo "|---|---|---|"
    while read -r sum file; do
      case "$file" in
        *linux*) system="Linux, x86-64" ;;
        *windows*) system="Windows, x86-64" ;;
        *aarch64-apple*) system="macOS, Apple silicon" ;;
        *) system="" ;;
      esac
      echo "| \`$file\` | $system | \`$sum\` |"
    done < dist/SHA256SUMS
    echo
    echo "Each holds \`kelir\` with the studio's pages built in. To check a download, with \`SHA256SUMS\` beside it:"
    echo
    echo '```'
    echo "sha256sum --check --ignore-missing SHA256SUMS"
    echo '```'
    ;;

  *)
    sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//' >&2
    exit 1
    ;;
esac
