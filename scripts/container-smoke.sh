#!/usr/bin/env bash
# The container contract: the image starts `serve` by default against a real PostgreSQL,
# migrates its schema, answers GET /health, passes its own healthcheck (no shell in the
# image), runs as a non-root user and prints its version.
#   scripts/container-smoke.sh docs-rag-rs:local
set -euo pipefail

IMAGE="${1:?usage: container-smoke.sh IMAGE}"
POSTGRES_IMAGE="postgres:16.14-bookworm@sha256:92620daddcd947f8d5ab5ba66e848702fe443d87fed30c4cea8e389fd78dfc55"
RUN_ID="docs-rag-smoke-$$"
NETWORK="$RUN_ID"
PORT="${SMOKE_PORT:-18095}"

cleanup() {
  status=$?
  if [[ $status -ne 0 ]]; then
    echo "--- docs-rag log ---" >&2
    docker logs "$RUN_ID-app" 2>&1 | tail -n 60 >&2 || true
  fi
  docker rm -f "$RUN_ID-app" "$RUN_ID-db" >/dev/null 2>&1 || true
  docker network rm "$NETWORK" >/dev/null 2>&1 || true
  exit $status
}
trap cleanup EXIT

fail() { echo "FAIL: $*" >&2; exit 1; }

docker network create "$NETWORK" >/dev/null
docker run -d --name "$RUN_ID-db" --network "$NETWORK" \
  -e POSTGRES_USER=docs_rag -e POSTGRES_PASSWORD=docs_rag -e POSTGRES_DB=docs_rag \
  "$POSTGRES_IMAGE" >/dev/null
for _ in $(seq 1 60); do
  docker exec "$RUN_ID-db" pg_isready -U docs_rag -d docs_rag >/dev/null 2>&1 && break
  sleep 1
done

version=$(docker run --rm "$IMAGE" --version)
[[ "$version" == docs-rag\ * ]] || fail "unexpected --version output: $version"
echo "ok: $version"

docker run -d --name "$RUN_ID-app" --network "$NETWORK" --memory 128m \
  -e DATABASE_URL="postgres://docs_rag:docs_rag@$RUN_ID-db:5432/docs_rag" \
  -p "127.0.0.1:$PORT:8095" "$IMAGE" >/dev/null

for _ in $(seq 1 60); do
  curl -fsS "http://127.0.0.1:$PORT/health" >/dev/null 2>&1 && break
  sleep 1
done
body=$(curl -fsS "http://127.0.0.1:$PORT/health") || fail "GET /health did not answer 200"
[[ "$body" == '{"status":"UP"}' ]] || fail "unexpected /health body: $body"
echo "ok: GET /health -> $body"

docker exec "$RUN_ID-app" /docs-rag healthcheck || fail "the healthcheck subcommand failed"
echo "ok: /docs-rag healthcheck"

user=$(docker inspect --format '{{.Config.User}}' "$IMAGE")
[[ "$user" == "nonroot" || "$user" == "65532" || "$user" == "65532:65532" ]] || fail "image user is '$user'"
echo "ok: runs as $user"

migrated=$(docker exec "$RUN_ID-db" psql -U docs_rag -d docs_rag -tAc "SELECT count(*) FROM _sqlx_migrations WHERE success")
[[ "$migrated" -ge 1 ]] || fail "no migrations recorded"
echo "ok: $migrated migration(s) applied"

echo "container contract: PASS"
