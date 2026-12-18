#!/usr/bin/env bash
# Phase 3's exit demo (plan §5, SRS §9.3): a new form and a new workflow are
# authored in `kelir studio` with Kelir's builders, the files change on disk,
# `git diff` reads cleanly, and an edit made outside reloads in the open
# builder. Then what the browser wrote is published to an empty Kelir, at the
# commit the builders come from, and pulled back with the same content.
#
# The authoring is the browser test packages/studio-ui/e2e/demo.spec.ts. This
# script builds the studio, runs that test, and does the rest. It needs docker,
# git, curl, jq, cargo with the wasm32-unknown-unknown target, and Node with
# Playwright's Chromium (`npx playwright install chromium`).
#
# The Kelir it starts is a throwaway (scripts/lib/kelir.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/lib/kelir.sh

fail() { echo "FAILED: $*" >&2; exit 1; }

echo "=== the studio, with the pinned Kelir's builders"
scripts/builders.sh --check
scripts/wasm.sh
(cd packages/studio-ui && npm ci --silent && npm run -s build >/dev/null)
cargo build -q --locked --features ui -p kelir-cli
kelir="$PWD/target/debug/kelir"

echo; echo "=== a form and a workflow, authored in the browser"
app="$kelir_work/app"
(cd packages/studio-ui && DEMO_OUT="$app" npx playwright test --project=chromium demo)
[ -d "$app" ] || fail "the browser test left no app"

# Runs the CLI in the app's directory, showing the command and its output. The
# output is also in $out, and the exit code must be $1.
cli() {
  local want=$1 code=0; shift
  echo; echo "\$ kelir $*"
  out=$("$kelir" --root "$app" "$@" 2>&1) || code=$?
  echo "$out"
  [ "$code" -eq "$want" ] || fail "exit $code, expected $want"
}

echo; echo "=== what git shows"
echo "\$ git status --short"; git -C "$app" status --short
echo "\$ git diff"; git -C "$app" --no-pager diff
git -C "$app" add -N forms/leave_request.json workflows/leave_approval.json
echo "\$ git diff --stat, with the new files"; git -C "$app" --no-pager diff --stat
[ "$(git -C "$app" diff --numstat | awk '{gone += $2} END {print gone}')" = 0 ] \
  || fail "authoring removed lines"
for f in forms/leave_request.json workflows/leave_approval.json; do
  echo; echo "--- $f"; cat "$app/$f"
  # Canonical: members indented by two, one to a line, and a newline at the end.
  jq --indent 2 . "$app/$f" | diff - "$app/$f" >/dev/null || fail "$f is not canonical JSON"
done
cli 0 validate

echo; echo "=== published to an empty Kelir, and pulled back"
kelir_start "$(kelir_pinned)"
KELIR_TOKEN=$(jq -n --arg p "$kelir_password" '{username: "parity", password: $p}' \
  | curl -fsS "$kelir_url/api/v1/auth/login" -H 'content-type: application/json' -d @- \
  | jq -r .data.accessToken)
export KELIR_TOKEN
jq -n --arg url "$kelir_url" \
  '{version: 1, environments: {dev: {baseUrl: $url, account: "parity"}}}' > "$app/kelir.envs.json"
cli 0 apply --env dev --auto-approve
cli 0 publish --env dev --auto-approve
cli 0 diff --env dev --exit-code

# What Kelir holds of the two, live.
[ "$(kelir_sql "SELECT status FROM rad_forms WHERE form_key = 'leave_request'")" = PUBLISHED ] \
  || fail "the form is not published"
[ "$(kelir_sql "SELECT status FROM workflow_definitions WHERE workflow_key = 'leave_approval'")" = ACTIVE ] \
  || fail "the workflow is not active"

pulled="$kelir_work/pulled"
mkdir "$pulled"
cp "$app/plugin.json" "$app/kelir.envs.json" "$pulled/"
out=$("$kelir" --root "$pulled" pull --env dev 2>&1) || fail "pull: $out"
for f in forms/leave_request.json workflows/leave_approval.json; do
  # Kelir keeps no member order in a definition (KARF §4.1): the content.
  diff <(jq -S . "$app/$f") <(jq -S . "$pulled/$f") || fail "Kelir's $f is not the one authored"
done
echo "Kelir holds the form and the workflow as they were authored"

echo; echo "exit demo: passed on Kelir $(kelir_pinned)"
