#!/usr/bin/env bash
# The action's scripts, run as a runner runs them: against the stub Kelir, a
# stand-in for GitHub's comments (github.py), and a release made here from the
# `kelir` just built. Nothing outside this machine is asked anything.
#
# It needs cargo, git, curl, jq, python3 and tar, on Linux x86-64.
set -euo pipefail
cd "$(dirname "$0")/../.."
repo=$PWD

cargo build -q --locked -p kelir-cli -p kelir-stub
work=$(mktemp -d)
pids=()
trap 'kill "${pids[@]}" 2>/dev/null || true; rm -rf "$work"' EXIT

fail() { echo "FAILED: $*" >&2; echo "--- the step said:" >&2; echo "${log:-}" >&2; exit 1; }
ok() { echo "ok  $*"; }

# --- a release, as scripts/release.sh names its files -------------------------
version=$(action/test/release.sh "$work/good")
folder="kelir-$version-x86_64-unknown-linux-gnu"
release() { # release <folder under $work> : a copy of the good release
  mkdir -p "$work/$1/v$version"
  cp "$work/good/v$version/"* "$work/$1/v$version/"
}
sum=$(cut -d' ' -f1 "$work/good/v$version/SHA256SUMS")

# --- three Kelirs: one as it should be, one too new, one that withholds a grant
kelir_token=stub-test-token # the stub's own
stub() { # stub <name> [VAR=value]: its URL is in $work/<name>.url
  env "${@:2}" target/debug/kelir-stub > "$work/$1.url" &
  pids+=($!)
  for _ in $(seq 50); do [ -s "$work/$1.url" ] && return 0; sleep 0.1; done
  fail "the stub did not start"
}
stub dev
stub next KELIR_STUB_VERSION=2.0.0
stub locked KELIR_STUB_WITHOUT=rad:form:create

# --- GitHub's comments --------------------------------------------------------
comment_token="ghs_test$RANDOM$RANDOM$RANDOM"
python3 -I action/test/github.py "$work/port" "$work/api.log" "$comment_token" &
pids+=($!)
for _ in $(seq 50); do [ -s "$work/port" ] && break; sleep 0.1; done
api="http://127.0.0.1:$(cat "$work/port")"
comments() { curl -fsS -H "Authorization: Bearer $comment_token" "$api/test/comments"; }
echo '{ "pull_request": { "number": 7 } }' > "$work/pr.json"
echo '{ "ref": "refs/heads/main" }' > "$work/push.json"

# --- an app in a repository ---------------------------------------------------
app="$work/app"
action/test/app.sh "$app" "$(cat "$work/dev.url")" "next=$(cat "$work/next.url")" "locked=$(cat "$work/locked.url")"
git_app() { git -C "$app" -c user.name=test -c user.email=test@example.com -c commit.gpgsign=false "$@"; }
relabel() { # relabel <from> <to>: one committed change to the form
  sed -i "s/\"label\": \"$1\"/\"label\": \"$2\"/" "$app/forms/purchase_requisition.json"
  git_app commit -qam "label $2"
}

# --- running a step -----------------------------------------------------------
# What `kelir` and `curl` were run with is written down, to look for a token in.
mkdir -p "$work/bin" "$work/tmp"
real_curl=$(command -v curl)
cat > "$work/bin/curl" <<SHIM
#!/usr/bin/env bash
printf 'curl %s\n' "\$*" >> "$work/args.log"
exec "$real_curl" "\$@"
SHIM
cat > "$work/kelir" <<SHIM
#!/usr/bin/env bash
printf 'kelir %s\n' "\$*" >> "$work/args.log"
env | cut -d= -f1 | sort > "$work/kelir.env"
exec "\$REAL_KELIR" "\$@"
SHIM
chmod +x "$work/bin/curl" "$work/kelir"
: > "$work/args.log"; : > "$work/all.log"; : > "$work/api.log"
plan_dir="$work/tmp/kelir-plan"

# step <exit code wanted> <script and argument> [VAR=value...]
# The step's output is in $log, and what it wrote to GITHUB_OUTPUT in $work/output.
step() {
  local want=$1 script=$2 code=0
  shift 2
  : > "$work/output"; : > "$work/summary"; : > "$work/path"
  # shellcheck disable=SC2086
  log=$(env -i PATH="$work/bin:$PATH" HOME="$HOME" RUNNER_OS=Linux RUNNER_ARCH=X64 RUNNER_TEMP="$work/tmp" \
    GITHUB_OUTPUT="$work/output" GITHUB_PATH="$work/path" GITHUB_STEP_SUMMARY="$work/summary" \
    GITHUB_EVENT_PATH="$work/pr.json" GITHUB_REPOSITORY=o/r GITHUB_API_URL="$api" \
    INPUT_CLI_VERSION="$version" INPUT_RELEASES_URL="file://$work/good" INPUT_WORKING_DIRECTORY="$app" \
    KELIR="$work/kelir" REAL_KELIR="${installed:-}" PLAN_DIR="$plan_dir" COMMENT_TOKEN="$comment_token" \
    "$@" bash $repo/action/$script 2>&1) || code=$?
  printf '%s\n' "$log" >> "$work/all.log"
  cat "$work/output" "$work/summary" >> "$work/all.log"
  [ "$code" -eq "$want" ] || fail "exit $code, expected $want, from: $script $*"
}
says() { grep -qF -- "$1" <<<"$log" || fail "it did not say: $1"; }
output() { sed -n "s/^$1=//p" "$work/output"; }
is() { [ "$2" = "$3" ] || fail "$1 is \`$2\`, expected \`$3\`"; }
ran() { grep -c "^${1:-}" "$work/args.log" || true; }

echo "=== what cannot be run is refused before anything is installed"
step 1 "main.sh check" INPUT_MODE=deploy; says "mode must be validate, plan or apply"
step 1 "main.sh check"; says "mode must be"
step 1 "main.sh check" INPUT_MODE=plan INPUT_ENV=dev; says "plan needs a token: give this step KELIR_TOKEN_DEV"
step 1 "main.sh check" INPUT_MODE=apply INPUT_ENV=eu-prod KELIR_TOKEN_DEV=x; says "KELIR_TOKEN_EU_PROD"
step 1 "main.sh check" INPUT_MODE=apply INPUT_ENV=dev KELIR_TOKEN=; says "apply needs a token"
step 1 "main.sh check" INPUT_MODE=plan KELIR_TOKEN=x; says "plan needs env"
step 1 "main.sh check" INPUT_MODE=plan "INPUT_ENV=dev --auto-approve" KELIR_TOKEN=x; says "plan needs env"
step 1 "main.sh check" INPUT_MODE=apply INPUT_ENV=dev KELIR_TOKEN=x INPUT_PUBLISH=yes; says "publish must be true or false"
step 1 "main.sh check" INPUT_MODE=plan INPUT_ENV=dev KELIR_TOKEN=x INPUT_PUBLISH=true; says "publish is for mode apply"
step 1 "main.sh check" INPUT_MODE=apply INPUT_ENV=dev KELIR_TOKEN=x INPUT_SKIP_GRANT_CHECK=true; says "skip-grant-check is for mode plan"
step 1 "main.sh check" INPUT_MODE=plan INPUT_ENV=dev KELIR_TOKEN=x INPUT_SKIP_GRANT_CHECK=1; says "skip-grant-check must be true or false"
step 1 "main.sh check" INPUT_MODE=plan INPUT_ENV=dev KELIR_TOKEN=x "INPUT_PLAN_ARTIFACT=a/../b"; says "plan-artifact may hold"
step 1 "main.sh check" INPUT_MODE=validate INPUT_WORKING_DIRECTORY="$work/none"; says "is not a folder"
step 0 "main.sh check" INPUT_MODE=validate
step 0 "main.sh check" INPUT_MODE=plan INPUT_ENV=dev KELIR_TOKEN_DEV=x
step 0 "main.sh check" INPUT_MODE=apply INPUT_ENV=eu-prod KELIR_TOKEN_EU_PROD=x INPUT_PUBLISH=true
step 1 "main.sh run" INPUT_MODE=validate KELIR="$work/none"; says "kelir is not installed"
is "commands run so far" "$(ran)" 0
ok "an unknown mode, a missing token or environment, and a bad input"

echo "=== only the released file is installed"
step 0 install.sh; says "installed kelir $version"
installed=$(output kelir)
is "the installed kelir" "$("$installed" --version | head -n 1)" "kelir $version"
is "the PATH's new entry" "$(cat "$work/path")" "$(dirname "$installed")"
step 1 install.sh INPUT_CLI_VERSION=latest; says "cli-version must be one released version"
step 1 install.sh INPUT_CLI_VERSION=; says "cli-version must be"
step 1 install.sh RUNNER_ARCH=ARM64; says "there is no kelir for this runner"
step 1 install.sh INPUT_RELEASES_URL=http://example.com/releases; says "releases-url must begin https://"
step 1 install.sh INPUT_CLI_VERSION=9.9.9; says "cannot download"
release tampered; printf 'x' >> "$work/tampered/v$version/$folder.tar.gz"
step 1 install.sh INPUT_RELEASES_URL="file://$work/tampered"; says "is not the file that was released"
[ -z "$(output kelir)" ] || fail "a kelir was installed from a file that was changed"
release unlisted; echo "$sum  another-file.tar.gz" > "$work/unlisted/v$version/SHA256SUMS"
step 1 install.sh INPUT_RELEASES_URL="file://$work/unlisted"; says "has no line for $folder.tar.gz"
release bare; rm "$work/bare/v$version/SHA256SUMS"
step 1 install.sh INPUT_RELEASES_URL="file://$work/bare"; says "cannot download SHA256SUMS"
# With the checksum given, it is the one that counts, and SHA256SUMS is not read.
step 0 install.sh INPUT_RELEASES_URL="file://$work/bare" INPUT_CLI_SHA256="$sum"
step 0 install.sh INPUT_CLI_SHA256="$(tr 'a-f' 'A-F' <<<"$sum")"
step 1 install.sh INPUT_CLI_SHA256="${sum%?}0x"; says "cli-sha256 is not a SHA-256"
wrong=$(printf '%064d' 0)
step 1 install.sh INPUT_CLI_SHA256="$wrong"; says "is not the file that was released"
# The right checksum of a file that is another version.
mkdir -p "$work/renamed/v9.9.9" "$work/stage9/kelir-9.9.9-x86_64-unknown-linux-gnu"
cp target/debug/kelir "$work/stage9/kelir-9.9.9-x86_64-unknown-linux-gnu/"
tar -C "$work/stage9" -czf "$work/renamed/v9.9.9/kelir-9.9.9-x86_64-unknown-linux-gnu.tar.gz" kelir-9.9.9-x86_64-unknown-linux-gnu
(cd "$work/renamed/v9.9.9" && sha256sum ./*.tar.gz | sed 's|\./||' > SHA256SUMS)
step 1 install.sh INPUT_RELEASES_URL="file://$work/renamed" INPUT_CLI_VERSION=9.9.9; says "not kelir 9.9.9"
ok "a version that is not one, a runner there is no kelir for, a changed file, a wrong checksum"

echo "=== validate, with no secret"
step 0 "main.sh run" INPUT_MODE=validate KELIR_TOKEN="$kelir_token" KELIR_TOKEN_DEV="$kelir_token" KELIR_PASSWORD=p
is summary "$(output summary)" "the app is valid"
is exit-code "$(output exit-code)" 0
! grep -qE '^(KELIR_TOKEN|KELIR_TOKEN_.*|KELIR_USERNAME|KELIR_PASSWORD|COMMENT_TOKEN)$' "$work/kelir.env" \
  || fail "validate ran kelir with a secret: $(tr '\n' ' ' < "$work/kelir.env")"
printf '\n\n' >> "$app/forms/purchase_requisition.json"
step 2 "main.sh run" INPUT_MODE=validate; says "not in canonical form"
is exit-code "$(output exit-code)" 2
git_app checkout -q .
sed -i 's/"pluginId": "purchase-requisition"/"pluginId": "Not An Id"/' "$app/plugin.json"
step 2 "main.sh run" INPUT_MODE=validate; says "the app is not valid"
git_app checkout -q .
ok "valid, not canonical, not valid; and kelir was given no token"

echo "=== plan: the saved plan, and one comment"
# Comments that are there already: enough for a second page, one that only
# quotes the marker, one that begins with it and is somebody else's, which the
# token could write, and one of ours that cannot be written.
marker='<!-- kelir-action plan env=dev dir='"${app//[^A-Za-z0-9._\/-]/_}"' -->'
jq -n --arg marker "$marker" '[range(119) | { id: (. + 1), body: "a remark", edits: 0, user: { login: "mallory" } }]
  + [{ id: 120, body: ($marker + "\nan old one of ours"), edits: 0, locked: true, user: { login: "github-actions[bot]" } },
     { id: 121, body: ("I saw `" + $marker + "`"), edits: 0, user: { login: "github-actions[bot]" } },
     { id: 122, body: ($marker + "\nsomebody else wrote this"), edits: 0, user: { login: "mallory" } }]' \
  | curl -fsS -H "Authorization: Bearer $comment_token" --data-binary @- "$api/test/comments" >/dev/null
plan_step() { step "$1" "main.sh run" INPUT_MODE=plan INPUT_ENV="${3:-dev}" INPUT_PLAN_ARTIFACT=plan KELIR_TOKEN="${2:-$kelir_token}" "${@:4}"; }
plan_step 0
is has-changes "$(output has-changes)" true
is plan-path "$(output plan-path)" "$plan_dir/plan.json"
is summary "$(output summary)" "plan for dev: 1 go-live, 1 rebind, 1 revise"
is "the plan's commit" "$(jq -r .app.commit "$plan_dir/plan.json")" "$(git_app rev-parse HEAD)"
grep -qF 'Kelir plan' "$work/summary" || fail "the plan is not in the step's summary"
says "the plan is posted as a comment"
is "comments" "$(comments | jq length)" 123
ours=$(comments | jq -r '.[122].body')
is "the comment's first line" "$(head -n 1 <<<"$ours")" "$marker"
is "its second" "$(sed -n 2p <<<"$ours")" "<!-- kelir-plan env=dev -->"
grep -qF 'form purchase_requisition' <<<"$ours" || fail "the comment does not hold the plan"
plan_step 0; says "the plan's comment is updated"
plan_step 0
is "comments after two more plans" "$(comments | jq length)" 123
is "times ours was written again" "$(comments | jq '.[122].edits')" 2
is "the other comments" "$(comments | jq -c '[.[119,120,121] | .edits]')" "[0,0,0]"
is "what somebody else wrote" "$(comments | jq -r '.[121].body')" "$marker"$'\n'"somebody else wrote this"
before=$(wc -l < "$work/api.log")
plan_step 0 "$kelir_token" dev GITHUB_EVENT_PATH="$work/push.json"; says "not a pull request: no comment"
plan_step 0 "$kelir_token" dev INPUT_COMMENT=false
is "requests to GitHub when no comment is asked for" "$(wc -l < "$work/api.log")" "$before"
plan_step 1 "$kelir_token" dev COMMENT_TOKEN=wrong; says "cannot read the pull request's comments"
! grep -qF -- "wrong" "$work/args.log" || fail "the comment's token was an argument of a command"
is "has-changes, though the comment failed" "$(output has-changes)" true
cp -R "$plan_dir" "$work/reviewed"
ok "outputs, the summary, one comment written again, others' comments left alone"

echo "=== plan: what is refused"
plan_step 5 wrong-token; says "kelir plan failed for dev (exit 5)"
[ ! -e "$plan_dir" ] || fail "a plan was kept though none was made"
plan_step 7 "$kelir_token" next; says "kelir plan failed for next (exit 7)"
is exit-code "$(output exit-code)" 7
plan_step 4 "$kelir_token" locked; says "the plan for locked is refused (exit 4; 1 blocked)"
[ ! -e "$plan_dir" ] || fail "a blocked plan was kept to be applied"
is "comments, one more for the blocked plan" "$(comments | jq length)" 124
comments | jq -r '.[123].body' | grep -qF 'KS-PLAN-220' || fail "the blocked plan's comment does not say why"
# The same account, planning for another that holds the grant to apply.
plan_step 0 "$kelir_token" locked INPUT_SKIP_GRANT_CHECK=true
is has-changes "$(output has-changes)" true
[ -s "$plan_dir/plan.json" ] || fail "the reader's plan was not kept"
is "what blocks the reader's plan" "$(jq -c .blocked "$plan_dir/plan.json")" "[]"
comments | jq -r '.[123].body' | grep -q 'cannot write it.*it lacks.*rad.*form.*create' \
  || fail "the comment does not say what the reader lacks"
# And it cannot apply that plan itself.
step 4 "main.sh run" INPUT_MODE=apply INPUT_ENV=locked KELIR_TOKEN="$kelir_token" INPUT_PLAN_ARTIFACT=plan
says "kelir apply failed on locked (exit 4)"
echo >> "$app/README.md"; git_app add -A
plan_step 1; says "the plan is not of a commit"
[ ! -e "$plan_dir" ] || fail "a plan of uncommitted files was kept"
git_app reset -q --hard
ok "a refused token, an unsupported Kelir (exit 7), a blocked plan, uncommitted changes; a reader plans and cannot apply"

echo "=== apply: the plan that was reviewed, and no other"
apply_step() { step "$1" "main.sh run" INPUT_MODE=apply INPUT_ENV="${2:-dev}" KELIR_TOKEN="$kelir_token" "${@:3}"; }
rm -rf "$plan_dir"; cp -R "$work/reviewed" "$plan_dir"
before=$(ran kelir)
git_app commit -q --allow-empty -m "another commit"
apply_step 1 dev INPUT_PLAN_ARTIFACT=plan; says "the plan is of commit"
git_app reset -q --hard HEAD~1
apply_step 1 next INPUT_PLAN_ARTIFACT=plan; says 'the plan is for `dev`, and env is `next`'
rm "$plan_dir/plan.json"
apply_step 1 dev INPUT_PLAN_ARTIFACT=plan; says "holds no plan.json"
is "times kelir ran for a plan that was refused" "$(ran kelir)" "$before"
# The plan with one digest changed after it was made.
jq '.phases.apply[0].desiredDigest = "sha256:" + ("0" * 64)' "$work/reviewed/plan.json" > "$plan_dir/plan.json"
apply_step 3 dev INPUT_PLAN_ARTIFACT=plan INPUT_PUBLISH=true; says "kelir apply failed on dev (exit 3)"
cp "$work/reviewed/plan.json" "$plan_dir/plan.json"
apply_step 0 dev INPUT_PLAN_ARTIFACT=plan INPUT_PUBLISH=true
is summary "$(output summary)" "applied and published to dev"
plan_step 0
is "has-changes after it is published" "$(output has-changes)" false
is summary "$(output summary)" "nothing to change on dev"
ok "another commit, another environment, a changed plan are refused; the reviewed plan is applied and published"

echo "=== apply: without a plan, it plans first"
relabel Goods Wares
plan_step 0; cp -R "$plan_dir" "$work/second"
apply_step 0 dev
is summary "$(output summary)" "applied to dev; nothing is live until it is published"
plan_step 0
is "has-changes while it is only a draft" "$(output has-changes)" true
# The plan made before that apply is of this commit, and is stale now.
rm -rf "$plan_dir"; cp -R "$work/second" "$plan_dir"
apply_step 3 dev INPUT_PLAN_ARTIFACT=plan; says "kelir apply failed on dev (exit 3)"
apply_step 0 dev INPUT_PUBLISH=true
is summary "$(output summary)" "applied and published to dev"
plan_step 0
is "has-changes at the end" "$(output has-changes)" false
apply_step 7 next; says "kelir apply failed on next (exit 7)"
ok "drafts only, then published; a plan the tenant has moved on from is refused"

echo "=== no token is in anything that was written"
for token in "$kelir_token" "$comment_token"; do
  for where in "$work/all.log" "$work/args.log" "$work/api.log" "$work/output" "$work/summary" \
    "$work/reviewed" "$work/second" "$work/tmp"; do
    ! grep -rqF -- "$token" "$where" || fail "a token is in ${where#"$work"/}"
  done
done
[ "$(ran kelir)" -gt 20 ] && [ "$(ran curl)" -gt 10 ] || fail "the commands were not written down"
grep -q '"signed": true' "$work/api.log" || fail "no request to GitHub was signed"
ok "logs, outputs, summaries, plans, and the arguments of every kelir and curl"

echo; echo "action: passed"
