#!/usr/bin/env bash
# Phase 4's exit demo (plan §5, SRS §9.4): a pull request is validated and
# planned, and the plan is shown as a comment; merging applies to staging;
# tagging applies to production; and the tokens used hold no grant beyond the
# seventeen of plan §6 criterion 6.
#
# "Staging" and "production" are two throwaway Kelirs (scripts/lib/kelir.sh).
# Each step is the action in action/, run as a workflow's step runs it and
# with the inputs of action/examples/. A git repository made here stands in
# for the pull request, the merge and the tag, and action/test/github.py for
# the pull request's comments. Nothing is asked of GitHub or of a real tenant.
#
# It needs docker, git, curl, jq, python3 and cargo, on Linux x86-64.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/lib/kelir.sh
repo=$PWD
work=$kelir_work

fail() { echo "FAILED: $*" >&2; exit 1; }

read_grants=(rad:form:read workflow:definition:read document-type:read rad:list:read rad:menu:read)
write_grants=(rad:form:create workflow:definition:create document-type:create rad:list:create
  rad:menu:create rad:form:publish workflow:definition:publish rad:form:update
  workflow:definition:update document-type:update rad:list:update rad:menu:update)

echo "=== a release of this commit, for the action to install"
cargo build -q --locked -p kelir-cli
version=$(action/test/release.sh "$work/releases")
echo "kelir $version, with its SHA256SUMS"

# --- two Kelirs, and on each a service account with two tokens ----------------
secrets="$work/secrets"
: > "$secrets"
# provision <name>: sets <name>_url, <name>_reader and <name>_writer.
provision() {
  local name=$1 admin wanted ids role account answer
  kelir_add "$(kelir_pinned)"
  admin=$(jq -n --arg p "$kelir_password" '{username: "parity", password: $p}' \
    | curl -fsS "$kelir_url/api/v1/auth/login" -H 'content-type: application/json' -d @- \
    | jq -r .data.accessToken)
  api() {
    local path=$1; shift
    curl -fsS "$kelir_url/api/v1$path" -H "authorization: Bearer $admin" \
      -H 'content-type: application/json' "$@"
  }
  wanted=$(printf '%s\n' "${read_grants[@]}" "${write_grants[@]}" | jq -R . | jq -s .)
  ids=$(api '/identity/permissions?pageSize=500' \
    | jq --argjson w "$wanted" '[.data[] | select(.permissionCode as $c | $w | index($c)) | .id]')
  [ "$(jq length <<<"$ids")" -eq 17 ] || fail "$name does not know every grant"
  role=$(api /identity/roles \
    -d "$(jq -n --argjson p "$ids" '{roleCode: "STUDIO_CI", name: "Studio CI", permissionIds: $p}')" \
    | jq -r .data.id)
  account=$(api /identity/service-accounts \
    -d "$(jq -n --arg r "$role" '{username: "studio-ci", displayName: "Studio CI", roleIds: [$r]}')" \
    | jq -r .data.id)
  token() { # token <name> <grant>...
    answer=$(api "/identity/service-accounts/$account/tokens" -d "$(printf '%s\n' "${@:2}" \
      | jq -R . | jq -s --arg n "$1" '{name: $n, permissionCodes: ., expiresInDays: 1}')")
    jq -r .data.secret <<<"$answer" | tee -a "$secrets"
  }
  printf -v "${name}_url" '%s' "$kelir_url"
  printf -v "${name}_reader" '%s' "$(token plan "${read_grants[@]}")"
  printf -v "${name}_writer" '%s' "$(token apply "${read_grants[@]}" "${write_grants[@]}")"
  echo "$name: a service account whose role holds 17 grants; a token of 5 to plan, one of 17 to apply"
}
echo; echo "=== staging and production: two empty Kelirs"
provision staging
provision prod

# --- GitHub's comments, and the app's repository -------------------------------
comment_token="ghs_demo$RANDOM$RANDOM$RANDOM"
echo "$comment_token" >> "$secrets"
python3 -I action/test/github.py "$work/port" "$work/api.log" "$comment_token" &
github_pid=$!
# The library's cleanup ends the script, so it is given the exit code.
trap 'demo_status=$?; kill "$github_pid" 2>/dev/null || true; kelir_cleanup "$demo_status"' EXIT
for _ in $(seq 50); do [ -s "$work/port" ] && break; sleep 0.1; done
api_url="http://127.0.0.1:$(cat "$work/port")"
comments() { curl -fsS -H "Authorization: Bearer $comment_token" "$api_url/test/comments"; }
echo '{ "pull_request": { "number": 7 } }' > "$work/pull_request.json"
echo '{ "ref": "refs/heads/main" }' > "$work/push.json"

app="$work/app"
cp -R testdata/apps/procurement "$app"
jq -n --arg staging "$staging_url" --arg prod "$prod_url" '{ version: 1, environments: {
    staging: { baseUrl: $staging, account: "studio-ci" },
    prod: { baseUrl: $prod, account: "studio-ci", protected: true } } }' > "$app/kelir.envs.json"
target/debug/kelir --root "$app" fmt >/dev/null
# As `kelir init` writes it: what a run leaves under .kelir/ is not the app's.
printf '/dist/\n*.kelir\n.kelir/\n' > "$app/.gitignore"
git -C "$app" init -q -b main
git_app() { git -C "$app" -c user.name=demo -c user.email=demo@example.com -c commit.gpgsign=false "$@"; }
git_app add -A
git_app commit -qm "Procurement 1.0.0"

# --- one step of a workflow ---------------------------------------------------
mkdir -p "$work/tmp"
log_all="$work/steps.log"
: > "$log_all"
# use <exit code wanted> <event> <token variable>=<token> <input>=<value>...
# Installs the pinned kelir and runs the mode, as `uses: …/action` does. What
# the step printed is in $said, and its outputs in $work/output.
use() {
  local want=$1 event=$2 code=0 kelir_bin
  shift 2
  local vars=(PATH="$PATH" HOME="$HOME" RUNNER_OS=Linux RUNNER_ARCH=X64 RUNNER_TEMP="$work/tmp"
    GITHUB_OUTPUT="$work/output" GITHUB_PATH="$work/path" GITHUB_STEP_SUMMARY="$work/summary"
    GITHUB_EVENT_PATH="$work/$event.json" GITHUB_REPOSITORY=o/r GITHUB_API_URL="$api_url"
    INPUT_CLI_VERSION="$version" INPUT_RELEASES_URL="file://$work/releases" INPUT_WORKING_DIRECTORY="$app"
    PLAN_DIR="$work/tmp/kelir-plan" COMMENT_TOKEN="$comment_token")
  : > "$work/output"; : > "$work/summary"; : > "$work/path"
  said=$(env -i "${vars[@]}" "$@" bash "$repo/action/main.sh" check 2>&1) || code=$?
  if [ "$code" -eq 0 ]; then
    said=$(env -i "${vars[@]}" "$@" bash "$repo/action/install.sh" 2>&1) || fail "install: $said"
    kelir_bin=$(sed -n 's/^kelir=//p' "$work/output")
    said=$(env -i "${vars[@]}" KELIR="$kelir_bin" "$@" bash "$repo/action/main.sh" run 2>&1) || code=$?
  fi
  printf '%s\n' "$said" >> "$log_all"
  cat "$work/output" "$work/summary" >> "$log_all"
  sed 's/^/    /' <<<"$said"
  [ "$code" -eq "$want" ] || fail "the step exited $code, expected $want"
}
output() { sed -n "s/^$1=//p" "$work/output"; }
# What an environment holds, against the files checked out: 0 the same, 10 not.
differs() {
  local code=0 name=$1 reader=${1}_reader
  KELIR_TOKEN="${!reader}" target/debug/kelir --root "$app" --no-input diff --env "$name" --exit-code >/dev/null 2>&1 || code=$?
  echo "$code"
}
# The artefact, as it is uploaded by one job and downloaded by the next.
artifact="$work/artifact"
upload() { rm -rf "$artifact"; mv "$work/tmp/kelir-plan" "$artifact"; }
download() { rm -rf "$work/tmp/kelir-plan"; cp -R "$artifact" "$work/tmp/kelir-plan"; }

echo; echo "=== 1. the first push to main: staging is given the app"
echo "--- staging.yml: mode apply, env staging, publish true"
use 0 push KELIR_TOKEN_STAGING="$staging_writer" INPUT_MODE=apply INPUT_ENV=staging INPUT_PUBLISH=true
[ "$(differs staging)" -eq 0 ] || fail "staging does not hold the app"
[ "$(differs prod)" -eq 10 ] || fail "production holds something already"
echo "staging holds the app; production holds nothing"

echo; echo "=== 2. a pull request"
git_app checkout -q -b cost-centre
jq '.title = "Purchase Requisition (with cost centre)"' "$app/forms/purchase_requisition.json" > "$work/form.json"
mv "$work/form.json" "$app/forms/purchase_requisition.json"
jq '.version = "1.1.0"' "$app/plugin.json" > "$work/plugin.json"
mv "$work/plugin.json" "$app/plugin.json"
target/debug/kelir --root "$app" fmt >/dev/null
git_app commit -qam "The requisition names its cost centre"
echo "--- pull-request.yml, job validate: mode validate (the job has no secret)"
use 0 pull_request INPUT_MODE=validate
echo "--- pull-request.yml, job plan: mode plan, env staging, skip-grant-check true (the token only reads)"
use 0 pull_request KELIR_TOKEN_STAGING="$staging_reader" INPUT_MODE=plan INPUT_ENV=staging INPUT_SKIP_GRANT_CHECK=true
[ "$(output has-changes)" = true ] || fail "the plan has no changes"
[ "$(comments | jq length)" -eq 1 ] || fail "there is not one comment"
echo; echo "--- the pull request's comment:"
comments | jq -r '.[0].body' | tee "$work/comment.md" | sed 's/^/    | /'
grep -q 'form purchase\\_requisition\|form purchase_requisition' "$work/comment.md" || fail "the comment does not name the form"
[ "$(differs staging)" -eq 10 ] || fail "planning changed nothing, and staging should differ from the branch"

echo; echo "--- a second commit to the pull request: the comment is written again, not added to"
jq '.title = "Purchase Requisition (cost centre)"' "$app/forms/purchase_requisition.json" > "$work/form.json"
mv "$work/form.json" "$app/forms/purchase_requisition.json"
target/debug/kelir --root "$app" fmt >/dev/null
git_app commit -qam "A shorter title"
use 0 pull_request KELIR_TOKEN_STAGING="$staging_reader" INPUT_MODE=plan INPUT_ENV=staging INPUT_SKIP_GRANT_CHECK=true
[ "$(comments | jq -c '[length, .[0].edits]')" = "[1,1]" ] || fail "the comment was not rewritten in place"

echo; echo "--- a pull request that breaks the app is stopped by validate"
git_app checkout -q -b broken
jq 'del(.title)' "$app/forms/purchase_requisition.json" > "$work/form.json"
mv "$work/form.json" "$app/forms/purchase_requisition.json"
git_app commit -qam "A form with no title"
use 2 pull_request INPUT_MODE=validate
git_app checkout -q cost-centre

echo; echo "=== 3. the pull request is merged: staging is applied to"
git_app checkout -q main
git_app merge -q --no-ff -m "Merge pull request #7" cost-centre
echo "--- staging.yml: mode apply, env staging, publish true"
use 0 push KELIR_TOKEN_STAGING="$staging_writer" INPUT_MODE=apply INPUT_ENV=staging INPUT_PUBLISH=true
[ "$(differs staging)" -eq 0 ] || fail "staging does not hold what was merged"
[ "$(differs prod)" -eq 10 ] || fail "production changed on a merge"
echo "staging holds what was merged; production is untouched"

echo; echo "=== 4. the tag v1.1.0: production"
git_app tag v1.1.0
echo "--- production.yml, job plan: mode plan, env prod, plan-artifact plan-prod, skip-grant-check true"
use 0 push KELIR_TOKEN_PROD="$prod_reader" INPUT_MODE=plan INPUT_ENV=prod INPUT_PLAN_ARTIFACT=plan-prod \
  INPUT_SKIP_GRANT_CHECK=true
[ "$(output has-changes)" = true ] || fail "there is nothing to release"
upload
[ "$(differs prod)" -eq 10 ] || fail "the plan job changed production"

echo; echo "--- the token that plans cannot apply the plan"
download
use 4 push KELIR_TOKEN_PROD="$prod_reader" INPUT_MODE=apply INPUT_ENV=prod INPUT_PLAN_ARTIFACT=plan-prod INPUT_PUBLISH=true
[ "$(differs prod)" -eq 10 ] || fail "the reading token changed production"

echo; echo "--- a plan is not applied from another commit"
git_app commit -q --allow-empty -m "Something else"
download
use 1 push KELIR_TOKEN_PROD="$prod_writer" INPUT_MODE=apply INPUT_ENV=prod INPUT_PLAN_ARTIFACT=plan-prod INPUT_PUBLISH=true
git_app reset -q --hard v1.1.0
[ "$(differs prod)" -eq 10 ] || fail "a plan of another commit changed production"

echo; echo "--- production.yml, job apply, once a reviewer of the \`production\` environment approves:"
echo "    mode apply, env prod, plan-artifact plan-prod, publish true"
download
use 0 push KELIR_TOKEN_PROD="$prod_writer" INPUT_MODE=apply INPUT_ENV=prod INPUT_PLAN_ARTIFACT=plan-prod INPUT_PUBLISH=true
[ "$(differs prod)" -eq 0 ] || fail "production does not hold the release"
echo "production holds 1.1.0"

echo; echo "=== 5. what the tokens could do, and where they are"
for name in staging prod; do
  for kind in reader writer; do
    var=${name}_$kind
    held=$(curl -fsS "$(eval echo "\$${name}_url")/api/v1/auth/me" -H "authorization: Bearer ${!var}" \
      | jq -r '.data.permissions | length')
    echo "$name, the token that $([ $kind = reader ] && echo plans || echo applies): $held grants"
    [ "$held" -eq "$([ $kind = reader ] && echo 5 || echo 17)" ] || fail "$var holds $held grants"
  done
done
while read -r secret; do
  for where in "$log_all" "$work/api.log" "$artifact" "$work/tmp" "$app" "$work/comment.md"; do
    ! grep -rqF -- "$secret" "$where" || fail "a token is in ${where#"$work"/}"
  done
done < "$secrets"
echo "no token is in a log, an output, a summary, a plan, a comment or the repository"

echo; echo "pipeline demo: passed"
