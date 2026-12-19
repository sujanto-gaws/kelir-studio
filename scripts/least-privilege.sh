#!/usr/bin/env bash
# Plan §6 criterion 6 against a real Kelir: a service account's token that holds
# the grants below, and no other, applies, publishes, changes and pulls an app;
# and with any one of them taken away, it does not.
#
# It also shows that a revoked token is told as one to replace, and that no
# token is in anything the CLI printed or wrote.
#
# It needs docker, git, curl, jq and cargo.
#
#   scripts/least-privilege.sh                  the commit kelir-schema is pinned to
#   scripts/least-privilege.sh <commit or tag>  another Kelir that has service accounts
#
# Kelir v1.0.0 has no service accounts (ADR-0010). The Kelir it starts is a
# throwaway (scripts/lib/kelir.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/lib/kelir.sh

target=${1:-pinned}
if [ "$target" = pinned ]; then target=$(kelir_pinned); fi

# What a pipeline's token needs (System Design §10.5). `kelir whoami` checks
# for the same.
read_grants=(rad:form:read workflow:definition:read document-type:read rad:list:read rad:menu:read)
first_grants=(rad:form:create workflow:definition:create document-type:create rad:list:create
  rad:menu:create rad:form:publish workflow:definition:publish)
change_grants=(rad:form:update workflow:definition:update document-type:update rad:list:update
  rad:menu:update)
grants=("${read_grants[@]}" "${first_grants[@]}" "${change_grants[@]}")

cargo build -q --locked -p kelir-cli
kelir="$PWD/target/debug/kelir"
source_app=testdata/apps/procurement

fail() { echo "FAILED: $*" >&2; exit 1; }

kelir_start "$target"
app="$kelir_work/app"
log="$kelir_work/said.log"
secrets="$kelir_work/secrets"
: > "$log"; : > "$secrets"
cp -R "$source_app" "$app"
jq -n --arg url "$kelir_url" \
  '{version: 1, environments: {dev: {baseUrl: $url, account: "studio-ci"}}}' > "$app/kelir.envs.json"

# The administrator's calls. Nothing here goes through the CLI.
admin=$(jq -n --arg p "$kelir_password" '{username: "parity", password: $p}' \
  | curl -fsS "$kelir_url/api/v1/auth/login" -H 'content-type: application/json' -d @- \
  | jq -r .data.accessToken)
api() {
  local path=$1; shift
  curl -fsS "$kelir_url/api/v1$path" -H "authorization: Bearer $admin" \
    -H 'content-type: application/json' "$@"
}

# A role with exactly the grants, and a service account that holds only it.
wanted=$(printf '%s\n' "${grants[@]}" | jq -R . | jq -s .)
ids=$(api '/identity/permissions?pageSize=500' \
  | jq --argjson w "$wanted" '[.data[] | select(.permissionCode as $c | $w | index($c)) | .id]')
[ "$(jq length <<<"$ids")" -eq "${#grants[@]}" ] || fail "Kelir $target does not know every grant"
role=$(api /identity/roles \
  -d "$(jq -n --argjson p "$ids" '{roleCode: "STUDIO_CI", name: "Studio CI", permissionIds: $p}')" \
  | jq -r .data.id)
account=$(api /identity/service-accounts \
  -d "$(jq -n --arg r "$role" '{username: "studio-ci", displayName: "Studio CI", roleIds: [$r]}')" \
  | jq -r .data.id)

# Issues a token for the grants given, into $token and $token_id.
issue() {
  local answer
  answer=$(api "/identity/service-accounts/$account/tokens" -d "$(printf '%s\n' "$@" \
    | jq -R . | jq -s '{name: "least-privilege", permissionCodes: ., expiresInDays: 1}')")
  token=$(jq -r .data.secret <<<"$answer")
  token_id=$(jq -r .data.id <<<"$answer")
  echo "$token" >> "$secrets"
}

# Runs the CLI with $token on standard input. The output is in $out and the
# log, and the exit code in $code.
cli() {
  code=0
  out=$(printf '%s\n' "$token" | "$kelir" --root "$app" --token-stdin "$@" 2>&1) || code=$?
  { echo "\$ kelir $*"; echo "$out"; } >> "$log"
}

must() {
  cli "$@"
  echo; echo "\$ kelir $*"; echo "$out"
  [ "$code" -eq 0 ] || fail "exit $code with every grant"
}

# What the tenant holds of the five kinds: the rows, and when each last changed.
tenant() {
  kelir_sql "SELECT 'form', count(*), max(updated_at) FROM rad_forms
    UNION ALL SELECT 'workflow', count(*), max(updated_at) FROM workflow_definitions
    UNION ALL SELECT 'document type', count(*), max(updated_at) FROM document_types
    UNION ALL SELECT 'list', count(*), max(updated_at) FROM rad_lists
    UNION ALL SELECT 'menu', count(*), max(updated_at) FROM rad_menus"
}

# With each of the grants given taken away in turn, `apply` then `publish` must
# stop, and say which grant is missing: a read by the route Kelir refused, any
# other by its name.
each_is_needed() {
  local grant others full=$token full_id=$token_id
  for grant in "$@"; do
    others=()
    for g in "${grants[@]}"; do [ "$g" = "$grant" ] || others+=("$g"); done
    issue "${others[@]}"
    cli apply --env dev --auto-approve
    said=$out
    if [ "$code" -eq 0 ]; then
      cli publish --env dev --auto-approve
      said="$said"$'\n'"$out"
    fi
    [ "$code" -ne 0 ] || fail "apply and publish passed without $grant"
    case " ${read_grants[*]} " in
      *" $grant "*) grep -q 'KS-AUTH-504.* refused /api/v1/' <<<"$said" || fail "without $grant: $said" ;;
      *) grep -qF "\`$grant\`" <<<"$said" || fail "without $grant, it is not named: $said" ;;
    esac
    echo "without $grant: stopped (exit $code)"
  done
  token=$full; token_id=$full_id
}

# Changes a member of every file of one kind, and leaves the file canonical.
change() {
  local dir=$1 member=$2 f
  for f in "$app/$dir"/*.json; do
    jq --arg m "$member" --arg s "$3" '.[$m] += $s' "$f" > "$f.new"
    mv "$f.new" "$f"
  done
  "$kelir" --root "$app" fmt >/dev/null
}

echo; echo "=== Kelir $target: a service account with ${#grants[@]} grants"
issue "${grants[@]}"
must whoami --env dev
grep -q "a service account's token, via --token-stdin" <<<"$out" || fail "not told as a service token"
! grep -qE '^(missing|apply lacks|publish lacks)' <<<"$out" || fail "whoami finds a grant missing"

echo; echo "--- an empty tenant: each read, create and publish grant is needed"
each_is_needed "${read_grants[@]}" "${first_grants[@]}"

echo; echo "--- with all of them"
must apply --env dev --auto-approve
must publish --env dev --auto-approve
must diff --env dev --exit-code

echo; echo "--- every definition changed, and its draft changed again: each update grant is needed"
change forms title " (2)"
change workflows name " (2)"
change document-types name " (2)"
change lists title " (2)"
change menus label " (2)"
must apply --env dev --auto-approve
change forms title "b"
change workflows name "b"
each_is_needed "${change_grants[@]}"

echo; echo "--- with all of them"
must apply --env dev --auto-approve
must publish --env dev --auto-approve
must diff --env dev --exit-code
rm -rf "$kelir_work/pulled"; mkdir "$kelir_work/pulled"
cp "$app/plugin.json" "$app/kelir.envs.json" "$kelir_work/pulled/"
kept=$app; app="$kelir_work/pulled"
must pull --env dev
app=$kept
diff <(cd "$app" && find . -name '*.json' ! -path './.kelir/*' | LC_ALL=C sort | xargs jq -S .) \
  <(cd "$kelir_work/pulled" && find . -name '*.json' ! -path './.kelir/*' | LC_ALL=C sort | xargs jq -S .) \
  || fail "what the token pulled is not what it published"
echo "pulled back: the same content"

echo; echo "--- the token, revoked"
before=$(tenant)
api "/identity/service-accounts/$account/tokens/$token_id/revoke" -X POST >/dev/null
change lists title "c"
cli apply --env dev --auto-approve
echo "$out"
[ "$code" -eq 5 ] || fail "exit $code from a revoked token, expected 5"
grep -q 'refused the token from --token-stdin' <<<"$out" || fail "a revoked token is not told as one"
! grep -q 'kelir login' <<<"$out" || fail "a revoked token is answered with \`kelir login\`"
[ "$(tenant)" = "$before" ] || fail "a revoked token changed the tenant"

echo; echo "--- no token in anything said or written"
while read -r secret; do
  # Whole, or by the part after the prefix that every token has.
  if grep -rqF -e "$secret" -e "${secret#kelir_sat_}" "$log" "$app" "$kelir_work/pulled"; then
    fail "a token is in the CLI's output or files"
  fi
done < "$secrets"
echo "$(wc -l < "$secrets") tokens, none of them in $(wc -l < "$log") lines of output or in the app's files"

echo; echo "least privilege: passed on Kelir $target with ${grants[*]}"
