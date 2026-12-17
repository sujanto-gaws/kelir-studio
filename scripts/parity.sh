#!/usr/bin/env bash
# Runs the parity corpus through `kelir validate`'s rules and through a real
# Kelir built from the commit `kelir-schema` is pinned to, and fails on any
# difference (plan §6 criterion 2). It needs docker, git and cargo.
#
#   scripts/parity.sh            compare
#   scripts/parity.sh --record   compare the CLI with Kelir, then rewrite the
#                                recorded answers in testdata/parity/cases.json
#
# The Kelir it starts is a throwaway: its own network, no volume, a port on
# 127.0.0.1 only. It is removed at the end. The image is kept, so the next run
# does not build it again.
set -euo pipefail
cd "$(dirname "$0")/.."

record=0
case "${1:-}" in
  "") ;;
  --record) record=1 ;;
  *) echo "usage: scripts/parity.sh [--record]" >&2; exit 1 ;;
esac

rev=$(sed -nE 's/^kelir-schema = .*rev = "([0-9a-f]{40})".*/\1/p' crates/studio-core/Cargo.toml)
[ -n "$rev" ] || { echo "no kelir-schema rev in crates/studio-core/Cargo.toml" >&2; exit 1; }
image="kelir-studio-parity:${rev:0:7}"
name="kelir-studio-parity-$$"
work=$(mktemp -d)

cleanup() {
  status=$?
  if [ "$status" -ne 0 ]; then docker logs --tail 30 "$name-app" >&2 2>/dev/null || true; fi
  docker rm -fv "$name-app" "$name-db" >/dev/null 2>&1 || true
  docker network rm "$name" >/dev/null 2>&1 || true
  rm -rf "$work"
  exit "$status"
}
trap cleanup EXIT

git init -q "$work"
git -C "$work" fetch -q --depth 1 https://github.com/sujanto-gaws/kelir "$rev"
git -C "$work" checkout -q FETCH_HEAD
if ! docker image inspect "$image" >/dev/null 2>&1; then
  echo "building Kelir ${rev:0:7}"
  docker build -q -f "$work/deploy/docker/backend.Dockerfile" \
    --build-arg KELIR_BUILD_SHA="${rev:0:7}" -t "$image" "$work/kelir-backend"
fi

secret=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
password="Parity-${secret:0:24}"
docker network create "$name" >/dev/null
# `postgres` is a host Kelir reaches without TLS.
docker run -d --name "$name-db" --network "$name" --network-alias postgres -e POSTGRES_PASSWORD="$secret" \
  -e POSTGRES_DB=kelir postgres:16 >/dev/null
for _ in $(seq 60); do
  # Over TCP: the first-run server that only creates the database has no TCP.
  docker exec "$name-db" pg_isready -q -h 127.0.0.1 -U postgres && break
  sleep 1
done
docker run -d --name "$name-app" --network "$name" -p 127.0.0.1::8080 \
  -e KELIR_APP_ENV=development \
  -e KELIR_DATABASE_URL="postgres://postgres:$secret@postgres:5432/kelir" \
  -e KELIR_JWT_SECRET="$secret" \
  -e KELIR_BOOTSTRAP_ADMIN_USERNAME=parity \
  -e KELIR_BOOTSTRAP_ADMIN_PASSWORD="$password" \
  -e KELIR_BOOTSTRAP_ADMIN_EMAIL=parity@example.com \
  "$image" >/dev/null
url="http://$(docker port "$name-app" 8080/tcp | head -n 1)"
for _ in $(seq 60); do
  curl -fsS "$url/health/ready" >/dev/null 2>&1 && break
  sleep 1
done
curl -fsS "$url/version"; echo

KELIR_PARITY_URL="$url" KELIR_PARITY_USERNAME=parity KELIR_PARITY_PASSWORD="$password" \
KELIR_PARITY_FORMS="$work/parity/forms.json" KELIR_PARITY_RECORD="$record" \
  cargo test --locked -p studio-core --test parity -- --ignored --nocapture
