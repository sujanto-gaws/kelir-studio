# Throwaway Kelirs for the scripts that need a real one. Source it, then call
# `kelir_start <commit or tag>`. `kelir_add` starts one more beside it.
#
# Each has its own network, no volume, and a port on 127.0.0.1 only. The
# containers are removed when the script ends. The images are kept, so the next
# run does not build them again. It needs docker, git and curl.

kelir_work=$(mktemp -d)
kelir_name=""
kelir_names=""

# Stops every Kelir this script started.
kelir_stop() {
  local name
  for name in $kelir_names; do
    docker rm -fv "$name-app" "$name-db" >/dev/null 2>&1 || true
    docker network rm "$name" >/dev/null 2>&1 || true
  done
  kelir_name=""
  kelir_names=""
}

# A script with a trap of its own calls this last, with the exit code.
kelir_cleanup() {
  status=${1:-$?}
  if [ "$status" -ne 0 ] && [ -n "$kelir_name" ]; then
    docker logs --tail 30 "$kelir_name-app" >&2 2>/dev/null || true
  fi
  kelir_stop
  rm -rf "$kelir_work"
  exit "$status"
}
trap kelir_cleanup EXIT

# The Kelir tag `kelir-schema` is pinned to, or the commit where it is pinned
# to one.
kelir_pinned() {
  local pin
  pin=$(sed -nE 's/^kelir-schema = .*(rev|tag) = "([0-9A-Za-z.-]+)".*/\2/p' Cargo.toml)
  [ -n "$pin" ] || { echo "no kelir-schema tag or rev in Cargo.toml" >&2; return 1; }
  echo "$pin"
}

# Starts Kelir at $1 with an empty database, in place of any started before.
# Sets `kelir_source`, its checkout, `kelir_url` and `kelir_password`, for the
# user `parity`, and `kelir_name`, which `kelir_sql` reads.
kelir_start() {
  kelir_stop
  kelir_add "$1"
}

# Starts one more, and leaves the others running. The variables are the new
# one's: keep the earlier ones' before calling it.
kelir_add() {
  local sha image secret
  kelir_source="$kelir_work/$1"
  if [ ! -d "$kelir_source/.git" ]; then
    git init -q "$kelir_source"
    git -C "$kelir_source" fetch -q --depth 1 https://github.com/sujanto-gaws/kelir "$1"
    git -C "$kelir_source" checkout -q FETCH_HEAD
  fi
  sha=$(git -C "$kelir_source" rev-parse HEAD)
  sha=${sha:0:7}
  image="kelir-studio-parity:$sha"
  if ! docker image inspect "$image" >/dev/null 2>&1; then
    echo "building Kelir $sha"
    docker build -q -f "$kelir_source/deploy/docker/backend.Dockerfile" \
      --build-arg KELIR_BUILD_SHA="$sha" -t "$image" "$kelir_source/kelir-backend"
  fi

  secret=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
  kelir_password="Parity-${secret:0:24}"
  kelir_name="kelir-studio-parity-$$-$(wc -w <<<"$kelir_names" | tr -d ' ')"
  kelir_names="$kelir_names $kelir_name"
  docker network create "$kelir_name" >/dev/null
  # `postgres` is a host Kelir reaches without TLS.
  docker run -d --name "$kelir_name-db" --network "$kelir_name" --network-alias postgres \
    -e POSTGRES_PASSWORD="$secret" -e POSTGRES_DB=kelir postgres:16 >/dev/null
  for _ in $(seq 60); do
    # Over TCP: the first-run server that only creates the database has no TCP.
    docker exec "$kelir_name-db" pg_isready -q -h 127.0.0.1 -U postgres && break
    sleep 1
  done
  docker run -d --name "$kelir_name-app" --network "$kelir_name" -p 127.0.0.1::8080 \
    -e KELIR_APP_ENV=development \
    -e KELIR_DATABASE_URL="postgres://postgres:$secret@postgres:5432/kelir" \
    -e KELIR_JWT_SECRET="$secret" \
    -e KELIR_BOOTSTRAP_ADMIN_USERNAME=parity \
    -e KELIR_BOOTSTRAP_ADMIN_PASSWORD="$kelir_password" \
    -e KELIR_BOOTSTRAP_ADMIN_EMAIL=parity@example.com \
    "$image" >/dev/null
  kelir_url="http://$(docker port "$kelir_name-app" 8080/tcp | head -n 1)"
  for _ in $(seq 60); do
    curl -fsS "$kelir_url/health/ready" >/dev/null 2>&1 && break
    sleep 1
  done
  curl -fsS "$kelir_url/version"
  echo
}

# Runs SQL in the throwaway's database.
kelir_sql() {
  docker exec "$kelir_name-db" psql -U postgres -d kelir -v ON_ERROR_STOP=1 -qAtc "$1"
}
