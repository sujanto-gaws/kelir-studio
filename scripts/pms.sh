#!/usr/bin/env bash
# Copies the PMS 1.1.0 meta-schema out of Kelir's specification, at the commit
# `kelir-schema` is pinned to, into crates/studio-core/src. Kelir ships it as a
# block of that document and in no crate. Run it after changing the pin.
#
# `--check` writes nothing, and fails when the copy there is not that commit's:
# `kelir validate` judges a manifest by the targeted Kelir's schema.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/lib/kelir.sh

out=crates/studio-core/src/pms-meta-v1.1.0.json
rev=$(kelir_pinned)
source="$kelir_work/kelir"
git init -q "$source"
git -C "$source" fetch -q --depth 1 https://github.com/sujanto-gaws/kelir "$rev"
git -C "$source" checkout -q FETCH_HEAD

# The one `json` block under the document's meta-schema heading.
awk '
  /^# PMS v1\.1\.0 Meta-Schema/ { section = 1; next }
  section && /^```json/ { block = 1; next }
  block && /^```/ { exit }
  block { print }
' "$source/docs/schema/Plugin Manifest Schema.md" > "$kelir_work/pms.json"
jq -e '."$id" == "https://kelir.dev/schemas/pms-meta-v1.1.0.json"' "$kelir_work/pms.json" >/dev/null \
  || { echo "Kelir ${rev:0:7}'s specification holds no PMS 1.1.0 meta-schema" >&2; exit 1; }

if [ "${1:-}" = --check ]; then
  if ! cmp -s "$kelir_work/pms.json" "$out"; then
    echo "$out is not Kelir ${rev:0:7}'s: run scripts/pms.sh" >&2
    exit 1
  fi
  echo "$out is Kelir ${rev:0:7}'s"
else
  cp "$kelir_work/pms.json" "$out"
  echo "copied Kelir ${rev:0:7}'s PMS meta-schema into $out"
fi
