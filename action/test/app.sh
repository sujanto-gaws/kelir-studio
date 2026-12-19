#!/usr/bin/env bash
# An app in a git repository of its own, for the action's tests: what the stub
# Kelir at <dev url> holds, pulled and committed, and then one change to its
# form, committed too. Further environments are given as <name>=<url>.
#
#   app.sh <folder> <dev url> [<name>=<url>...]
set -euo pipefail
app=${1:?a folder}
dev=${2:?the URL of the stub}
shift 2
kelir="$(cd "$(dirname "$0")/../.." && pwd)/target/debug/kelir"

mkdir -p "$app"
cd "$app"
"$kelir" init --id purchase-requisition --publisher "GAWS IT" >/dev/null
envs=$(jq -n --arg dev "$dev" '{ version: 1, environments: { dev: { baseUrl: $dev, tenant: "ACME" } } }')
for other in "$@"; do
  envs=$(jq --arg name "${other%%=*}" --arg url "${other#*=}" \
    '.environments[$name] = { baseUrl: $url, tenant: "ACME" }' <<<"$envs")
done
echo "$envs" > kelir.envs.json
"$kelir" fmt >/dev/null
# `stub-test-token` is the stub's own, and no secret.
KELIR_TOKEN=stub-test-token "$kelir" pull --env dev --from-document-type PR >/dev/null

git init -q -b main
commit() { git -c user.name=test -c user.email=test@example.com -c commit.gpgsign=false commit -q "$@"; }
git add -A
commit -m "the app as the tenant has it"
sed 's/"label": "Items"/"label": "Goods"/' forms/purchase_requisition.json > form.tmp
mv form.tmp forms/purchase_requisition.json
commit -am "label Goods"
