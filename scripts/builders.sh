#!/usr/bin/env bash
# Packs Kelir's `@kelir/builders` at the commit `kelir-schema` is pinned to,
# into packages/studio-ui/vendor (Architecture S-7). Run it after changing the
# pin. It also writes the tarball's digest into the lockfile.
#
# `--check` writes nothing, and fails when the tarball there is not the one
# that commit packs: the studio's builders are the targeted Kelir's.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/lib/kelir.sh

out=packages/studio-ui/vendor/kelir-builders.tgz
rev=$(kelir_pinned)
source="$kelir_work/kelir"
git init -q "$source"
git -C "$source" fetch -q --depth 1 https://github.com/sujanto-gaws/kelir "$rev"
git -C "$source" checkout -q FETCH_HEAD
(cd "$source/kelir-frontend/packages/builders" && npm pack --silent --pack-destination "$kelir_work" >/dev/null)
packed=$(ls "$kelir_work"/kelir-builders-*.tgz)

# The lockfile names the tarball by its digest, and `npm ci` refuses another.
# npm's cache can hide a stale one, so it is written and checked here.
lock=packages/studio-ui/package-lock.json
digest() { echo "sha512-$(openssl dgst -sha512 -binary "$1" | base64 -w0)"; }
locked() { jq -r '.packages["node_modules/@kelir/builders"].integrity' "$lock"; }

if [ "${1:-}" = --check ]; then
  if ! cmp -s "$packed" "$out"; then
    echo "$out is not what Kelir ${rev:0:7} packs: run scripts/builders.sh" >&2
    exit 1
  fi
  if [ "$(locked)" != "$(digest "$out")" ]; then
    echo "$lock does not name $out by its digest: run scripts/builders.sh" >&2
    exit 1
  fi
  echo "$out is Kelir ${rev:0:7}'s, and the lockfile names it"
else
  mkdir -p "$(dirname "$out")"
  cp "$packed" "$out"
  sed -i "s|$(locked)|$(digest "$out")|" "$lock"
  echo "packed Kelir ${rev:0:7}'s builders into $out"
fi
