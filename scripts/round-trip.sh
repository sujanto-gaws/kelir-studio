#!/usr/bin/env bash
# Plan §6 criteria 1, 3 and 4 against real Kelirs, for each app in testdata/apps/:
#
#   1. published to an empty tenant and pulled, the app has the same content; that
#      pulled tree, published to a second empty tenant and pulled, is the same
#      byte for byte;
#   3. a second apply and publish change no row of Kelir's database;
#   4. an apply killed partway leaves nothing live, and the next plan names the
#      drafts it left.
#
# It needs docker, git, curl, jq and cargo.
#
#   scripts/round-trip.sh                  every Kelir the CLI supports
#   scripts/round-trip.sh <commit or tag>  one; `pinned` is the one kelir-schema names
#
# The Kelirs it starts are throwaways (scripts/lib/kelir.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/lib/kelir.sh

if [ $# -gt 0 ]; then targets=("$@"); else targets=(v1.0.0 v1.1.0); fi

cargo build -q --locked -p kelir-cli
kelir="$PWD/target/debug/kelir"

fail() { echo "FAILED: $*" >&2; exit 1; }

# Runs the CLI in the app's directory, showing the command and its output. The
# output is also in $out, and the exit code must be $1.
cli() {
  local want=$1 code=0; shift
  echo; echo "\$ kelir $*"
  out=$("$kelir" --root "$app" "$@" 2>&1) || code=$?
  echo "$out"
  [ "$code" -eq "$want" ] || fail "exit $code, expected $want"
}

# Every row of every table. Kelir must not differ by one after a run that says
# it wrote nothing. (`restrict` lines are random in each dump.)
database() {
  docker exec "$kelir_name-db" pg_dump -U postgres -d kelir | grep -v '^\\\(un\)\?restrict '
}

# What users could see of the five kinds.
live() {
  kelir_sql "SELECT 'form', count(*) FROM rad_forms WHERE status <> 'DRAFT'
    UNION ALL SELECT 'workflow', count(*) FROM workflow_definitions WHERE status <> 'DRAFT'
    UNION ALL SELECT 'document type', count(*) FROM document_types
    UNION ALL SELECT 'list', count(*) FROM rad_lists
    UNION ALL SELECT 'menu', count(*) FROM rad_menus"
}

# Kills `apply` in the middle of its third write, which the database holds up.
killed_apply() {
  local before pid
  echo; echo "--- an apply killed during its third write"
  before=$(live)
  kelir_sql "CREATE FUNCTION hold() RETURNS trigger LANGUAGE plpgsql AS
    'BEGIN PERFORM pg_sleep(5); RETURN NEW; END';
    CREATE TRIGGER hold BEFORE INSERT ON workflow_definitions FOR EACH ROW EXECUTE FUNCTION hold()"
  "$kelir" --root "$app" apply --env dev --auto-approve >/dev/null 2>&1 &
  pid=$!
  for _ in $(seq 100); do
    [ "$(kelir_sql "SELECT count(*) FROM pg_stat_activity WHERE wait_event = 'PgSleep'")" = 0 ] || break
    sleep 0.1
  done
  kill -9 "$pid" || fail "apply ended before it could be killed"
  wait "$pid" 2>/dev/null || true
  # Waits for the write that was under way, stored or not.
  kelir_sql "DROP TRIGGER hold ON workflow_definitions; DROP FUNCTION hold()"
  [ "$(live)" = "$before" ] || fail "a killed apply changed something live: $(live)"
  [ "$(kelir_sql "SELECT count(*) FROM rad_forms WHERE status = 'DRAFT'")" -gt 0 ] \
    || fail "the killed apply had stored no draft, so this shows nothing"
  echo "nothing live changed; the next plan:"
  cli 0 plan --env dev
  grep -q "draft r1" <<<"$out" || fail "the plan does not name the drafts left behind"
}

# An empty tenant, and a copy of the app $1 in $app whose `dev` is that tenant.
tenant() {
  kelir_start "$target"
  KELIR_TOKEN=$(jq -n --arg p "$kelir_password" '{username: "parity", password: $p}' \
    | curl -fsS "$kelir_url/api/v1/auth/login" -H 'content-type: application/json' -d @- \
    | jq -r .data.accessToken)
  export KELIR_TOKEN
  rm -rf "$app"
  cp -R "$1" "$app"
  jq -n --arg url "$kelir_url" \
    '{version: 1, environments: {dev: {baseUrl: $url, account: "parity"}}}' > "$app/kelir.envs.json"
}

# Pulls what $app's manifest lists into the empty tree $1.
pull_into() {
  rm -rf "$1"; mkdir "$1"
  cp "$app/plugin.json" "$app/kelir.envs.json" "$1/"
  local app=$1
  cli 0 pull --env dev
}

# The JSON files of $1 with members sorted: the content, without asking this CLI.
content() {
  (cd "$1" && find . -name '*.json' ! -name kelir.envs.json ! -path './.kelir/*' | LC_ALL=C sort \
    | while read -r f; do echo "$f"; jq -S . "$f"; done)
}

round_trip() {
  local source=$1 name pulled
  name=$(basename "$source")
  app="$kelir_work/$name"; pulled="$app-pulled"

  echo; echo "=== $name on Kelir $target: the first empty tenant"
  tenant "$source"
  killed_apply
  echo; echo "--- apply, publish, and pull into an empty tree"
  cli 0 apply --env dev --auto-approve
  cli 0 publish --env dev --auto-approve
  pull_into "$pulled"
  # Kelir keeps no member order in a definition, so a first pull has Kelir's
  # (KARF §4.1). The content must be the same.
  diff <(content "$source") <(content "$pulled") || fail "the pulled app is not $source"
  echo "the same content as $source"
  cli 0 pull --env dev
  diff -r -x .kelir -x .gitignore -x kelir.envs.json "$source" "$app" \
    || fail "pulling over the app changed it"
  echo "pulled over the app itself: not a byte changed"

  echo; echo "=== $name on Kelir $target: the pulled tree, to a second empty tenant"
  tenant "$pulled"
  cli 0 apply --env dev --auto-approve
  cli 0 publish --env dev --auto-approve
  pull_into "$app-back"
  diff -r -x .kelir -x .gitignore "$app" "$app-back" || fail "the pulled tree differs"
  echo "byte for byte the same: $(content "$app" | grep -c '^\./') files"

  echo; echo "--- apply and publish again"
  database > "$kelir_work/before.sql"
  cli 0 apply --env dev --auto-approve
  cli 0 publish --env dev --auto-approve
  cli 0 diff --env dev --exit-code
  database > "$kelir_work/after.sql"
  diff "$kelir_work/before.sql" "$kelir_work/after.sql" || fail "the second run wrote to Kelir"
  echo "not a row of Kelir's database changed"
}

for target in "${targets[@]}"; do
  if [ "$target" = pinned ]; then target=$(kelir_pinned); fi
  for source in testdata/apps/*/; do
    round_trip "${source%/}"
  done
done
echo; echo "round trip: passed on ${targets[*]}"
