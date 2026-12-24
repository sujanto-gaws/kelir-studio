#!/usr/bin/env bash
# The action's three modes (FR-CI-002 to FR-CI-005).
#
#   main.sh check   refuses what cannot be run, before anything is installed
#   main.sh run     runs the mode with the `kelir` at $KELIR
#
# It fails closed: an unknown mode, a missing token, a plan from another
# commit, and any failure of `kelir` (an unsupported Kelir is its exit 7) fail
# the step. No token is ever an argument of a command here. It runs on the
# bash a macOS runner has, which is 3.2.
set -euo pipefail

fail() { echo "::error title=kelir::$*"; exit 1; }

mode=${INPUT_MODE:-}
env_name=${INPUT_ENV:-}
dir=${INPUT_WORKING_DIRECTORY:-.}
artifact=${INPUT_PLAN_ARTIFACT:-}

truth() {
  case "$2" in
    true | false) ;;
    *) fail "$1 must be true or false; it is \`$2\`" ;;
  esac
}

# KELIR_TOKEN_<ENV> as `kelir` names it: upper case, `-` as `_`.
token_var() {
  echo "KELIR_TOKEN_$(tr 'a-z-' 'A-Z_' <<<"$env_name")"
}

check() {
  case "$mode" in
    validate | plan | apply) ;;
    *) fail "mode must be validate, plan or apply; it is \`$mode\`" ;;
  esac
  truth publish "${INPUT_PUBLISH:-false}"
  truth comment "${INPUT_COMMENT:-true}"
  truth skip-grant-check "${INPUT_SKIP_GRANT_CHECK:-false}"
  [ -d "$dir" ] || fail "working-directory \`$dir\` is not a folder"
  [[ "$artifact" =~ ^[A-Za-z0-9._-]*$ ]] || fail "plan-artifact may hold letters, digits, \`.\`, \`_\` and \`-\`"
  [ "$mode" != validate ] || return 0

  [[ "$env_name" =~ ^[a-z][a-z0-9-]{0,31}$ ]] || fail "$mode needs env, an environment of kelir.envs.json; it is \`$env_name\`"
  [ "${INPUT_PUBLISH:-false}" = false ] || [ "$mode" = apply ] || fail "publish is for mode apply"
  [ "${INPUT_SKIP_GRANT_CHECK:-false}" = false ] || [ "$mode" = plan ] || fail "skip-grant-check is for mode plan"
  local var
  var=$(token_var)
  # Without one `kelir` would look for a login, and a runner has none.
  [ -n "${!var:-}" ] || [ -n "${KELIR_TOKEN:-}" ] \
    || fail "$mode needs a token: give this step $var (or KELIR_TOKEN) from a secret"
}

out() { echo "$1=$2" >> "$GITHUB_OUTPUT"; }

# Ends the step: the outputs, one line for the log, and kelir's exit code.
finish() {
  local code=$1 summary=$2
  out exit-code "$code"
  out summary "$summary"
  if [ "$code" -eq 0 ]; then
    echo "$summary"
  else
    echo "::error title=kelir $mode::$summary"
  fi
  exit "$code"
}

# Runs `kelir` in the app's folder; its exit code is in $code.
kelir() {
  code=0
  (cd "$dir" && "$KELIR" --no-input "$@") || code=$?
}

validate() {
  # FR-CI-002: this mode is given no secret, whatever the job holds.
  local var
  for var in $(compgen -e); do
    case "$var" in KELIR_TOKEN | KELIR_TOKEN_* | KELIR_USERNAME | KELIR_PASSWORD | COMMENT_TOKEN) unset "$var" ;; esac
  done
  kelir fmt --check
  local fmt=$code
  kelir validate
  if [ "$code" -ne 0 ]; then finish "$code" "the app is not valid"; fi
  if [ "$fmt" -ne 0 ]; then finish "$fmt" "the app's files are not in canonical form: run \`kelir fmt\`"; fi
  finish 0 "the app is valid"
}

# One call of GitHub's API. The token goes to curl on its standard input.
github() {
  local method=$1 path=$2 body=${3:-}
  local args=(--fail --silent --show-error --request "$method" --config -
    --header "Accept: application/vnd.github+json" --header "X-GitHub-Api-Version: 2022-11-28")
  [ -z "$body" ] || args+=(--header "Content-Type: application/json" --data-binary "@$body")
  printf 'header = "Authorization: Bearer %s"\n' "$COMMENT_TOKEN" \
    | curl "${args[@]}" "${GITHUB_API_URL:-https://api.github.com}$path"
}

# FR-CI-003: one comment per environment and app folder, written again each
# time. It is found by its first line.
comment() {
  local plan_md=$1 number marker body id page found author=${INPUT_COMMENT_AUTHOR:-github-actions[bot]}
  number=$(jq -r '.pull_request.number // empty' "$GITHUB_EVENT_PATH" 2>/dev/null || true)
  [[ "$number" =~ ^[0-9]+$ ]] || { echo "not a pull request: no comment"; return 0; }
  [ -n "${COMMENT_TOKEN:-}" ] || fail "comment needs github-token"
  marker="<!-- kelir-action plan env=$env_name dir=${dir//[^A-Za-z0-9._\/-]/_} -->"
  body=$(mktemp)
  { echo "$marker"; cat "$plan_md"; } | jq --raw-input --slurp '{ body: . }' > "$body"
  # Every comment of ours that begins with the marker, oldest first. Anybody
  # can post a comment that begins as ours does, and this token could write
  # it: its author could then change the plan reviewers read.
  local ids=""
  for page in 1 2 3 4 5 6 7 8 9 10; do
    found=$(github GET "/repos/$GITHUB_REPOSITORY/issues/$number/comments?per_page=100&page=$page") \
      || fail "cannot read the pull request's comments"
    ids="$ids $(jq -r --arg marker "$marker" --arg author "$author" \
      '.[] | select(.user.login == $author and ((.body // "") | startswith($marker + "\n"))) | .id' \
      <<<"$found" | tr -d '\r' | tr '\n' ' ')"
    [ "$(jq length <<<"$found")" -eq 100 ] || break
  done
  # The first of them this token may write is the one.
  for id in $ids; do
    [[ "$id" =~ ^[0-9]+$ ]] || continue
    if github PATCH "/repos/$GITHUB_REPOSITORY/issues/comments/$id" "$body" >/dev/null 2>&1; then
      echo "the plan's comment is updated"
      rm -f "$body"
      return 0
    fi
  done
  github POST "/repos/$GITHUB_REPOSITORY/issues/$number/comments" "$body" >/dev/null \
    || fail "cannot post the plan to the pull request"
  echo "the plan is posted as a comment"
  rm -f "$body"
}

plan() {
  rm -rf "$PLAN_DIR"
  mkdir -p "$PLAN_DIR"
  local plan_json="$PLAN_DIR/plan.json" plan_md="$PLAN_DIR/plan.md" reader=()
  [ "${INPUT_SKIP_GRANT_CHECK:-false}" = false ] || reader=(--skip-grant-check)
  kelir plan --env "$env_name" --out "$plan_json" --format markdown --detailed-exitcode \
    ${reader[@]+"${reader[@]}"} > "$plan_md"
  local planned=$code
  if [ ! -s "$plan_json" ]; then
    # Nothing was planned: `kelir` has said why.
    cat "$plan_md"
    rm -rf "$PLAN_DIR"
    finish "$planned" "kelir plan failed for $env_name (exit $planned)"
  fi
  cat "$plan_md" >> "$GITHUB_STEP_SUMMARY"
  local commit
  commit=$(jq -r '.app.commit // empty' "$plan_json")
  if [ "$(jq -r '.app.dirty' "$plan_json")" != false ] || [ -z "$commit" ]; then
    rm -rf "$PLAN_DIR"
    fail "the plan is not of a commit: the app's folder has changes that are not committed"
  fi
  local counts changes blocked
  counts=$(jq -r '.summary | to_entries | map(select(.value > 0 and .key != "no-op") | "\(.value) \(.key)") | join(", ")' "$plan_json")
  blocked=$(jq -r '.summary.blocked // 0' "$plan_json")
  changes=false
  [ "$planned" -ne 10 ] || changes=true
  out has-changes "$changes"
  out plan-path "$plan_json"
  if [ "${INPUT_COMMENT:-true}" = true ]; then comment "$plan_md"; fi
  case "$planned" in
    0) finish 0 "nothing to change on $env_name" ;;
    10) finish 0 "plan for $env_name: $counts" ;;
    *)
      # A blocked plan is shown, and is not kept to be applied.
      rm -rf "$PLAN_DIR"
      finish "$planned" "the plan for $env_name is refused (exit $planned; $blocked blocked)"
      ;;
  esac
}

apply() {
  local publish=${INPUT_PUBLISH:-false} from=()
  if [ -n "$artifact" ]; then
    # FR-CI-004: the plan that was reviewed, of this commit and this environment.
    local plan_json="$PLAN_DIR/plan.json" head planned target
    [ -s "$plan_json" ] || fail "the artefact $artifact holds no plan.json"
    head=$(git -C "$dir" rev-parse HEAD) || fail "working-directory is not in a git repository"
    planned=$(jq -r '.app.commit // empty' "$plan_json") || fail "plan.json is not a plan"
    [ "$planned" = "$head" ] || fail "the plan is of commit ${planned:-(none)}, and this is $head: plan again"
    [ "$(jq -r '.app.dirty' "$plan_json")" = false ] || fail "the plan was made with changes that were not committed"
    target=$(jq -r '.target.env // empty' "$plan_json")
    [ "$target" = "$env_name" ] || fail "the plan is for \`$target\`, and env is \`$env_name\`"
    from=("$(cd "$PLAN_DIR" && pwd)/plan.json")
  fi
  kelir apply ${from[@]+"${from[@]}"} --env "$env_name" --auto-approve
  [ "$code" -eq 0 ] || finish "$code" "kelir apply failed on $env_name (exit $code)"
  [ "$publish" = true ] || finish 0 "applied to $env_name; nothing is live until it is published"
  kelir publish ${from[@]+"${from[@]}"} --env "$env_name" --auto-approve
  [ "$code" -eq 0 ] || finish "$code" "applied to $env_name, and kelir publish failed (exit $code)"
  finish 0 "applied and published to $env_name"
}

case "${1:-}" in
  check) check ;;
  run)
    check
    [ -x "${KELIR:-}" ] || fail "kelir is not installed"
    : "${PLAN_DIR:?}"
    "$mode"
    ;;
  *) fail "main.sh check | run" ;;
esac
