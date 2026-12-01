#!/usr/bin/env bash
# The container contract, keyless:
# - it prints its version and runs as a non-root user;
# - the knowledge base baked into the image is there: sources, search, read, a mock answer;
# - `mcp` (the default command) speaks MCP over stdio (initialize, tools/list, tools/call);
# - the bundled Claude Code starts: without a key `ask` names ANTHROPIC_API_KEY, and an invalid
#   key reaches the Anthropic API over TLS and is rejected by name.
#   scripts/container-smoke.sh docs-rag-rs:local
set -euo pipefail

IMAGE="${1:?usage: container-smoke.sh IMAGE}"

fail() { echo "FAIL: $*" >&2; exit 1; }
run() { docker run --rm -e RAG_LOG=warn "$IMAGE" "$@"; }

version=$(run --version)
[[ "$version" == docs-rag\ * ]] || fail "unexpected --version output: $version"
echo "ok: $version"

user=$(docker inspect --format '{{.Config.User}}' "$IMAGE")
[[ "$user" == "nonroot" || "$user" == "65532" || "$user" == "65532:65532" ]] || fail "image user is '$user'"
echo "ok: runs as $user"

sources=$(run sources)
count=$(grep -c '^- ' <<<"$sources")
[[ "$count" -ge 9 ]] || fail "the knowledge base is missing: $sources"
echo "ok: $count repositories in the baked-in knowledge base"

top=$(run search EVENTS_TRANSPORT -k 1 | head -n 1)
[[ "$top" == *"cite as [awesome-localstack/"* ]] || fail "unexpected top search hit: $top"
echo "ok: search -> $top"

read=$(run read awesome-localstack/README.md | head -n 1)
[[ "$read" == "# "* ]] || fail "unexpected read: $read"
echo "ok: read awesome-localstack/README.md"

mock=$(run ask --mode mock --json "Which test card triggers 3-D Secure?")
[[ $(jq -r '.mode' <<<"$mock") == mock && $(jq -r '.refused' <<<"$mock") == false ]] \
  || fail "unexpected mock answer: $mock"
echo "ok: ask --mode mock -> $(jq -r '.citations[0].citation' <<<"$mock")"

mcp=$(printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"1"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search_docs","arguments":{"query":"3-D Secure test card","limit":2}}}' \
  | docker run -i --rm -e RAG_LOG=warn "$IMAGE")
tools=$(jq -rs '.[] | select(.id == 2) | [.result.tools[].name] | sort | join(",")' <<<"$mcp")
[[ "$tools" == "ask,list_sources,read_document,search_docs" ]] || fail "unexpected MCP tools: $tools ($mcp)"
cited=$(jq -rs '.[] | select(.id == 3) | .result.content[0].text' <<<"$mcp")
[[ "$cited" == *"cite as ["* ]] || fail "unexpected MCP search_docs result: $cited"
echo "ok: MCP over stdio (the default command) -> $tools"

claude=$(docker run --rm --entrypoint /usr/local/bin/claude "$IMAGE" --version)
[[ "$claude" == *"Claude Code"* ]] || fail "the bundled claude does not run: $claude"
echo "ok: bundled $claude"

if missing=$(run ask "x" 2>&1); then
  fail "ask answered without a key"
fi
[[ "$missing" == *"ANTHROPIC_API_KEY is not set"* ]] || fail "unexpected answer without a key: $missing"
echo "ok: ask without a key names ANTHROPIC_API_KEY"

if rejected=$(docker run --rm -e RAG_LOG=warn -e ANTHROPIC_API_KEY=invalid-key-for-the-smoke-test \
    "$IMAGE" ask "x" 2>&1); then
  fail "an invalid key was accepted"
fi
[[ "$rejected" == *"rejected ANTHROPIC_API_KEY (401"* ]] || fail "unexpected answer to an invalid key: $rejected"
echo "ok: the harness reaches the Anthropic API over TLS; an invalid key is rejected by name"

echo "container contract: PASS"
