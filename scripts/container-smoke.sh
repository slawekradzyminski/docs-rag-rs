#!/usr/bin/env bash
# The container contract, against a real PostgreSQL:
# - `serve` (the default command) refuses to start in llm mode without ANTHROPIC_API_KEY;
# - in mock mode it migrates, loads the index snapshot baked into the image, answers
#   GET /health, /sources, /search and POST /ask, and passes its own healthcheck;
# - `mcp` speaks MCP over stdio (initialize, tools/list, tools/call);
# - TLS to the Anthropic API works (an invalid key is rejected with 401, by name);
# - it runs as a non-root user and prints its version.
#   scripts/container-smoke.sh docs-rag-rs:local
set -euo pipefail

IMAGE="${1:?usage: container-smoke.sh IMAGE}"
POSTGRES_IMAGE="postgres:19.0-trixie@sha256:4ea94de574c17f0372722806c949757050fbb1cd7648410fe45d6bba275cc00e"
RUN_ID="docs-rag-smoke-$$"
NETWORK="$RUN_ID"
PORT="${SMOKE_PORT:-18095}"
DB_URL="postgres://docs_rag:docs_rag@$RUN_ID-db:5432/docs_rag"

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

user=$(docker inspect --format '{{.Config.User}}' "$IMAGE")
[[ "$user" == "nonroot" || "$user" == "65532" || "$user" == "65532:65532" ]] || fail "image user is '$user'"
echo "ok: runs as $user"

if refused=$(docker run --rm --network "$NETWORK" -e DATABASE_URL="$DB_URL" "$IMAGE" 2>&1); then
  fail "serve started in llm mode without a key"
fi
[[ "$refused" == *"ANTHROPIC_API_KEY is not set"* ]] || fail "unexpected refusal: $refused"
echo "ok: llm mode without a key refuses to start and names ANTHROPIC_API_KEY"

docker run -d --name "$RUN_ID-app" --network "$NETWORK" --memory 160m \
  -e DATABASE_URL="$DB_URL" -e RAG_MODE=mock \
  -p "127.0.0.1:$PORT:8095" "$IMAGE" >/dev/null

for _ in $(seq 1 90); do
  curl -fsS "http://127.0.0.1:$PORT/health" >/dev/null 2>&1 && break
  sleep 1
done
body=$(curl -fsS "http://127.0.0.1:$PORT/health") || fail "GET /health did not answer 200"
[[ "$body" == '{"status":"UP"}' ]] || fail "unexpected /health body: $body"
echo "ok: GET /health -> $body"

docker exec "$RUN_ID-app" /docs-rag healthcheck || fail "the healthcheck subcommand failed"
echo "ok: /docs-rag healthcheck"

sources=$(curl -fsS "http://127.0.0.1:$PORT/sources")
count=$(jq '.sources | length' <<<"$sources")
[[ "$count" -ge 9 ]] || fail "the snapshot was not loaded: $count sources"
echo "ok: GET /sources -> $count sources from the baked-in snapshot"

top=$(curl -fsS --get "http://127.0.0.1:$PORT/search" --data-urlencode "q=EVENTS_TRANSPORT" | jq -r '.hits[0].citation')
[[ "$top" == awesome-localstack/* ]] || fail "unexpected top search hit: $top"
echo "ok: GET /search -> $top"

answer=$(curl -fsS "http://127.0.0.1:$PORT/ask" -H 'content-type: application/json' \
  -d '{"question": "Which test card triggers 3-D Secure?"}')
[[ $(jq -r '.mode' <<<"$answer") == mock && $(jq -r '.refused' <<<"$answer") == false ]] \
  || fail "unexpected POST /ask: $answer"
echo "ok: POST /ask (mock) -> $(jq -r '.citations[0].citation' <<<"$answer")"

mcp=$(printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"1"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search_docs","arguments":{"query":"3-D Secure test card","limit":2}}}' \
  | docker run -i --rm --network "$NETWORK" -e DATABASE_URL="$DB_URL" -e RAG_LOG=warn "$IMAGE" mcp)
tools=$(jq -rs '.[] | select(.id == 2) | [.result.tools[].name] | sort | join(",")' <<<"$mcp")
[[ "$tools" == "ask,list_sources,read_document,search_docs" ]] || fail "unexpected MCP tools: $tools ($mcp)"
cited=$(jq -rs '.[] | select(.id == 3) | .result.content[0].text' <<<"$mcp")
[[ "$cited" == *"cite as ["* ]] || fail "unexpected MCP search_docs result: $cited"
echo "ok: MCP over stdio -> $tools"

if rejected=$(docker exec -e RAG_MODE=llm -e ANTHROPIC_API_KEY=invalid-key-for-the-smoke-test \
    "$RUN_ID-app" /docs-rag ask "x" 2>&1); then
  fail "an invalid key was accepted"
fi
[[ "$rejected" == *"rejected ANTHROPIC_API_KEY (401"* ]] || fail "unexpected answer to an invalid key: $rejected"
echo "ok: TLS to the Anthropic API; an invalid key is rejected by name"

migrated=$(docker exec "$RUN_ID-db" psql -U docs_rag -d docs_rag -tAc "SELECT count(*) FROM _sqlx_migrations WHERE success")
[[ "$migrated" -ge 2 ]] || fail "migrations missing"
echo "ok: $migrated migrations applied"

echo "container contract: PASS"
