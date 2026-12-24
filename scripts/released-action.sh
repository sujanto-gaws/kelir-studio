#!/usr/bin/env bash
# The released action on a real pull request: the parts of
# .github/workflows/released-action.yml that are not the action itself.
#
# scripts/pipeline-demo.sh runs the action's scripts from this commit, with a
# stand-in for GitHub. Here the workflow uses `sujanto-gaws/kelir-studio/action`
# at a released tag, which installs a released `kelir`, and the comment is a
# real one on the pull request that runs it. "Staging" is a throwaway Kelir
# (scripts/lib/kelir.sh) that lives as long as the job.
#
#   start            a Kelir, a service account with two tokens, and the app
#                    in ./demo-app as its own git repository
#   change <1|2>     a commit to the app, as a pull request's branch has
#   check-comment    the pull request holds one plan comment, rewritten in
#                    place, in which nothing of the app's is a mention or a link
#   check-applied    the Kelir holds what the app's files say
#
# It needs docker, git, curl, jq and, for check-comment, gh. The last three
# commands need `kelir` on the PATH, where the action's first step puts it.
set -euo pipefail
cd "$(dirname "$0")/.."
app=$PWD/demo-app

fail() { echo "::error title=released action::$*"; exit 1; }
git_app() { git -C "$app" -c user.name=demo -c user.email=demo@example.com -c commit.gpgsign=false "$@"; }

start() {
  . scripts/lib/kelir.sh
  # The Kelir outlives this script: the job's later steps talk to it, and the
  # runner is thrown away with it.
  trap - EXIT
  local read_grants=(rad:form:read workflow:definition:read document-type:read rad:list:read rad:menu:read)
  local write_grants=(rad:form:create workflow:definition:create document-type:create rad:list:create
    rad:menu:create rad:form:publish workflow:definition:publish rad:form:update
    workflow:definition:update document-type:update rad:list:update rad:menu:update)
  local admin wanted ids role account reader writer
  kelir_add "$(kelir_pinned)"
  admin=$(jq -n --arg p "$kelir_password" '{username: "parity", password: $p}' \
    | curl -fsS "$kelir_url/api/v1/auth/login" -H 'content-type: application/json' -d @- \
    | jq -r .data.accessToken)
  echo "::add-mask::$admin"
  api() {
    local path=$1; shift
    curl -fsS "$kelir_url/api/v1$path" -H "authorization: Bearer $admin" \
      -H 'content-type: application/json' "$@"
  }
  wanted=$(printf '%s\n' "${read_grants[@]}" "${write_grants[@]}" | jq -R . | jq -s .)
  ids=$(api '/identity/permissions?pageSize=500' \
    | jq --argjson w "$wanted" '[.data[] | select(.permissionCode as $c | $w | index($c)) | .id]')
  [ "$(jq length <<<"$ids")" -eq 17 ] || fail "the Kelir does not know every grant"
  role=$(api /identity/roles \
    -d "$(jq -n --argjson p "$ids" '{roleCode: "STUDIO_CI", name: "Studio CI", permissionIds: $p}')" \
    | jq -r .data.id)
  account=$(api /identity/service-accounts \
    -d "$(jq -n --arg r "$role" '{username: "studio-ci", displayName: "Studio CI", roleIds: [$r]}')" \
    | jq -r .data.id)
  token() { # token <name> <grant>...
    api "/identity/service-accounts/$account/tokens" -d "$(printf '%s\n' "${@:2}" \
      | jq -R . | jq -s --arg n "$1" '{name: $n, permissionCodes: ., expiresInDays: 1}')" \
      | jq -r .data.secret
  }
  reader=$(token plan "${read_grants[@]}")
  writer=$(token apply "${read_grants[@]}" "${write_grants[@]}")
  # Masked before they are anywhere a later step could print them.
  echo "::add-mask::$reader"
  echo "::add-mask::$writer"
  { echo "KELIR_READER=$reader"; echo "KELIR_WRITER=$writer"; } >> "$GITHUB_ENV"
  echo "a service account whose role holds 17 grants; a token of 5 to plan, one of 17 to apply"

  rm -rf "$app"
  cp -R testdata/apps/procurement "$app"
  # In canonical form (KARF §4): members sorted, two spaces, one line feed.
  jq -S -n --arg url "$kelir_url" \
    '{ version: 1, environments: { staging: { baseUrl: $url, account: "studio-ci" } } }' \
    > "$app/kelir.envs.json"
  printf '/dist/\n*.kelir\n.kelir/\n' > "$app/.gitignore"
  git -C "$app" init -q -b main
  git_app add -A
  git_app commit -qm "Procurement 1.0.0"
  echo "the app is in demo-app, at $(git -C "$app" rev-parse --short HEAD)"
}

# The form's title holds what a comment must not act on: a login, and a host
# that GitHub would make a link of.
change() {
  local title
  case "$1" in
    # Short enough that the plan shows the whole of it.
    1) title="Requisition for @sujanto-gaws www.example.com" ;;
    2) title="Requisition via @sujanto-gaws www.example.com" ;;
    *) fail "change 1 or 2" ;;
  esac
  jq --arg t "$title" '.title = $t' "$app/forms/purchase_requisition.json" > "$app/form.tmp"
  mv "$app/form.tmp" "$app/forms/purchase_requisition.json"
  if [ "$1" = 1 ]; then
    jq '.version = "1.1.0"' "$app/plugin.json" > "$app/plugin.tmp"
    mv "$app/plugin.tmp" "$app/plugin.json"
  fi
  kelir --root "$app" fmt >/dev/null
  git_app commit -qam "The requisition names its cost centre ($1)"
  echo "the app is at $(git -C "$app" rev-parse --short HEAD)"
}

check_comment() {
  : "${GH_TOKEN:?}" "${GITHUB_REPOSITORY:?}" "${PR_NUMBER:?}"
  local all ours body html
  all=$(gh api -H 'Accept: application/vnd.github.full+json' --paginate \
    "/repos/$GITHUB_REPOSITORY/issues/$PR_NUMBER/comments")
  ours=$(jq '[.[] | select(.user.login == "github-actions[bot]"
    and (.body | startswith("<!-- kelir-action plan env=staging ")))]' <<<"$all")
  [ "$(jq length <<<"$ours")" -eq 1 ] \
    || fail "the pull request holds $(jq length <<<"$ours") plan comments of the action's, not one"
  [ "$(jq -r '.[0].created_at != .[0].updated_at' <<<"$ours")" = true ] \
    || fail "the comment was not rewritten in place by the second plan"
  body=$(jq -r '.[0].body' <<<"$ours")
  html=$(jq -r '.[0].body_html' <<<"$ours")
  grep -q 'Requisition via' <<<"$body" || fail "the comment is not of the second plan"
  grep -q 'sujanto-gaws' <<<"$body" || fail "the comment does not show the title, so nothing was tested"
  grep -q 'example\.com' <<<"$body" || fail "the comment does not show the host, so nothing was tested"
  ! grep -q 'user-mention' <<<"$html" || fail "the title's login is a mention in the comment"
  ! grep -qi 'href="[a-z]*:*/*www\.example\.com' <<<"$html" || fail "the title's host is a link in the comment"
  echo "one comment of the action's, rewritten in place; the login in it is no mention and the host no link"
  # A comment of anybody else that begins as the action's does is left alone.
  jq -r '.[] | select(.user.login != "github-actions[bot]" and (.body | startswith("<!-- kelir-action plan ")))
    | "a look-alike comment of \(.user.login), last written \(.updated_at): left as it is"' <<<"$all"
}

check_applied() {
  local code=0
  kelir --root "$app" --no-input diff --env staging --exit-code >/dev/null 2>&1 || code=$?
  [ "$code" -eq "${1:-0}" ] || fail "kelir diff exited $code, and $1 was expected"
  echo "kelir diff --exit-code: $code"
}

case "${1:-}" in
  start) start ;;
  change) change "${2:-}" ;;
  check-comment) check_comment ;;
  check-applied) check_applied "${2:-0}" ;;
  *) fail "start | change <1|2> | check-comment | check-applied [code]" ;;
esac
